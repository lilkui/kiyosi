use crate::instruments::monitoring::{Monitoring, validate_life};
use crate::numerics::{
    LOG_DENSITY, adaptive_simpson, checked, checked_with_scale, log_add, log_difference,
    log_interval_mass, log_narrow_interval_mass, log_normal_cdf, log_normal_tail, log_ratio,
    scaled_cash, scaled_cdf, standardize,
};
use crate::{AnalyticEuropeanEngine, Error, OptionType, PricingContext, PricingEngine, Result};
use crate::{BarrierOption, RebateTiming};

/// Prices single-barrier vanilla options analytically with flat rates.
///
/// See [`Self::price`] for usage and scheduled-monitoring restrictions.
///
/// # References
///
/// Broadie, Glasserman and Kou (1997), [A Continuity Correction for Discrete Barrier Options][bgk].
///
/// [bgk]: https://business.columbia.edu/sites/default/files-efs/pubfiles/1845/bgk_mf.pdf
#[derive(Clone, Copy, Debug, Default)]
pub struct AnalyticBarrierEngine;

pub(crate) fn monitoring_resolved(
    option: &BarrierOption,
    (_, touched, finished): (bool, bool, bool),
    payoff_requires_touch: bool,
) -> bool {
    touched || finished || option.rebate() == 0.0 && payoff_requires_touch
}

pub(crate) fn resolved_price(
    option: &BarrierOption,
    context: &PricingContext,
) -> Result<Option<f64>> {
    resolved_price_with_state(
        option,
        context,
        option.state(context)?,
        option.payoff_requires_touch(),
    )
}

