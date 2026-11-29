use crate::numerics::{checked, log_difference, log_mean_exponential, log_ratio, scaled_cash};
use crate::{ArithmeticAveragePriceOption, GeometricAveragePriceOption};
use crate::{Error, PricingContext, PricingEngine, Result};

/// Prices continuously monitored geometric average-price Asian options under BSM.
///
/// Supports deterministic risk-free-rate and dividend-yield curves.
/// Shared instances support concurrent pricing; see [`Self::price`].
#[derive(Clone, Copy, Debug, Default)]
pub struct AnalyticGeometricAveragePriceEngine;

/// Approximates continuously monitored arithmetic average-price Asian option prices.
///
/// Requires constant rates before expiry, including single-fixing contracts.
/// Fits a lognormal distribution to the first two moments of the remaining average,
/// using the Turnbull-Wakeman (Levy-compatible) moment-matching approximation.
/// Shared instances support concurrent pricing; see [`Self::price`].
#[derive(Clone, Copy, Debug, Default)]
pub struct TurnbullWakemanArithmeticAveragePriceEngine;

fn exprel(x: f64) -> f64 {
    if x == 0.0 { 1.0 } else { x.exp_m1() / x }
}
fn divided_exprel(x: f64, y: f64) -> f64 {
    if x.abs().max(y.abs()) < 0.5 {
        let (mut sum, mut homogeneous, mut power, mut factorial) = (0.5, 1.0, 1.0, 2.0);
        for n in 1..=16 {
            power *= y;
            homogeneous = x * homogeneous + power;
            factorial *= f64::from(n + 2);
            sum += homogeneous / factorial;
        }
        sum
    } else if (x - y).abs() < 1e-5 {
        let midpoint = f64::midpoint(x, y);
        ((midpoint - 1.0) * midpoint.exp() + 1.0) / (midpoint * midpoint)
    } else {
        (exprel(x) - exprel(y)) / (x - y)
    }
}
fn divided_exprel_increment_ratio(x: f64, y: f64, h: f64) -> f64 {
    // Factor out h rather than subtracting nearly equal moments.
    if (x + h).abs().max(y.abs()) < 0.5 {
        let (mut sum, mut two, mut three, mut power, mut factorial) =
            (1.0 / 6.0, 1.0, 1.0, 1.0, 6.0);
        for n in 1..=16 {
            power *= y;
            two = x * two + power;
            three = (x + h) * three + two;
            factorial *= f64::from(n + 3);
            sum += three / factorial;
        }
        sum
    } else {
        let increment = (x.exp() * exprel(h) - exprel(x)) / (x + h);
        (increment - divided_exprel(x, y)) / (x + h - y)
    }
}

