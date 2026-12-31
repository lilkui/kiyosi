use crate::DoubleBarrierOption;
use crate::Timestamp;
use crate::engines::analytic::barrier::resolved_price_with_state;
use crate::instruments::monitoring::validate_life;
use crate::numerics::{
    GAUSS_LEGENDRE_UNIT_5, LOG_DENSITY, Sum, adaptive_simpson, checked, log_difference,
    log_interval_mass, log_mean_exponential, log_narrow_interval_mass, log_normal_tail, log_ratio,
    scaled_cash, scaled_signed_cash,
};
use crate::{
    AnalyticBarrierEngine, AnalyticEuropeanEngine, BarrierOptionChanges, BarrierType, Error,
    ObservationMode, OptionType, PricingContext, PricingEngine, RebateTiming, Result,
};
use std::f64::consts::PI;

/// Prices continuous double-barrier options analytically with flat rates.
///
/// See [`Self::price`] for usage and applicability limits.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnalyticDoubleBarrierEngine;
impl PricingEngine<DoubleBarrierOption> for AnalyticDoubleBarrierEngine {
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        crate::engines::flat_rates(context).map(|_| ())
    }
    /// Prices inclusive boundary touches, prior history and remaining cash flows.
    ///
    /// Uses image/spectral absorbing-density series and first-exit rebate integration.
    /// Resolved contracts settle before the continuous-monitoring restriction.
    ///
    /// # Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves or unresolved schedules at positive volatility,
    /// [`Error::InvalidInput`] outside life, for impossible history,
    /// or outside required curve coverage. Unrepresentable
    /// calculations return [`Error::ComputationFailure`]; series or integration
    /// limits reached without convergence return [`Error::NonConvergence`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::*;
    /// # fn main() -> Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = DoubleBarrierOption::new(DoubleBarrierOptionTerms::new(OptionType::Call,
    ///     100.0, start, Date::new(2026, 1, 1)?.start_of_day(), 80.0, 120.0, DoubleBarrierType::KnockOut))?;
    /// let context = PricingContext::new(BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?,
    ///     100.0, start.into())?;
    /// assert!((AnalyticDoubleBarrierEngine.price(&option, &context)? - 1.0838814592583166).abs() < 1e-9);
    /// # Ok(()) }
    /// ```
    ///
    /// # Greeks
    ///
    /// Computes all requested numerical Greeks using the shared core bump defaults.
    ///
    /// Expiry Greeks follow terminal payoffs. At a current touch, rate and
    /// volatility Greeks follow the resolved payoff. Spot derivatives can be
    /// undefined where a touch changes cash flows. Stencils reaching such boundaries
    /// or changing observation/history regimes omit affected measures.
    /// See [`Self::price`] for a construction example.
    ///
    /// ## Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Reuses [`crate::numerical_greeks`] validation and propagates pricing failures.
    fn price(&self, option: &DoubleBarrierOption, context: &PricingContext) -> Result<f64> {
        context.natural_bsm_parameters()?;
        self.validate_applicability(context)?;
        validate_life(&option.lower, context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::double_barrier(option, context);
        }
        if let Some(value) = resolved_price(option, context)? {
            return Ok(value);
        }
        if option.observation_mode() == ObservationMode::Scheduled {
            return Err(Error::UnsupportedOperation(
                "analytic double-barrier pricing requires continuous monitoring".into(),
            ));
        }
        analytic_price(option, context)
    }
}

pub(crate) fn resolved_price(
    option: &DoubleBarrierOption,
    context: &PricingContext,
) -> Result<Option<f64>> {
    resolved_price_with_state(
        &option.lower,
        context,
        option.state(context)?,
        option.payoff_requires_touch(),
    )
}