pub(super) fn resolved_price_with_state(
    option: &BarrierOption,
    context: &PricingContext,
    state: (bool, bool, bool),
    payoff_requires_touch: bool,
) -> Result<Option<f64>> {
    if !monitoring_resolved(option, state, payoff_requires_touch) {
        return Ok(None);
    }
    let (prior, touched, finished) = state;
    let time = context.valuation_time();
    let knock_in = option.barrier_type().is_knock_in();
    let cash = || {
        if option.rebate() == 0.0 {
            return Ok(0.0);
        }
        checked(scaled_cash(
            option.rebate(),
            context
                .model_parameters()
                .risk_free_curve()
                .log_factor(time, option.expiry_time())?,
        ))
    };
    if touched && !knock_in {
        return if option.rebate_timing() == RebateTiming::AtHit {
            Ok(Some(if prior { 0.0 } else { option.rebate() }))
        } else {
            cash().map(Some)
        };
    }
    if !touched && finished && knock_in {
        return cash().map(Some);
    }
    if !knock_in && option.rebate() == 0.0 && payoff_requires_touch {
        return Ok(Some(0.0));
    }
    if crate::engines::deterministic::enabled_until(context, option.expiry_time())? {
        return crate::engines::deterministic::vanilla(
            option.vanilla(),
            crate::engines::Payoff::vanilla(option.option_type(), option.strike(), false),
            context,
        )
        .map(Some);
    }
    AnalyticEuropeanEngine
        .price(option.vanilla(), context)
        .map(Some)
}
impl PricingEngine<BarrierOption> for AnalyticBarrierEngine {
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        crate::engines::flat_rates(context).map(|_| ())
    }
    /// Prices after validating flat rates, inclusive life and strictly prior history.
    ///
    /// Current boundary hits settle before future monitoring. Prior at-hit rebates are paid.
    /// Curve coverage is required only for remaining cash flows and stochastic evolution.
    /// Knock-outs use survival-weighted quadrature when closed-form
    /// payoff terms nearly cancel.
    /// A sole remaining expiry fixing uses the terminal payoff. Multiple remaining
    /// fixings use the Broadie-Glasserman-Kou (BGK) continuity correction based on
    /// the remaining observation spacing. The expiry fixing uses the contractual
    /// barrier. Unresolved schedules must end at expiry.
    ///
    /// # Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves or unsupported
    /// schedules. Returns [`Error::InvalidInput`] outside life, for impossible history, or outside required curve coverage.
    /// Non-finite or materially negative prices return [`Error::ComputationFailure`].
    /// Only rounding-sized negative prices are clipped to zero.
    /// Exhausted at-hit rebate integration returns [`Error::NonConvergence`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::*;
    /// # fn main() -> Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = BarrierOption::new(BarrierOptionTerms::new(OptionType::Call, 100.0,
    ///     start, Date::new(2026, 1, 1)?.start_of_day(), 120.0, BarrierType::UpAndOut))?;
    /// let context = PricingContext::new(BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
    ///     120.0, start.into())?;
    /// assert_eq!(AnalyticBarrierEngine.price(&option, &context)?, 0.0);
    /// # Ok(()) }
    /// ```
    ///
    /// # Greeks
    ///
    /// Computes requested scalar numerical Greeks with shared bump defaults.
    ///
    /// Expiry Greeks follow terminal payoffs. At a current touch, rate and
    /// volatility Greeks follow the resolved payoff. Spot derivatives can be
    /// undefined where a touch changes cash flows. Stencils crossing an
    /// observation or barrier that changes cash flows can leave measures absent.
    ///
    /// ## Errors
    ///
    /// Reuses [`crate::numerical_greeks`] validation and propagates [`Self::price`] errors.
    fn price(&self, option: &BarrierOption, context: &PricingContext) -> Result<f64> {
        self.validate_applicability(context)?;
        validate_life(option, context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::barrier(option, context);
        }
        if let Some(value) = resolved_price(option, context)? {
            return Ok(value);
        }
        context.validate_curve_coverage(option.expiry_time())?;
        if option
            .monitoring
            .future_observation_times(context.valuation_time())
            == [option.expiry_time()]
        {
            return crate::engines::quadrature::expiry_barrier_price(option, context);
        }
        analytic_price(option, context)
    }
}
fn analytic_price(option: &BarrierOption, context: &PricingContext) -> Result<f64> {
    let t = context.valuation_time().years_until(option.expiry_time());
    let spot = context.spot_price();
    let model = context.natural_bsm_parameters()?;
    let rate = model.flat_risk_free_rate()?;
    let dividend = model.flat_dividend_yield()?;
    let sigma = model.volatility();
    let upper = option.barrier_type().is_up();
    let knock_in = option.barrier_type().is_knock_in();
    let shift = analytic_log_shift(&option.monitoring, context, sigma)?;
    let strike_above = option.strike() > option.barrier_level();
    let requires_touch = option.payoff_requires_touch();
    let needs_vanilla = if requires_touch {
        knock_in
    } else if knock_in {
        upper == strike_above
    } else {
        upper != strike_above
    };
    let a = if needs_vanilla {
        AnalyticEuropeanEngine.price(option.vanilla(), context)?
    } else {
        0.0
    };
    let terminal_ratio = log_ratio(option.barrier_level(), spot);
    let ratio = terminal_ratio + shift;
    let carry = rate - dividend;
    let forward = context
        .exact_factor_log_forward_moneyness(option.expiry_time(), option.barrier_level())
        .unwrap_or(carry * t - terminal_ratio);
    let hit_value = if option.rebate() != 0.0 && option.rebate_timing() == RebateTiming::AtHit {
        hit_value(
            option.rebate(),
            ratio,
            forward - shift - 0.5 * sigma * sigma * t,
            carry - 0.5 * sigma * sigma,
            sigma,
            t,
            rate,
        )? + expiry_touch_adjustment(
            [ratio, shift, forward],
            [sigma, t],
            (option.rebate(), -rate * t),
            false,
        )?
    } else {
        0.0
    };
    let x = option.strike();
    let moneyness = log_ratio(spot, x);
    let ([width, x2, y1, y2], reflected) =
        barrier_terms(moneyness, [ratio, shift, forward], carry, sigma, t);
    let barrier_strike = log_ratio(option.barrier_level(), x);
    let call = option.option_type() == OptionType::Call;
    let eta = if upper { -1.0 } else { 1.0 };
    let phi = if call { 1.0 } else { -1.0 };
    let leg = |asset: f64, cash: f64, sign: f64, z: f64, forward: f64| {
        let difference = asset - cash;
        // Keep remote reflected tails in their scaled form.
        if asset > 0.0
            && difference.abs() <= f64::EPSILON.sqrt() * asset
            && forward.abs() < 0.5
            && z >= -55.0
        {
            // Separate the forward spread from the probability between the two CDF arguments.
            if let Some(mass) = log_narrow_interval_mass(z - sign * 0.5 * width, width) {
                return phi
                    * (cash * forward.exp_m1()
                        + sign * scaled_cash(asset, mass - log_normal_cdf(z)));
            }
        }
        phi * difference
    };
    let b = || {
        leg(
            scaled_cdf(spot, -dividend * t, phi * x2),
            scaled_cdf(x, -rate * t, phi * x2 - phi * width),
            phi,
            phi * x2,
            moneyness + carry * t,
        )
    };
    let reflected_forward = barrier_strike + shift + ratio + carry * t;
    let narrow_band = upper == call && barrier_strike.abs() <= width;
    // Complement paired CDFs, keeping the original leg scale for narrow knock-out quadrature.
    let complement =
        call == upper && (knock_in || !narrow_band) && eta * y1 > 0.0 && eta * (y1 - width) > 0.0;
    let side = if complement { -eta } else { eta };
    let c = || {
        let asset = reflected(spot, -dividend * t, side * y1, barrier_strike + shift, true);
        let cash = reflected(
            x,
            -rate * t,
            side * y1 - side * width,
            barrier_strike + shift,
            false,
        );
        let value = phi * (asset - cash);
        let scale = asset.max(cash);
        if call != upper
            && scale > 0.0
            && scale.is_finite()
            && value.abs() <= f64::EPSILON.sqrt() * scale
        {
            // The reflected payoff is a full lognormal option when the signs agree.
            let cash_weight = if ratio == 0.0 {
                0.0
            } else {
                2.0 * (carry / sigma / sigma - 0.5) * ratio
            };
            if cash_weight.is_finite() {
                return super::european::lognormal_price(
                    spot,
                    x,
                    reflected_forward,
                    (
                        cash_weight + 2.0 * ratio - dividend * t,
                        cash_weight - rate * t,
                    ),
                    sigma,
                    t.sqrt(),
                    phi,
                );
            }
        }
        Ok(eta * side * leg(asset, cash, side, side * y1, reflected_forward))
    };
    let d = || {
        eta * side
            * leg(
                reflected(spot, -dividend * t, side * y2, shift, true),
                reflected(x, -rate * t, side * y2 - side * width, shift, false),
                side,
                side * y2,
                reflected_forward,
            )
    };
    let e = || {
        if option.rebate() == 0.0 {
            return 0.0;
        }
        if shift == 0.0 {
            if let Some(survival) = super::binary_barrier::continuous_log_survival(
                ratio, forward, carry, sigma, t, false,
            ) {
                return scaled_cash(option.rebate(), survival - rate * t);
            }
        }
        scaled_cdf(option.rebate(), -rate * t, eta * x2 - eta * width)
            - reflected(
                option.rebate(),
                -rate * t,
                eta * y2 - eta * width,
                shift,
                false,
            )
    };
    let rebate = || {
        if option.rebate_timing() == RebateTiming::AtHit {
            hit_value
        } else {
            scaled_cdf(option.rebate(), -rate * t, -eta * x2 + eta * width)
                + reflected(
                    option.rebate(),
                    -rate * t,
                    eta * y2 - eta * width,
                    shift,
                    false,
                )
        }
    };
    let knock_out_value = |legs: [f64; 4]| -> Result<f64> {
        let [a, b, c, d] = legs;
        let payoff = a - b + c - d;
        let scale = legs.into_iter().map(f64::abs).fold(0.0, f64::max);
        if scale > 0.0 && scale.is_finite() && payoff.abs() <= f64::EPSILON.sqrt() * scale {
            let mut settings = crate::engines::QuadratureSettings {
                // A bounded payoff can lie entirely in the remote tail.
                integration_standard_deviations: if upper == call { 55.0 } else { 12.0 },
                ..Default::default()
            };
            if upper == call && !narrow_band {
                settings.asset_step_count = 8192;
            }
            let payoff = crate::engines::quadrature::continuous_barrier_price(
                option, context, settings, 0.0, shift,
            )?;
            return Ok(payoff + rebate());
        }
        Ok(payoff + rebate())
    };
    let value = if requires_touch {
        if knock_in { a + e() } else { rebate() }
    } else {
        match (call, knock_in, upper, strike_above) {
            (true, true, true, true) | (false, true, false, false) => a + e(),
            (true, true, true, false) | (false, true, false, true) => b() - c()? + d() + e(),
            (true, true, false, true) | (false, true, true, false) => c()? + e(),
            (true, true, false, false) | (false, true, true, true) => a - b() + d() + e(),
            (true, false, true, true) | (false, false, false, false) => rebate(),
            (true, false, true, false) | (false, false, false, true) => {
                knock_out_value([a, b(), c()?, d()])?
            }
            (true, false, false, true) | (false, false, true, false) => {
                knock_out_value([a, c()?, 0.0, 0.0])?
            }
            (true, false, false, false) | (false, false, true, true) => {
                knock_out_value([b(), d(), 0.0, 0.0])?
            }
        }
    };
    let scale = scaled_cash(spot, -dividend * t)
        .max(scaled_cash(x, -rate * t))
        .max(scaled_cash(option.rebate(), -rate * t));
    checked_with_scale(value, scale)
}