impl PricingEngine<GeometricAveragePriceOption> for AnalyticGeometricAveragePriceEngine {
    /// Prices a geometric average-price option, including forward-start averaging and history.
    ///
    /// # Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Returns [`Error::UnsupportedOperation`] for non-BSM models,
    /// [`Error::InvalidInput`] outside life or curve coverage,
    /// for inconsistent history, and
    /// [`Error::ComputationFailure`] for non-finite calculations.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{PricingEngine, AnalyticGeometricAveragePriceEngine, GeometricAveragePriceOption,
    ///     BlackScholesMertonParameters, PricingContext, Date, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = GeometricAveragePriceOption::new(OptionType::Call, 100.0,
    ///     start, start, Date::new(2026, 1, 1)?.start_of_day(), None)?;
    /// let context = PricingContext::new(BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?, 100.0, start.into())?;
    /// assert!((AnalyticGeometricAveragePriceEngine.price(&option, &context)? - 5.035867546515384).abs() < 1e-12);
    /// # Ok(()) }
    /// ```
    ///
    /// # Greeks
    ///
    /// Returns requested Greeks using shared scalar finite differences.
    ///
    /// Time Greeks are unavailable when a stencil crosses the history boundary;
    /// expiry Greeks follow terminal payoffs, with time Greeks absent. See [`Self::price`] for a setup example.
    ///
    /// ## Errors
    ///
    /// Returns [`Error::ComputationFailure`] for non-finite derivatives,
    /// and propagates pricing and feasible bumped-pricing errors.
    /// Measures that require unavailable stencils are absent.
    fn price(&self, option: &GeometricAveragePriceOption, context: &PricingContext) -> Result<f64> {
        context.natural_bsm_parameters()?;
        let o = &option.0;
        let tau = o.validate(context)?;
        if tau == 0.0 {
            return o.settlement(context);
        }
        o.coverage(context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::average(o, context, true);
        }
        if o.period() == 0.0 {
            return crate::AnalyticEuropeanEngine.price(&o.terms, context);
        }
        let valuation = context.valuation_time();
        let start = o.averaging_start;
        let expiry = o.terms.expiry_time();
        let period = o.period();
        let lead = valuation.years_until(start).max(0.0);
        let future = valuation.max(start).years_until(expiry);
        let weight = future / period;
        let model = context.natural_bsm_parameters()?;
        let sigma = model.volatility();
        let mut times = vec![valuation, start.max(valuation), expiry];
        for curve in [model.risk_free_curve(), model.dividend_curve()] {
            let remaining = curve.nodes_after(valuation);
            let active = remaining.partition_point(|&time| time < expiry);
            for chunk in remaining[..active].chunks(1024) {
                crate::cancellation::check()?;
                times.extend_from_slice(chunk);
            }
        }
        times.sort_unstable();
        crate::cancellation::check()?;
        times.dedup();
        let mut carry = 0.0;
        for pair in times.windows(2) {
            crate::cancellation::check()?;
            let from = pair[0];
            let to = pair[1];
            let interval = -model.risk_free_curve().log_factor(from, to)?
                + model.dividend_curve().log_factor(from, to)?;
            let remaining = if to <= start {
                period
            } else {
                from.years_until(expiry).midpoint(to.years_until(expiry))
            };
            carry += interval * (remaining / period);
        }
        // Keep the averaging weight with the time scale so volatility retains its precision.
        let root_time = weight * (lead + future / 3.0).sqrt();
        let deviation = sigma * root_time;
        let mut log_forward = carry - weight * 0.5 * sigma * sigma * (lead + future / 2.0)
            + 0.5 * deviation * deviation;
        if valuation > start {
            log_forward += (start.years_until(valuation) / period)
                * log_ratio(o.realized.unwrap_or(0.0), context.spot_price());
        }
        let log_discount = model.risk_free_curve().log_factor(valuation, expiry)?;
        checked(crate::engines::analytic::european::lognormal_price(
            context.spot_price(),
            o.terms.strike(),
            log_ratio(context.spot_price(), o.terms.strike()) + log_forward,
            (log_forward + log_discount, log_discount),
            sigma,
            root_time,
            o.sign(),
        )?)
    }
}
impl PricingEngine<ArithmeticAveragePriceOption> for TurnbullWakemanArithmeticAveragePriceEngine {
    fn greek_method(
        &self,
        option: &ArithmeticAveragePriceOption,
        context: &PricingContext,
    ) -> Result<crate::GreekMethod> {
        self.validate_applicability(context)?;
        if context.valuation_time() != option.expiry_time() {
            crate::engines::flat_rates(context)?;
        }
        Ok(crate::GreekMethod::for_valuation(
            option,
            context,
            crate::GreekMethod::Numerical,
        ))
    }