#[derive(Clone, Copy)]
pub(super) struct AbsorbingDistribution {
    initial: f64,
    upper_distance: f64,
    terminal_lower: f64,
    terminal_upper: f64,
    band: f64,
    lower: f64,
    upper: f64,
    spot: f64,
    volatility: f64,
    drift: f64,
    time: f64,
}
impl AbsorbingDistribution {
    pub(super) fn new(
        lower: f64,
        upper: f64,
        expiry: Timestamp,
        context: &PricingContext,
    ) -> Result<Self> {
        let model = context.natural_bsm_parameters()?;
        context.validate_curve_coverage(expiry)?;
        let sigma = model.volatility();
        let time = context.valuation_time().years_until(expiry);
        let initial = log_ratio(context.spot_price(), lower);
        let upper_distance = log_ratio(upper, context.spot_price());
        let half_variance = 0.5 * sigma * sigma;
        let drift = model.flat_risk_free_rate()? - model.flat_dividend_yield()? - half_variance;
        // Keep the mean log spot relative to each wall before scaling by tiny volatility.
        let terminal = |wall, log_spot| {
            context
                .exact_factor_log_forward_moneyness(expiry, wall)
                .map_or(log_spot + drift * time, |forward| {
                    forward - half_variance * time
                })
        };
        Ok(Self {
            initial,
            upper_distance,
            terminal_lower: terminal(lower, initial),
            terminal_upper: terminal(upper, -upper_distance),
            band: log_ratio(upper, lower),
            lower,
            upper,
            spot: context.spot_price(),
            volatility: sigma,
            drift,
            time,
        })
    }
    // Integrate asset^order over terminal spots on paths that survived or touched.
    #[expect(
        clippy::float_cmp,
        reason = "Exact endpoints select the absorbing boundary formulas."
    )]
    fn moment(
        &self,
        order: i32,
        [payoff_lower, payoff_upper]: [f64; 2],
        discount: f64,
        complement: bool,
    ) -> Result<f64> {
        if payoff_lower >= payoff_upper {
            return Ok(0.0);
        }
        let Self {
            initial,
            upper_distance,
            band,
            spot,
            volatility,
            drift,
            time,
            ..
        } = *self;
        // Measure terminal spots inward from the closer wall. Subtracting the
        // lower-wall distance from the band can erase the entire upper-wall gap.
        let (initial, order, drift, payoff_lower, payoff_upper, near_gap, far_gap) =
            if initial <= upper_distance {
                (
                    initial,
                    f64::from(order),
                    drift,
                    log_ratio(payoff_lower, self.lower),
                    log_ratio(payoff_upper, self.lower),
                    -self.terminal_lower,
                    -self.terminal_upper,
                )
            } else {
                (
                    upper_distance,
                    -f64::from(order),
                    -drift,
                    log_ratio(self.upper, payoff_upper),
                    log_ratio(self.upper, payoff_lower),
                    self.terminal_upper,
                    self.terminal_lower,
                )
            };
        let deviation = volatility * time.sqrt();
        let variance = deviation * deviation;
        let ratio = deviation / band;
        if deviation <= 0.0 || !deviation.is_finite() || !(drift * time).is_finite() {
            return Err(Error::ComputationFailure(
                "double-barrier transition is not representable".into(),
            ));
        }
        let lower = payoff_lower.max(0.0);
        let upper = payoff_upper.min(band);
        let log_spot_weight = order.abs() * spot.ln();
        let base =
            log_spot_weight + order * (drift * time) + 0.5 * order * order * variance + discount;
        let centered = |boundary| {
            let gap = if boundary == 0.0 {
                near_gap
            } else if boundary == band {
                far_gap
            } else {
                boundary - initial - drift * time
            };
            gap - order * variance
        };
        let unrestricted = |a, b| {
            (base + log_interval_mass(centered(a) / deviation, centered(b) / deviation)).exp()
        };
        if lower >= upper {
            return if complement {
                checked(unrestricted(payoff_lower, payoff_upper))
            } else {
                Ok(0.0)
            };
        }
        let mut sum = Sum::default();
        let mut scale: f64 = 0.0;
        let mut converged = false;
        let near_wall = initial <= 1e-6 * deviation;
        // The spectral terms retain the near-wall sine directly when the image
        // terms are almost equal. Limit the tilt so the endpoint weights cannot
        // make the spectral sum ill-conditioned.
        let mild_tilt = ((drift / volatility) * (band / volatility) + order * band).abs() <= 4.0;
        if ratio < 0.5 && !(near_wall && ratio >= 0.0625 && mild_tilt) {
            let slope = (drift / volatility) / volatility + order;
            let log_image = |k: f64, reflected: bool| {
                let shift = k * band;
                let distance = if reflected { initial + shift } else { shift };
                let exponent = if distance == 0.0 {
                    base
                } else {
                    base - 2.0 * distance * slope
                };
                let low = (centered(lower) + 2.0 * distance) / deviation;
                let high = (centered(upper) + 2.0 * distance) / deviation;
                if low >= high {
                    return f64::NEG_INFINITY;
                }
                if low <= 10.0 && high >= -10.0 {
                    return exponent + log_interval_mass(low, high);
                }
                // Combine reflection and Gaussian exponents before low-volatility cancellation.
                let tail = |boundary: f64, z: f64| {
                    let free_z = centered(boundary) / deviation;
                    let reflected_boundary = if reflected {
                        boundary + shift
                    } else {
                        boundary - initial + shift
                    };
                    let reflection = if distance == 0.0 || reflected_boundary == 0.0 {
                        0.0
                    } else {
                        2.0 * (distance / deviation) * (reflected_boundary / deviation)
                    };
                    log_normal_tail(z, base - 0.5 * free_z * free_z - reflection)
                };
                let large = if high < 0.0 {
                    tail(upper, high)
                } else {
                    tail(lower, -low)
                };
                let small = if high < 0.0 {
                    tail(lower, low)
                } else {
                    tail(upper, -high)
                };
                log_difference(large, small)
            };
            let change = -2.0 * initial * slope;
            let pair = |k: f64| {
                let direct = log_image(k, false);
                if !near_wall || change.abs() > 0.25 {
                    return [direct.exp(), -log_image(k, true).exp()];
                }
                // Reflection shifts both interval ends by twice the initial gap.
                // Separate its weight change from the two narrow strips of mass.
                let shift = k * band;
                let weight = base - 2.0 * shift * slope + change;
                let span = 2.0 * initial / deviation;
                let strip = |boundary| {
                    let low = (centered(boundary) + 2.0 * shift) / deviation;
                    let mass = log_narrow_interval_mass(low + 0.5 * span, span)
                        .unwrap_or_else(|| log_interval_mass(low, low + span));
                    (weight + mass).exp()
                };
                [
                    scaled_signed_cash(-change.exp_m1(), direct),
                    strip(lower) - strip(upper),
                ]
            };
            if complement {
                // Terminal spots outside the band have touched. Inside, the
                // unrestricted density cancels the original image exactly.
                sum.add(unrestricted(payoff_lower, lower));
                sum.add(unrestricted(upper, payoff_upper));
                sum.add(log_image(0.0, true).exp());
            } else {
                for term in pair(0.0) {
                    sum.add(term);
                }
            }
            let orientation = if complement { -1.0 } else { 1.0 };
            scale = 1.0_f64.max(sum.total().abs());
            for index in 1..=64 {
                let k = f64::from(index);
                let mut magnitude = 0.0;
                for term in pair(k).into_iter().chain(pair(-k)) {
                    sum.add(orientation * term);
                    magnitude += term.abs();
                }
                if index >= 2 && magnitude <= 1e-16 * scale {
                    converged = true;
                    break;
                }
            }
        } else {
            let drift_ratio = (drift / volatility) / volatility;
            let slope = (drift_ratio + order) * band;
            let exponent = |y: f64| {
                discount + log_spot_weight + (order + drift_ratio) * (y - initial)
                    - 0.5 * (drift / volatility).powi(2) * time
            };
            let first_exponent = exponent(lower);
            let last_exponent = exponent(upper);
            for index in 1..=256 {
                let frequency = f64::from(index) * PI;
                let decay = 0.5 * (frequency * ratio).powi(2);
                let denominator = slope.hypot(frequency);
                let endpoint = |y: f64, log_weight: f64| {
                    let sine = if y == 0.0 || y == band {
                        0.0
                    } else {
                        (frequency * (y / band)).sin()
                    };
                    let cosine = if y == 0.0 {
                        1.0
                    } else if y == band {
                        if index % 2 == 0 { 1.0 } else { -1.0 }
                    } else {
                        (frequency * (y / band)).cos()
                    };
                    let coefficient = ((slope / denominator) * sine
                        - (frequency / denominator) * cosine)
                        / denominator;
                    scaled_signed_cash(coefficient, log_weight - decay)
                };
                let term = 2.0
                    * (frequency * (initial / band)).sin()
                    * (endpoint(upper, last_exponent) - endpoint(lower, first_exponent));
                sum.add(term);
                scale = 1.0_f64.max(scale).max(term.abs());
                let next_frequency = f64::from(index + 1) * PI;
                let next_decay = 0.5 * (next_frequency * ratio).powi(2);
                let tail_exponent = first_exponent.max(last_exponent) - next_decay;
                if index >= 4
                    && tail_exponent < scale.ln() - 40.0
                    && (!near_wall || next_decay > 40.0)
                {
                    converged = true;
                    break;
                }
            }
            if complement {
                let mut difference = Sum::default();
                difference.add(unrestricted(payoff_lower, payoff_upper));
                difference.add(-sum.total());
                sum = difference;
            }
        }
        let value = sum.total();
        if !value.is_finite() || value < -1e-12 * scale {
            return Err(Error::ComputationFailure(
                "double-barrier density series produced an invalid moment".into(),
            ));
        }
        if !converged {
            return Err(Error::NonConvergence(
                "double-barrier density series did not converge".into(),
            ));
        }
        Ok(value.max(0.0))
    }
    fn narrow_knock_out(&self, strike: f64, call: bool, discount: f64) -> Result<Option<f64>> {
        let (width, start, opposite, drift) = if call {
            (
                log_ratio(self.upper, strike),
                self.upper_distance,
                self.initial,
                -self.drift,
            )
        } else {
            (
                log_ratio(strike, self.lower),
                self.initial,
                self.upper_distance,
                self.drift,
            )
        };
        let deviation = self.volatility * self.time.sqrt();
        if width <= 0.0 || !deviation.is_finite() || width > self.band {
            return Ok(None);
        }
        let x = start / deviation;
        let drift = (drift * self.time) / deviation;
        let ratio = deviation / self.band;
        let width_std = width / deviation;
        // Limit the density variation across the payoff interval.
        let tilt = width_std * (x.abs() + drift.abs());
        let panels = if width <= 1e-3 * self.band.min(deviation) && tilt <= 0.125 {
            1
        } else if width <= 1e-6 && width_std <= 4.0 && tilt <= 24.0 {
            // Tiny log payoffs lose precision in the difference of asset and cash moments.
            32
        } else {
            return Ok(None);
        };
        let log_density = |fraction: f64| {
            let y = width_std * fraction;
            if ratio < 0.5 {
                let bridge = narrow_image_survival(x, opposite / deviation, y, ratio.recip());
                LOG_DENSITY - deviation.ln() - 0.5 * (y - x - drift).powi(2) + bridge.ln()
            } else {
                let first_decay = 0.5 * (PI * ratio).powi(2);
                let position = start.min(opposite) / self.band;
                let y_fraction = (width / self.band) * fraction;
                let sine_product = |index: i32| {
                    let frequency = f64::from(index) * PI;
                    let sign = if start > opposite && index % 2 == 0 {
                        -1.0
                    } else {
                        1.0
                    };
                    sign * (frequency * position).sin() * (frequency * y_fraction).sin()
                };
                let mut sum = sine_product(1);
                for index in 2..=8 {
                    let decay = f64::from(index * index - 1) * first_decay;
                    sum += sine_product(index) * (-decay).exp();
                }
                std::f64::consts::LN_2 - self.band.ln() + drift * (y - x)
                    - 0.5 * drift * drift
                    - first_decay
                    + sum.ln()
            }
        };
        let center = log_density(0.5);
        if !center.is_finite() {
            return Ok(None);
        }
        let mut integral = 0.0;
        for panel in 0..panels {
            for (node, weight) in GAUSS_LEGENDRE_UNIT_5 {
                let fraction = (f64::from(panel) + node) / f64::from(panels);
                let distance_to_strike = width * (1.0 - fraction);
                let payoff = if call {
                    distance_to_strike.exp_m1()
                } else {
                    -(-distance_to_strike).exp_m1()
                };
                integral += weight * (payoff / width) * (log_density(fraction) - center).exp();
            }
        }
        checked(scaled_cash(
            integral / f64::from(panels),
            strike.ln() + discount + center + 2.0 * width.ln(),
        ))
        .map(Some)
    }

    pub(super) fn cash_value(&self, amount: f64, rate: f64, complement: bool) -> Result<f64> {
        let discount = amount.ln() - rate * self.time;
        if !complement {
            let (near, far, drift) = if self.initial <= self.upper_distance {
                (self.initial, self.upper_distance, self.drift)
            } else {
                (self.upper_distance, self.initial, -self.drift)
            };
            let root = self.time.sqrt();
            let distance = crate::numerics::standardize(near, self.volatility, root);
            let signed_drift =
                crate::numerics::standardize(drift * self.time, self.volatility, root);
            if distance <= 1e-6 && signed_drift.is_finite() {
                let log_distance = near.ln() - self.volatility.ln() - root.ln();
                let survival = super::binary_barrier::log_survival(
                    distance,
                    log_distance,
                    signed_drift,
                    signed_drift + distance,
                );
                let mut omitted = self.log_hit_bound(far, drift);
                let step = 0.25 * (self.volatility * root);
                if step < far {
                    // A surviving path must reach an intermediate level before
                    // it can touch the far wall. Bound the two legs separately.
                    let intermediate = distance + 0.25;
                    let crossing = log_distance - intermediate.ln()
                        + log_mean_exponential(-2.0 * (signed_drift * distance))
                        - log_mean_exponential(-2.0 * (signed_drift * intermediate));
                    omitted = omitted.min(crossing + self.log_hit_bound(far - step, drift));
                }
                // The omitted probability cannot change the one-wall survival at this accuracy.
                if omitted <= survival + (0.5 * f64::EPSILON).ln() {
                    return checked((discount + survival).exp());
                }
            }
        }
        self.moment(0, [0.0, f64::INFINITY], discount, complement)
    }
    fn log_exit_density(&self, origin: f64, offset: f64, rate: f64) -> Result<f64> {
        let time = origin + offset;
        if time == 0.0 {
            return Ok(f64::NEG_INFINITY);
        }
        let deviation = self.volatility * time.sqrt();
        let ratio = deviation / self.band;
        let boundary = |distance: f64, opposite: f64, drift: f64| -> Result<f64> {
            let mut sum = Sum::default();
            let mut converged = false;
            let base;
            if ratio < 0.5 {
                // Center the time offset before standardizing a narrow drift-driven peak.
                let z = if drift > 0.0 {
                    -drift * ((origin - distance / drift) + offset) / deviation
                } else {
                    (distance - drift * time) / deviation
                };
                base = distance.ln()
                    - self.volatility.ln()
                    - 1.5 * time.ln()
                    - 0.5 * (2.0 * PI).ln()
                    - 0.5 * z * z
                    - rate * time;
                sum.add(1.0);
                for index in 1..=64 {
                    let shift = f64::from(index) * self.band;
                    let reflected = f64::from(index - 1) * self.band + opposite;
                    let plus = scaled_signed_cash(
                        1.0 + 2.0 * shift / distance,
                        -2.0 * (shift / deviation) * ((shift + distance) / deviation),
                    );
                    let minus = scaled_signed_cash(
                        -1.0 - 2.0 * reflected / distance,
                        -2.0 * (shift / deviation) * (reflected / deviation),
                    );
                    sum.add(plus);
                    sum.add(minus);
                    if index >= 2 && plus.abs() + minus.abs() <= 1e-16 {
                        converged = true;
                        break;
                    }
                }
            } else {
                let first_decay = 0.5 * (PI * ratio).powi(2);
                base = 2.0 * (self.volatility / self.band).ln() - first_decay
                    + (drift / self.volatility)
                        * ((distance - 0.5 * drift * time) / self.volatility)
                    - rate * time;
                for index in 1..=256 {
                    let frequency = f64::from(index) * PI;
                    let sine = (frequency * (distance.min(opposite) / self.band)).sin();
                    let sine = if distance > opposite && index % 2 == 0 {
                        -sine
                    } else {
                        sine
                    };
                    sum.add(
                        frequency * sine * (first_decay - 0.5 * (frequency * ratio).powi(2)).exp(),
                    );
                    let next = f64::from(index + 1) * PI;
                    if index >= 4 && next.ln() + first_decay - 0.5 * (next * ratio).powi(2) < -40.0
                    {
                        converged = true;
                        break;
                    }
                }
            }
            let value = sum.total();
            if !value.is_finite() || value < -1e-12 || base.is_nan() || base == f64::INFINITY {
                return Err(Error::ComputationFailure(
                    "double-barrier exit density is not representable".into(),
                ));
            }
            if !converged {
                return Err(Error::NonConvergence(
                    "double-barrier exit density did not converge".into(),
                ));
            }
            Ok(base + value.max(0.0).ln())
        };
        let lower = boundary(self.initial, self.upper_distance, -self.drift)?;
        let upper = boundary(self.upper_distance, self.initial, self.drift)?;
        let scale = lower.max(upper);
        Ok(if scale == f64::NEG_INFINITY {
            scale
        } else {
            scale + ((lower - scale).exp() + (upper - scale).exp()).ln()
        })
    }

    fn log_hit_bound(&self, distance: f64, toward: f64) -> f64 {
        super::barrier::log_hit_bound(distance, toward, self.volatility, self.time)
    }

    fn log_exit_bound(&self, drift: f64) -> f64 {
        self.log_hit_bound(self.initial, -drift)
            .max(self.log_hit_bound(self.upper_distance, drift))
            + std::f64::consts::LN_2
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "The allocated integration panel count is well within exact f64 integer precision."
    )]
    pub(super) fn hit_value(&self, amount: f64, rate: f64) -> Result<f64> {
        if rate == 0.0 {
            return self.cash_value(amount, rate, true);
        }
        let log_payout_bound = amount.ln() + (-rate * self.time).max(0.0);
        let log_underflow = f64::from_bits(1).ln() - std::f64::consts::LN_2;
        if log_payout_bound + self.log_exit_bound(self.drift) < log_underflow {
            return Ok(0.0);
        }
        let upper = self.drift > 0.0;
        let (distance, opposite) = if upper {
            (self.upper_distance, self.initial)
        } else {
            (self.initial, self.upper_distance)
        };
        if log_payout_bound + self.log_hit_bound(opposite, -self.drift.abs()) < log_underflow {
            // The payment can differ only on paths that reach the opposite wall.
            let ratio = if upper { distance } else { -distance };
            return super::barrier::hit_value(
                amount,
                ratio,
                if upper {
                    self.terminal_upper
                } else {
                    self.terminal_lower
                },
                self.drift,
                self.volatility,
                self.time,
                rate,
            );
        }
        // Integrate first-exit flux directly; subtracting cumulative values loses early payments.
        let mut breaks = vec![0.0, self.time];
        let mut append = |t: f64| {
            if t > 0.0 && t < self.time {
                breaks.push(t);
            }
        };
        let tilted_speed = (self.drift * self.drift
            + 2.0 * rate * self.volatility * self.volatility)
            .max(0.0)
            .sqrt();
        for distance in [self.initial, self.upper_distance] {
            for factor in [0.0625, 1.0, 16.0] {
                append(factor * (distance / self.volatility).powi(2));
            }
            for speed in [self.drift.abs(), tilted_speed] {
                if speed > 0.0 {
                    let hit = distance / speed;
                    let width = self.volatility * hit.sqrt() / speed;
                    append(hit);
                    for factor in [-12.0, -4.0, -1.0, 1.0, 4.0, 12.0] {
                        append(hit + factor * width);
                    }
                }
            }
        }
        for factor in [1.0, 4.0, 16.0, 64.0] {
            append(self.time - factor / rate.abs());
        }
        breaks.sort_by(f64::total_cmp);
        breaks.dedup();
        // Share the error budget so negligible tails do not require unattainable relative accuracy.
        let mut panels = Vec::with_capacity(breaks.len());
        let mut integral_scale = f64::NEG_INFINITY;
        for pair in breaks.windows(2) {
            let [mut left, end] = [pair[0], pair[1]];
            while left < end {
                crate::cancellation::check()?;
                // Bound the time ratio so early exit density cannot set the error scale for a long tail.
                let right = if left > 0.0 { end.min(4.0 * left) } else { end };
                let width = right - left;
                let logs = [
                    self.log_exit_density(left, 0.0, rate)?,
                    self.log_exit_density(left, width / 2.0, rate)?,
                    self.log_exit_density(left, width, rate)?,
                ];
                let scale = logs.into_iter().fold(f64::NEG_INFINITY, f64::max);
                if scale != f64::NEG_INFINITY {
                    integral_scale = integral_scale.max(width.ln() + scale);
                    panels.push((left, width, logs, scale));
                }
                left = right;
            }
        }
        let mut result = Sum::default();
        let panel_count = panels.len() as f64;
        for (left, width, logs, scale) in panels {
            let evaluate =
                |u: f64| Ok((self.log_exit_density(left, width * u, rate)? - scale).exp());
            let values = logs.map(|value| (value - scale).exp());
            let integral = adaptive_simpson(
                &evaluate,
                [0.0, 1.0],
                values,
                (values[0] + 4.0 * values[1] + values[2]) / 6.0,
                1e-13 * (integral_scale - width.ln() - scale).exp() / panel_count,
                32,
            )?;
            result.add(checked(scaled_cash(
                integral,
                amount.ln() + width.ln() + scale,
            ))?);
        }
        let value = checked(result.total())?;
        if rate > 0.0 && value > amount {
            if value - amount > 1e-12 * amount {
                return Err(Error::ComputationFailure(
                    "discounted first-exit value exceeds its payout".into(),
                ));
            }
            return Ok(amount);
        }
        Ok(value)
    }
}