pub(super) fn barrier_terms(
    moneyness: f64,
    [ratio, shift, forward]: [f64; 3],
    carry: f64,
    sigma: f64,
    time: f64,
) -> ([f64; 4], impl Fn(f64, f64, f64, f64, bool) -> f64) {
    let root = time.sqrt();
    let width = sigma * root;
    let mu = carry / sigma / sigma - 0.5;
    let carry_time = carry * time;
    let argument = |distance| standardize(distance + carry_time, sigma, root) + 0.5 * width;
    let reflected = move |amount, discount, argument, barrier_strike, asset| {
        let exponent = if ratio == 0.0 {
            0.0
        } else {
            2.0 * (if asset { mu + 1.0 } else { mu }) * ratio
        };
        if argument < -10.0 && exponent > 0.0 {
            // Combine the reflection weight and Gaussian exponent before either rounds.
            let drift_shift = if asset { 0.5 } else { -0.5 };
            let direct =
                standardize(forward + (barrier_strike - shift), sigma, root) + drift_shift * width;
            let cross = if barrier_strike == 0.0 {
                0.0
            } else {
                2.0 * (ratio / width) * (barrier_strike / width)
            };
            let distance = ratio + barrier_strike + carry_time + drift_shift * width * width;
            return scaled_cash(
                amount,
                reflection_tail(
                    argument,
                    distance,
                    sigma,
                    root,
                    discount - 0.5 * direct * direct - cross,
                ),
            );
        }
        scaled_cdf(amount, discount + exponent, argument)
    };
    (
        [
            width,
            standardize(forward, sigma, root) + 0.5 * width,
            argument(2.0 * ratio + moneyness),
            argument(ratio + shift),
        ],
        reflected,
    )
}