    /// Prices the arithmetic approximation, settling realized history at expiry.
    ///
    /// See [`AnalyticGeometricAveragePriceEngine::price`] for the market setup.
    ///
    /// # Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Reuses geometric life/history errors, then returns
    /// [`Error::UnsupportedOperation`] for nonconstant rate curves before expiry,
    /// [`Error::InvalidInput`] for curve coverage, or
    /// [`Error::ComputationFailure`] for invalid moments or non-finite results.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::PricingEngine;
    /// use kiyosi::{TurnbullWakemanArithmeticAveragePriceEngine, ArithmeticAveragePriceOption,
    ///     BlackScholesMertonParameters, PricingContext, Date, OptionType, GreeksRequest, Greek};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = ArithmeticAveragePriceOption::new(OptionType::Call, 100.0,
    ///     start, start, Date::new(2026, 1, 1)?.start_of_day(), None)?;
    /// let context = PricingContext::new(BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?, 100.0, start.into())?;
    /// let result = TurnbullWakemanArithmeticAveragePriceEngine.price_with_greeks(
    ///     &option, &context, GreeksRequest::new([Greek::Delta]))?;
    /// assert!((result.price() - 5.246501860362777).abs() < 1e-12);
    /// assert!(result.require(Greek::Delta)? > 0.0);
    /// # Ok(()) }
    /// ```
    ///
    /// # Greeks
    ///
    /// Returns requested Greeks using shared scalar finite differences.
    ///
    /// Time Greeks are unavailable when a stencil crosses the history boundary;
    /// expiry Greeks follow terminal payoffs, with time Greeks absent. See [`Self::price`] for a setup example.
    ///
    /// ## Errors
    ///
    /// Returns [`Error::ComputationFailure`] for non-finite derivatives,
    /// and propagates pricing and feasible bumped-pricing errors.
    /// Measures that require unavailable stencils are absent.
    fn price(
        &self,
        option: &ArithmeticAveragePriceOption,
        context: &PricingContext,
    ) -> Result<f64> {
        let model = context.natural_bsm_parameters()?;
        let o = &option.0;
        let tau = o.validate(context)?;
        if tau == 0.0 {
            return o.settlement(context);
        }
        let (rate, dividend) = crate::engines::flat_rates(context)?;
        o.coverage(context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::average(o, context, false);
        }
        if o.period() == 0.0 {
            return crate::AnalyticEuropeanEngine.price(&o.terms, context);
        }
        let carry = rate - dividend;
        let sigma = model.volatility();
        let period = o.period();
        let valuation = context.valuation_time();
        let lead = valuation.years_until(o.averaging_start).max(0.0);
        let elapsed = o.averaging_start.years_until(valuation);
        let delta = valuation
            .max(o.averaging_start)
            .years_until(o.terms.expiry_time());
        let carry_time = carry * delta;
        let large_carry = carry_time >= 256.0;
        let log_average_growth = log_mean_exponential(carry_time);
        let log_mean = carry * lead + log_average_growth;
        if !log_mean.is_finite() {
            return Err(Error::ComputationFailure(
                "invalid arithmetic moment".into(),
            ));
        }
        let strike = o.strike_residual(valuation, o.terms.strike(), 0.0);
        let scale = if elapsed > 0.0 { tau / period } else { 1.0 };
        let log_asset = log_mean + scale.ln();
        let log_discount = -rate * tau;
        let log_asset_discount = if carry > 0.0 {
            // Cancel the carry against the cash discount before adding the average growth factor.
            -dividend * tau + log_mean_exponential(-carry_time) + scale.ln()
        } else {
            log_asset + log_discount
        };
        if strike <= 0.0 {
            if o.sign() < 0.0 {
                return Ok(0.0);
            }
            return checked(
                scaled_cash(-strike, log_discount)
                    + scaled_cash(context.spot_price(), log_asset_discount),
            );
        }
        let spot = context.spot_price();
        let relative = -o.strike_residual(valuation, o.terms.strike(), spot) / strike;
        let moneyness = if relative.abs() < 0.5 {
            relative.ln_1p() + log_mean
        } else {
            log_ratio(spot, strike) + log_asset
        };
        let vol2 = sigma * sigma;
        let variance_increment = vol2 * delta;
        let adjusted_vol = if large_carry {
            // After normalizing by the squared mean, the log moment ratio is
            // h - log1p(h/y) - log1p(h/(2y)), with h = variance_increment and
            // y = carry_time. Terms proportional to exp(-y) are below roundoff.
            let log1p_ratio = |x: f64| if x == 0.0 { 1.0 } else { x.ln_1p() / x };
            let relative = variance_increment / carry_time;
            let normalized_time =
                1.0 - (log1p_ratio(relative) + 0.5 * log1p_ratio(0.5 * relative)) / carry_time;
            sigma * ((lead + delta * normalized_time) / tau).sqrt()
        } else if vol2 * tau < 1e-4 {
            let mean = exprel(carry_time);
            let coefficient = 2.0
                * delta
                * divided_exprel_increment_ratio(2.0 * carry_time, carry_time, variance_increment)
                / (mean * mean);
            let excess = vol2 * coefficient;
            let variance_time = lead
                + coefficient
                    * if excess == 0.0 {
                        1.0
                    } else {
                        excess.ln_1p() / excess
                    };
            let log_variance = vol2 * variance_time;
            if !log_variance.is_finite() || log_variance < -1e-12 {
                return Err(Error::ComputationFailure(
                    "invalid arithmetic variance".into(),
                ));
            }
            sigma * (variance_time / tau).max(0.0).sqrt()
        } else {
            let second_argument = 2.0 * carry_time + variance_increment;
            let log_divided = if second_argument > 512.0 {
                log_difference(log_mean_exponential(second_argument), log_average_growth)
                    - (second_argument - carry_time).ln()
            } else {
                divided_exprel(second_argument, carry_time).ln()
            };
            let variance =
                vol2 * lead + std::f64::consts::LN_2 + log_divided - 2.0 * log_average_growth;
            if !variance.is_finite() || variance < -1e-12 {
                return Err(Error::ComputationFailure(
                    "invalid arithmetic variance".into(),
                ));
            }
            (variance.max(0.0) / tau).sqrt()
        };
        if !adjusted_vol.is_finite() {
            return Err(Error::ComputationFailure(
                "invalid arithmetic variance".into(),
            ));
        }
        if adjusted_vol == 0.0 {
            let distance = o.sign() * moneyness;
            if distance <= 0.0 {
                return Ok(0.0);
            }
            let (amount, log_discount) = if o.sign() > 0.0 {
                (spot, log_asset_discount)
            } else {
                (strike, log_discount)
            };
            return checked(crate::numerics::discounted_product(
                amount,
                -(-distance).exp_m1(),
                log_discount,
            ));
        }
        checked(crate::engines::analytic::european::lognormal_price(
            spot,
            strike,
            moneyness,
            (log_asset_discount, log_discount),
            adjusted_vol,
            tau.sqrt(),
            o.sign(),
        )?)
    }
}