fn narrow_image_survival(x: f64, opposite: f64, y: f64, band: f64) -> f64 {
    // Pair reflections at the payoff wall, then pair nearly equal images if
    // the starting spot is close to either wall.
    let pair = |offset: f64, gap: f64| {
        let near = x + offset;
        let exponent = if offset == 0.0 {
            0.0
        } else {
            -offset * (x - y + 0.5 * offset)
        };
        if exponent < -745.0 {
            return 0.0;
        }
        let change = -gap * (near - y + 0.5 * gap);
        let wall = -2.0 * near * y;
        exponent.exp()
            * (change.exp_m1() * wall.exp_m1() + (change + wall).exp() * (-2.0 * gap * y).exp_m1())
    };
    // With band >= 2 deviations, the ninth pair is below floating-point
    // precision relative to the leading pair.
    if x <= opposite {
        let mut sum = -(-2.0 * x * y).exp_m1();
        for index in 1..=8 {
            sum -= pair(2.0 * (f64::from(index) * band - x), 2.0 * x);
        }
        sum
    } else {
        let mut sum = pair(0.0, 2.0 * opposite);
        for index in 1..=8 {
            sum += pair(2.0 * f64::from(index) * band, 2.0 * opposite);
        }
        sum
    }
}

fn remote_knock_out_value(
    option: &DoubleBarrierOption,
    context: &PricingContext,
    density: &AbsorbingDistribution,
    rate: f64,
    dividend: f64,
) -> Result<Option<f64>> {
    let (drift, log_scale) = if option.option_type() == OptionType::Call {
        // Bound the lost call payoff by the asset on paths that touched, under asset-weighted drift.
        (
            density.drift + density.volatility.powi(2),
            context.spot_price().ln() - dividend * density.time,
        )
    } else {
        (density.drift, option.strike().ln() - rate * density.time)
    };
    let log_probability = density.log_exit_bound(drift);
    let log_roundoff = (0.5 * f64::EPSILON).ln();
    if log_probability < log_roundoff {
        let vanilla = AnalyticEuropeanEngine.price(option.vanilla(), context)?;
        return Ok((log_scale + log_probability <= vanilla.ln() + log_roundoff).then_some(vanilla));
    }
    // Near one wall the asset and cash moments can lose the whole payoff.
    // Use the single-wall price only if the other wall cannot change it at this precision.
    let near = density.initial.min(density.upper_distance);
    if near > 1e-6 * density.volatility * density.time.sqrt() {
        return Ok(None);
    }
    let (level, kind, omitted) = if density.initial <= density.upper_distance {
        (
            density.lower,
            BarrierType::DownAndOut,
            density.log_hit_bound(density.upper_distance, drift),
        )
    } else {
        (
            density.upper,
            BarrierType::UpAndOut,
            density.log_hit_bound(density.initial, -drift),
        )
    };
    if omitted >= log_roundoff {
        return Ok(None);
    }
    let single = option.lower.replace(BarrierOptionChanges {
        barrier_level: Some(level),
        barrier_type: Some(kind),
        rebate: Some(0.0),
        ..Default::default()
    })?;
    let price = AnalyticBarrierEngine.price(&single, context)?;
    Ok((log_scale + omitted <= price.ln() + log_roundoff).then_some(price))
}