// The final fixing can knock out paths that survive the shifted barrier.
pub(super) fn expiry_touch_adjustment(
    [ratio, shift, forward]: [f64; 3],
    [sigma, time]: [f64; 2],
    payment: (f64, f64),
    asset: bool,
) -> Result<f64> {
    if shift == 0.0 {
        return Ok(0.0);
    }
    let root = time.sqrt();
    let width = sigma * root;
    let terminal = standardize(-forward, sigma, root) + if asset { -0.5 } else { 0.5 } * width;
    if terminal.is_infinite() {
        return Ok(0.0);
    }
    let band = shift / width;
    let lower = terminal * shift.signum();
    let span = band.abs();
    let upper = lower + span;
    let initial_wall_distance = ratio.abs();
    let slope = 2.0 * (initial_wall_distance / width);
    // Survival removes the reflected density, whose multiplier is exp(slope * (z - upper)).
    let free_mass = log_interval_mass(lower, upper);
    let reflected_mass = if upper - slope < -10.0 {
        // Combine the density and reflection exponents at each edge before taking the tails.
        log_difference(
            log_normal_tail(upper - slope, -0.5 * upper * upper),
            log_normal_tail(lower - slope, -0.5 * lower * lower - slope * span),
        )
    } else {
        0.5 * slope * (slope - 2.0 * upper) + log_interval_mass(lower - slope, upper - slope)
    };
    if free_mass - reflected_mass > 0.01 {
        return checked(scaled_cash(
            payment.0,
            payment.1 + log_difference(free_mass, reflected_mass),
        ));
    }
    // An initial spot near the shifted wall can make the two masses nearly equal.
    surviving_band_value(
        [terminal, band],
        initial_wall_distance.ln() - width.ln(),
        0.0,
        payment,
    )
}

