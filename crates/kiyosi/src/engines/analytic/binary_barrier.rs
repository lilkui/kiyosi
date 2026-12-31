use super::barrier::{
    analytic_log_shift, barrier_terms, expiry_touch_adjustment, hit_value, surviving_band_value,
};
use crate::instruments::monitoring::validate_life;
use crate::numerics::{
    checked, log_add, log_difference, log_interval_mass, log_narrow_interval_mass, log_normal_cdf,
    log_normal_tail, log_ratio, scaled_cash, scaled_cdf, standardize,
};
use crate::{
    AnalyticDigitalEngine, DigitalOption, OptionType, PricingContext, PricingEngine, Result,
};
use crate::{BinaryBarrierOption, SettlementTiming, TouchOption};

use crate::instruments::binary_barrier::{Contract, Settlement};
/// Prices binary barriers and single-touch contracts analytically with flat rates.
///
/// See [`Self::price`] for usage and scheduled-monitoring restrictions.
///
/// Prices a binary barrier or touch contract with strictly prior history.
///
/// Equality counts as a touch before future monitoring. Unresolved scheduled
/// schedules must end at expiry. A sole remaining expiry fixing uses the
/// terminal payoff. Multiple remaining fixings use the Broadie-Glasserman-Kou
/// (BGK) continuity correction based on their remaining spacing. The expiry
/// fixing uses the contractual barrier.
/// Binary knock-outs integrate the surviving payoff directly
/// over narrow paying intervals. Terminal binary equality at strike pays zero.
/// Settled cash flows do not require curve coverage through expiry.
///
/// # Errors
///
/// Missing required history returns [`crate::Error::MissingHistory`];
/// see the [caller-supplied history contract](crate).
///
/// Returns [`crate::Error::UnsupportedOperation`] for nonconstant rate curves or unsupported
/// schedules. Returns [`crate::Error::InvalidInput`] outside life, for impossible history, or outside required curve coverage.
/// Non-finite results return [`crate::Error::ComputationFailure`].
/// Exhausted at-hit payment integration returns [`crate::Error::NonConvergence`].
///
/// # Examples
///
/// ```rust
/// use kiyosi::*;
/// # fn main() -> Result<()> {
/// let start = Date::new(2025, 1, 1)?.start_of_day();
/// let mut terms = TouchOptionTerms::new(start, Date::new(2026, 1, 1)?.start_of_day(), 120.0, BarrierType::UpAndIn);
/// terms.settlement_timing = SettlementTiming::AtHit;
/// let option = TouchOption::cash(terms, 10.0)?;
/// let context = PricingContext::new(BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?, 120.0, start.into())?;
/// assert_eq!(AnalyticBinaryBarrierEngine.price(&option, &context)?, 10.0);
/// # Ok(()) }
/// ```
///
/// # Greeks
///
/// Computes requested numerical Greeks with shared bump defaults; see [`Self::price`].
///
/// Expiry Greeks follow terminal payoffs. Before expiry at positive BSM volatility,
/// spot derivatives can be undefined where a touch changes cash flows. Rate
/// and volatility Greeks follow the resolved payoff. Stencils crossing observations
/// or barriers that change cash flows can leave Greeks absent.
///
/// ## Errors
///
/// Reuses [`crate::numerical_greeks`] validation and propagates pricing errors.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnalyticBinaryBarrierEngine;

// Log probability of the fixing interval and the corresponding log discount.
pub(crate) fn fixing_mass(
    context: &PricingContext,
    expiry: crate::Timestamp,
    lower: f64,
    upper: f64,
    asset: bool,
) -> Result<(f64, f64)> {
    let model = context.bsm_parameters()?;
    let valuation = context.valuation_time();
    let risk = model.risk_free_curve().log_factor(valuation, expiry)?;
    let dividend = model.dividend_curve().log_factor(valuation, expiry)?;
    let root = model
        .variance_time_convention()
        .year_fraction(valuation, expiry)?
        .sqrt();
    let sigma = model.volatility();
    let bound = |level| {
        let forward = context.log_forward_moneyness(expiry, level, dividend - risk);
        let (d1, d2) = super::european::black_scholes_arguments(forward, sigma, root);
        if asset { -d1 } else { -d2 }
    };
    let low = bound(lower);
    let high = bound(upper);
    let span = standardize(log_ratio(upper, lower), sigma, root);
    let mass = log_narrow_interval_mass(low + 0.5 * span, span)
        .unwrap_or_else(|| log_interval_mass(low, high));
    Ok((mass, if asset { dividend } else { risk }))
}