fn vanilla_payoff_underflows(
    option: &DoubleBarrierOption,
    density: &AbsorbingDistribution,
    [rate, dividend]: [f64; 2],
) -> bool {
    let moneyness = log_ratio(density.spot, option.strike()) + (rate - dividend) * density.time;
    let (d1, d2) = super::european::black_scholes_arguments(
        moneyness,
        density.volatility,
        density.time.sqrt(),
    );
    let (argument, log_scale) = if option.option_type() == OptionType::Call {
        (d1, density.spot.ln() - dividend * density.time)
    } else {
        (-d2, option.strike().ln() - rate * density.time)
    };
    // The discounted paying leg bounds the vanilla payoff. Leave a log unit
    // of headroom below half the smallest subnormal for rounding.
    argument < -10.0
        && log_scale.is_finite()
        && log_scale - 0.5 * argument * argument < f64::from_bits(1).ln() - 2.0
}

fn analytic_price(option: &DoubleBarrierOption, context: &PricingContext) -> Result<f64> {
    let density = AbsorbingDistribution::new(
        option.lower_barrier(),
        option.upper_barrier(),
        option.expiry_time(),
        context,
    )?;
    let (rate, dividend) = crate::engines::flat_rates(context)?;
    let discount = -rate * density.time;
    let call = option.option_type() == OptionType::Call;
    let strike = option.strike();
    let knock_in = option.knock_in();
    let direct_value = if vanilla_payoff_underflows(option, &density, [rate, dividend]) {
        Some(0.0)
    } else if knock_in {
        if option.payoff_requires_touch() {
            Some(AnalyticEuropeanEngine.price(option.vanilla(), context)?)
        } else if let Ok(Some(surviving)) = density.narrow_knock_out(strike, call, discount) {
            // Use parity only when both prices are representable and the subtraction is stable.
            AnalyticEuropeanEngine
                .price(option.vanilla(), context)
                .ok()
                .filter(|&vanilla| surviving <= 0.9999 * vanilla)
                .map(|vanilla| vanilla - surviving)
        } else {
            None
        }
    } else {
        match remote_knock_out_value(option, context, &density, rate, dividend)? {
            Some(price) => Some(price),
            None => density.narrow_knock_out(strike, call, discount)?,
        }
    };
    let mut value = if let Some(value) = direct_value {
        value
    } else {
        let bounds = if call {
            [strike, f64::INFINITY]
        } else {
            [0.0, strike]
        };
        let cash = density.moment(0, bounds, discount + option.strike().ln(), knock_in)?;
        let asset = density.moment(1, bounds, discount, knock_in)?;
        if call { asset - cash } else { cash - asset }
    };
    if option.rebate() != 0.0 {
        value += if option.rebate_timing() == RebateTiming::AtHit && !option.knock_in() {
            density.hit_value(option.rebate(), rate)?
        } else {
            density.cash_value(option.rebate(), rate, !option.knock_in())?
        };
    }
    if !value.is_finite()
        || value
            < -1e-11
                * 1.0_f64
                    .max(context.spot_price())
                    .max(option.strike())
                    .max(option.rebate())
    {
        return Err(Error::ComputationFailure(
            "analytic double-barrier price is not representable".into(),
        ));
    }
    Ok(value.max(0.0))
}

pub(crate) fn hit_value(option: &DoubleBarrierOption, context: &PricingContext) -> Result<f64> {
    AbsorbingDistribution::new(
        option.lower_barrier(),
        option.upper_barrier(),
        option.expiry_time(),
        context,
    )?
    .hit_value(
        option.rebate(),
        context.natural_bsm_parameters()?.flat_risk_free_rate()?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrepresentable_double_barrier_transition_is_computation_failure() {
        let distribution = AbsorbingDistribution {
            initial: 0.5,
            upper_distance: 0.5,
            terminal_lower: 0.5,
            terminal_upper: -0.5,
            band: 1.0,
            lower: 1.0,
            upper: std::f64::consts::E,
            spot: 1.5,
            volatility: f64::MAX,
            drift: 0.0,
            time: 4.0,
        };
        assert!(matches!(
            distribution.moment(0, [0.0, 1.0], 0.0, false),
            Err(Error::ComputationFailure(_))
        ));
    }
}