pub(super) fn surviving_band_value(
    [strike_normal, band_normal]: [f64; 2],
    log_initial_wall_distance: f64,
    terminal_wall_distance: f64,
    (amount, discount): (f64, f64),
) -> Result<f64> {
    let wall = strike_normal + band_normal;
    let peak = 0.0_f64.clamp(strike_normal.min(wall), strike_normal.max(wall));
    // Factor out the largest density and survival weights before integrating.
    let log_survival = |log_exponent: f64| {
        if log_exponent < -36.0 {
            log_exponent
        } else {
            (-(-log_exponent.exp()).exp_m1()).ln()
        }
    };
    let log_band = band_normal.abs().ln();
    let log_terminal = terminal_wall_distance.abs().ln();
    let log_crossing = std::f64::consts::LN_2 + log_initial_wall_distance;
    let survival = |fraction: f64| {
        log_survival(log_crossing + log_add(log_band + (-fraction).ln_1p(), log_terminal))
    };
    let survival_scale = survival(0.0);
    let mass = crate::engines::quadrature::integrate_barrier_band(
        strike_normal,
        band_normal,
        if band_normal.abs() * (1.0 + strike_normal.abs()) > 0.5 {
            4096
        } else {
            128
        },
        |z, fraction| (-0.5 * (z - peak) * (z + peak) + survival(fraction) - survival_scale).exp(),
    )?;
    checked(scaled_cash(
        amount,
        discount - 0.5 * peak * peak + LOG_DENSITY + log_band + survival_scale + mass.ln(),
    ))
}

fn reflection_tail(argument: f64, distance: f64, sigma: f64, root: f64, exponent: f64) -> f64 {
    if argument.is_finite() {
        log_normal_tail(argument, exponent)
    } else {
        // The argument can overflow while its reciprocal still contributes to the price.
        exponent + sigma.ln() + root.ln()
            - distance.abs().ln()
            - 0.5 * (2.0 * std::f64::consts::PI).ln()
    }
}

pub(super) fn log_hit_bound(distance: f64, toward: f64, volatility: f64, time: f64) -> f64 {
    let advance = toward.max(0.0) * time;
    let rounding = 8.0 * f64::EPSILON * distance.max(advance);
    let width = volatility * time.sqrt();
    let z = (distance - advance - rounding).max(0.0) / width;
    let reflected = std::f64::consts::LN_2 - 0.5 * z * z;
    if toward < 0.0 {
        // The probability of ever hitting also bounds a hit against the drift.
        let ever_hit = 2.0 * ((toward / volatility) * (distance / volatility));
        reflected.min(ever_hit)
    } else {
        reflected
    }
}

pub(crate) fn hit_value(
    amount: f64,
    log_barrier_over_spot: f64,
    terminal_mean: f64,
    drift: f64,
    sigma: f64,
    t: f64,
    rate: f64,
) -> Result<f64> {
    let variance = sigma * sigma;
    let distance = log_barrier_over_spot.abs();
    let direction = log_barrier_over_spot.signum();
    let drift = -direction * drift;
    let terminal = direction * terminal_mean;
    if variance == 0.0 {
        return if drift >= 0.0 {
            Ok(0.0)
        } else {
            checked(scaled_cdf(
                amount,
                rate * (distance / drift),
                standardize(terminal, sigma, t.sqrt()),
            ))
        };
    }
    let squared_drift = drift * drift;
    let rate_term = 2.0 * rate * variance;
    let discriminant = squared_drift + rate_term;
    let scale = squared_drift.max(rate_term.abs());
    if discriminant < 0.0 || rate < 0.0 && discriminant <= 16.0 * f64::EPSILON * scale {
        return integrated_hit_value(amount, distance, drift, sigma, t, rate);
    }
    let root = discriminant.sqrt();
    let root_time = t.sqrt();
    let first_exponent = if drift < 0.0 {
        -2.0 * rate / (root - drift)
    } else {
        (-drift - root) / variance
    };
    let second_exponent = if drift > 0.0 {
        2.0 * rate / (root + drift)
    } else {
        (-drift + root) / variance
    };
    let first_weight = first_exponent * distance;
    // Near a forward hit, preserve the terminal gap and rationalize root + drift.
    let first_distance = if drift < 0.0 && rate_term.abs() <= 0.5 * squared_drift {
        terminal + rate_term / (root - drift) * t
    } else {
        root * t - distance
    };
    let first_argument = standardize(first_distance, sigma, root_time);
    let first = scaled_cdf(amount, first_weight, first_argument);
    let reflected_distance = -root * t - distance;
    let second_argument = standardize(reflected_distance, sigma, root_time);
    let second = if second_argument < -10.0 && second_exponent > 0.0 {
        scaled_cash(
            amount,
            reflection_tail(
                second_argument,
                reflected_distance,
                sigma,
                root_time,
                first_weight - 0.5 * first_argument * first_argument,
            ),
        )
    } else {
        scaled_cdf(amount, second_exponent * distance, second_argument)
    };
    checked(first + second)
}