impl Contract<'_> {
    fn vanilla(&self, context: &PricingContext) -> Result<f64> {
        if let Some(digital) = self.digital {
            AnalyticDigitalEngine.price(digital, context)
        } else {
            crate::engines::deterministic::touch_value_at_expiry(self, context)
        }
    }
    pub(crate) fn expiry_fixing_price(&self, context: &PricingContext) -> Result<f64> {
        let barrier = self.monitoring.barrier_level();
        let knock_in = self.monitoring.barrier_type().is_knock_in();
        let expiry = self.monitoring.expiry_time();
        let (mut lower, mut upper) =
            if let (Some(upper), Some(amount)) = (self.upper_barrier, self.payout) {
                if knock_in {
                    // Sum the two tails directly so rare touches survive rounding.
                    let (left, discount) = fixing_mass(context, expiry, 0.0, barrier, false)?;
                    let (right, _) = fixing_mass(context, expiry, upper, f64::INFINITY, false)?;
                    return checked(scaled_cash(amount, discount + log_add(left, right)));
                }
                (barrier, upper)
            } else if self.monitoring.barrier_type().is_up() == knock_in {
                (barrier, f64::INFINITY)
            } else {
                (0.0, barrier)
            };
        if let Some(digital) = self.digital {
            match digital.option_type() {
                OptionType::Call => lower = lower.max(digital.strike()),
                OptionType::Put => upper = upper.min(digital.strike()),
            }
        }
        if lower >= upper {
            return Ok(0.0);
        }
        let (mass, discount) = fixing_mass(context, expiry, lower, upper, self.payout.is_none())?;
        checked(scaled_cash(
            self.payout.unwrap_or(context.spot_price()),
            discount + mass,
        ))
    }

    fn price(&self, context: &PricingContext) -> Result<f64> {
        let option = self.monitoring;
        let model = context.natural_bsm_parameters()?;
        let rate = model.flat_risk_free_rate()?;
        let dividend = model.flat_dividend_yield()?;
        let valuation = context.valuation_time();
        validate_life(option, context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::binary(self, context);
        }
        let t = valuation.years_until(option.expiry_time());
        let knock_in = option.barrier_type().is_knock_in();
        let at_hit = self.timing == SettlementTiming::AtHit;
        match self.settlement(context)? {
            Settlement::Value(value) => return Ok(value),
            Settlement::AtExpiry => return self.vanilla(context),
            Settlement::Pending => {}
        }
        if self.payoff_requires_touch() {
            return if knock_in {
                self.vanilla(context)
            } else {
                Ok(0.0)
            };
        }
        context.validate_curve_coverage(option.expiry_time())?;
        if option.future_observation_times(valuation) == [option.expiry_time()] {
            return self.expiry_fixing_price(context);
        }
        let spot = context.spot_price();
        let sigma = model.volatility();
        let upper = option.barrier_type().is_up();
        let shift = analytic_log_shift(option, context, sigma)?;
        let terminal_ratio = log_ratio(option.barrier_level(), spot);
        let ratio = terminal_ratio + shift;
        let carry = rate - dividend;
        let forward = context
            .exact_factor_log_forward_moneyness(option.expiry_time(), option.barrier_level())
            .unwrap_or(carry * t - terminal_ratio);
        let asset = self.payout.is_none();
        let amount = self.payout.unwrap_or(spot);
        let discount_rate = if asset { dividend } else { rate };
        let discount = -discount_rate * t;
        if at_hit {
            // Under the share measure the asset pays one share at the shifted
            // wall. This avoids forming the shifted barrier in price space.
            let drift_shift = if asset { 0.5 } else { -0.5 } * sigma * sigma;
            return checked(
                hit_value(
                    amount,
                    ratio,
                    forward - shift + drift_shift * t,
                    carry + drift_shift,
                    sigma,
                    t,
                    discount_rate,
                )? + expiry_touch_adjustment(
                    [ratio, shift, forward],
                    [sigma, t],
                    (amount, discount),
                    asset,
                )?,
            );
        }
        // Survival alone pays when the strike lies outside the surviving region.
        let digital = self.digital.filter(|digital| {
            knock_in
                || match (upper, digital.option_type()) {
                    (true, OptionType::Put) => digital.strike() < option.barrier_level(),
                    (false, OptionType::Call) => digital.strike() > option.barrier_level(),
                    _ => true,
                }
        });
        if digital.is_none() && sigma * sigma == 0.0 {
            let probability = hit_value(1.0, terminal_ratio, forward, carry, sigma, t, 0.0)?;
            let weight = if knock_in {
                probability
            } else {
                1.0 - probability
            };
            return if weight == 0.0 {
                Ok(0.0)
            } else {
                checked(scaled_cash(amount, discount + weight.ln()))
            };
        }
        let strike = digital.map_or(option.barrier_level(), DigitalOption::strike);
        let strike_above = strike > option.barrier_level();
        let direction = digital.map(DigitalOption::option_type);
        let call = direction == Some(OptionType::Call);
        let ([width, x2, y1, y2], reflected) = barrier_terms(
            log_ratio(spot, strike),
            [ratio, shift, forward],
            carry,
            sigma,
            t,
        );
        let x1 = digital.map_or(x2, |_| {
            let gap = context.log_forward_moneyness(option.expiry_time(), strike, carry * t);
            standardize(gap, sigma, t.sqrt()) + 0.5 * width
        });
        let barrier_strike = log_ratio(option.barrier_level(), strike);
        let phi = if direction.is_some() {
            if call { 1.0 } else { -1.0 }
        } else if knock_in == upper {
            1.0
        } else {
            -1.0
        };
        let eta = if upper { -1.0 } else { 1.0 };
        if direction.is_none() && !knock_in && shift == 0.0 {
            if let Some(survival) = continuous_log_survival(ratio, forward, carry, sigma, t, asset)
            {
                return checked(scaled_cash(amount, discount + survival));
            }
        }
        let payoff_shift = if asset { 0.0 } else { width };
        let band_normal = barrier_strike / width;
        let strike_normal = payoff_shift - x1;
        let distance = ratio.abs() / width;
        if !knock_in
            && direction.is_some()
            && shift == 0.0
            && distance <= 1e-6
            && strike_normal.is_finite()
            && band_normal.is_finite()
        {
            // Moving the terminal cutoff to the strike multiplies the reflected
            // density by exp(-2xy), with x and y the two distances to the barrier.
            let z = -eta * strike_normal;
            let crossing = 2.0 * distance * band_normal.abs();
            let log_distance = ratio.abs().ln() - width.ln();
            let tail = log_add(
                log_survival(distance, log_distance, z - distance, z) - crossing,
                log_normal_cdf(z) + (-(-crossing).exp_m1()).ln(),
            );
            if upper != call {
                return checked(scaled_cash(amount, discount + tail));
            }
            if let Some(total) = continuous_log_survival(ratio, forward, carry, sigma, t, asset) {
                if total - tail > 0.01 {
                    return checked(scaled_cash(amount, discount + log_difference(total, tail)));
                }
                // When the density falls from the strike, trim the band after
                // forty log units so a remote wall cannot stretch the panels.
                let span = if z > 0.0 {
                    band_normal.abs().min(80.0 / (z.hypot(80.0_f64.sqrt()) + z))
                } else {
                    band_normal.abs()
                };
                return surviving_band_value(
                    [strike_normal, span.copysign(band_normal)],
                    log_distance,
                    band_normal.abs() - span,
                    (amount, discount),
                );
            }
        }
        if !knock_in
            && direction.is_some()
            && upper == call
            && band_normal != 0.0
            && band_normal.abs() <= 0.01
            && strike_normal.is_finite()
        {
            return surviving_band_value(
                [strike_normal, band_normal],
                ratio.abs().ln() - width.ln(),
                shift / width,
                (amount, discount),
            );
        }
        let f1 = || scaled_cdf(amount, discount, phi * x1 - phi * payoff_shift);
        let f2 = || scaled_cdf(amount, discount, phi * x2 - phi * payoff_shift);
        // Both cumulative probabilities can round to one in the same tail.
        let direct_band = || {
            let mass = log_interval_mass(phi * (x2 - payoff_shift), phi * (x1 - payoff_shift));
            scaled_cash(amount, discount + mass)
        };
        // Only paired reflections can use complementary tails without a constant term.
        let complement = direction.is_some() && upper == call && eta * (y1 - payoff_shift) > 0.0;
        let side = if complement { -eta } else { eta };
        let reflected_payoff = |y: f64, gap| {
            eta * side * reflected(amount, discount, side * (y - payoff_shift), gap, asset)
        };
        let f3 = || reflected_payoff(y1, barrier_strike + shift);
        let f4 = || reflected_payoff(y2, shift);
        let value = if direction.is_none() {
            if knock_in { f2() + f4() } else { f2() - f4() }
        } else {
            match (call, knock_in, upper, strike_above) {
                (true, true, true, true) | (false, true, false, false) => f1(),
                (true, true, true, false) | (false, true, false, true) => f2() - f3() + f4(),
                (true, true, false, true) | (false, true, true, false) => f3(),
                (true, true, false, false) | (false, true, true, true) => direct_band() + f4(),
                (true, false, true, true) | (false, false, false, false) => 0.0,
                (true, false, true, false) | (false, false, false, true) => {
                    direct_band() + f3() - f4()
                }
                (true, false, false, true) | (false, false, true, false) => f1() - f3(),
                (true, false, false, false) | (false, false, true, true) => f2() - f4(),
            }
        };
        crate::numerics::checked_with_scale(value, scaled_cash(amount, discount))
    }
}

pub(super) fn continuous_log_survival(
    log_barrier_over_spot: f64,
    forward: f64,
    carry: f64,
    sigma: f64,
    time: f64,
    asset: bool,
) -> Option<f64> {
    let root = time.sqrt();
    let width = sigma * root;
    let shift = if asset { 0.5 } else { -0.5 } * width;
    let inward = -log_barrier_over_spot.signum();
    let drift = inward * (standardize(carry * time, sigma, root) + shift);
    let upper = inward * (standardize(forward, sigma, root) + shift);
    let distance = log_barrier_over_spot.abs();
    let standardized = standardize(distance, sigma, root);
    (standardized.is_finite() && drift.is_finite()).then(|| {
        log_survival(
            standardized,
            distance.ln() - sigma.ln() - root.ln(),
            drift,
            upper,
        )
    })
}

pub(super) fn log_survival(distance: f64, log_distance: f64, drift: f64, upper: f64) -> f64 {
    let density = -0.5 * drift * drift - 0.5 * (2.0 * std::f64::consts::PI).ln();
    if distance * (1.0 + drift.max(0.0)) <= 1e-6 {
        // The reflected-density difference is proportional to sinh(distance * y).
        // Its linear term preserves the gap when the two CDF arguments round together.
        let first_moment = if drift < -10.0 {
            let inverse_square = (1.0 / drift) / drift;
            let mut term = 1.0;
            let mut sum = 1.0;
            for order in 1..=20 {
                term *= -f64::from(2 * order + 1) * inverse_square;
                sum += term;
            }
            density - 2.0 * (-drift).ln() + sum.ln()
        } else if drift < 0.0 {
            log_difference(density, (-drift).ln() + log_normal_cdf(drift))
        } else {
            (density.exp() + drift * log_normal_cdf(drift).exp()).ln()
        };
        return first_moment + std::f64::consts::LN_2 + log_distance
            - drift * distance
            - 0.5 * distance * distance;
    }
    let lower = drift - distance;
    if upper < -10.0 {
        // Both reflected tails have the same Gaussian exponent.
        return -0.5 * upper * upper
            + log_difference(log_normal_tail(upper, 0.0), log_normal_tail(lower, 0.0));
    }
    let reflected = if lower < -10.0 {
        log_normal_tail(lower, -0.5 * upper * upper)
    } else {
        -2.0 * (drift * distance) + log_normal_cdf(lower)
    };
    log_difference(log_normal_cdf(upper), reflected)
}

macro_rules! pricing_engine {
    ($contract:ty) => {
        impl PricingEngine<$contract> for AnalyticBinaryBarrierEngine {
            fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
                crate::engines::flat_rates(context).map(|_| ())
            }
            fn price(&self, option: &$contract, context: &PricingContext) -> Result<f64> {
                option.contract().price(context)
            }
        }
    };
}
pricing_engine!(BinaryBarrierOption);
pricing_engine!(TouchOption);