// Inverse square-root time removes the first-passage density singularity at zero.
fn integrated_hit_value(
    amount: f64,
    distance: f64,
    drift: f64,
    sigma: f64,
    time: f64,
    rate: f64,
) -> Result<f64> {
    if amount == 0.0 || distance == 0.0 {
        return Ok(amount);
    }
    let log_payout_bound = amount.ln() + (-rate * time).max(0.0);
    let log_underflow = f64::from_bits(1).ln() - std::f64::consts::LN_2;
    if log_payout_bound + log_hit_bound(distance, -drift, sigma, time) < log_underflow {
        return Ok(0.0);
    }
    let root = time.sqrt();
    let lower = distance / sigma / root;
    let drift_width = drift / sigma * root;
    if lower == 0.0 {
        return Ok(amount);
    }
    let endpoint = -0.5 * (lower + drift_width).powi(2) - rate * time;
    let coefficient = 0.5 * drift_width * drift_width + rate * time;
    let stationary = if coefficient > 0.0 {
        (lower * (2.0 * coefficient).sqrt()).sqrt()
    } else {
        0.0
    };
    let peak = if stationary > lower {
        -lower * drift_width - lower * (2.0 * coefficient).sqrt()
    } else {
        endpoint
    };
    if !lower.is_finite() || !peak.is_finite() {
        return Err(Error::ComputationFailure(
            "barrier hit integral is not representable".into(),
        ));
    }
    let upper = lower + if lower < 1.0 { 12.0 } else { 40.0 / lower };
    let density = |value: f64| {
        let ratio = lower / value;
        let standardized = value + drift_width * ratio;
        (-0.5 * standardized * standardized - rate * time * ratio * ratio - peak).exp()
    };
    let mut integral = 0.0;
    let mut left = lower;
    while left < upper {
        let right = upper.min(2.0 * left);
        let samples = [
            density(left),
            density(left + (right - left) / 2.0),
            density(right),
        ];
        let estimate = (right - left) * (samples[0] + 4.0 * samples[1] + samples[2]) / 6.0;
        integral += adaptive_simpson(
            &|value| Ok(density(value)),
            [left, right],
            samples,
            estimate,
            1e-13 * (right - left) / (upper - lower).max(1.0),
            20,
        )?;
        left = right;
    }
    if integral == 0.0 {
        return Ok(0.0);
    }
    checked(scaled_cash(
        amount,
        peak + (2.0 / std::f64::consts::PI).sqrt().ln() + integral.ln(),
    ))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Observation counts fit exactly in f64."
)]
pub(crate) fn analytic_log_shift(
    option: &Monitoring,
    context: &PricingContext,
    sigma: f64,
) -> Result<f64> {
    let spot = context.spot_price();
    let upper = option.barrier_type().is_up();
    if option.continuous() {
        Ok(0.0)
    } else {
        let valuation = context.valuation_time();
        let remaining = option.future_observation_times(valuation);
        let expiry = option.expiry_time();
        if remaining.last() != Some(&expiry) {
            return Err(Error::UnsupportedOperation(
                "analytic monitoring must end at expiry".into(),
            ));
        }
        // shortcut: BGK approximates scheduled monitoring; use a numerical engine for exact fixings.
        let spacing = valuation.years_until(expiry) / remaining.len() as f64;
        let shift =
            (if upper { 1.0 } else { -1.0 }) * 0.582_597_157_939_010_7 * sigma * spacing.sqrt();
        let ratio = log_ratio(option.barrier_level(), spot) + shift;
        let barrier = option.barrier_level() * shift.exp();
        let breached = if barrier.is_finite() && barrier > 0.0 {
            if upper {
                spot >= barrier
            } else {
                spot <= barrier
            }
        } else if upper {
            ratio <= 0.0
        } else {
            ratio >= 0.0
        };
        if breached {
            return Err(Error::UnsupportedOperation(
                "spot breaches shifted analytic barrier".into(),
            ));
        }
        Ok(shift)
    }
}
