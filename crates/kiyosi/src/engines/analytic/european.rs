use crate::numerics::{
    LOG_DENSITY, checked, log_difference, log_normal_cdf, standardize, weighted_cdf,
};

use crate::{
    Error, EuropeanOption, Greek, GreeksRequest, OptionType, PricingContext, PricingEngine,
    PricingResult, Result,
};

/// Prices European vanilla options analytically under the BSM model.
///
/// Supports deterministic rate curves; see the [crate example](crate).
#[derive(Clone, Copy, Debug, Default)]
pub struct AnalyticEuropeanEngine;

pub(crate) fn black_scholes_arguments(
    log_moneyness: f64,
    volatility: f64,
    root_time: f64,
) -> (f64, f64) {
    let standardized = standardize(log_moneyness, volatility, root_time);
    arguments(standardized, volatility * root_time)
}

fn arguments(standardized: f64, width: f64) -> (f64, f64) {
    (standardized + 0.5 * width, standardized - 0.5 * width)
}

impl PricingEngine for AnalyticEuropeanEngine {
    fn greek_method(
        &self,
        option: &crate::EuropeanOption,
        context: &PricingContext,
    ) -> Result<crate::GreekMethod> {
        <Self as PricingEngine<crate::EuropeanOption>>::validate_applicability(self, context)?;
        Ok(
            if crate::engines::deterministic::enabled(context)
                && context.valuation_time() != option.expiry_time()
            {
                crate::GreekMethod::Numerical
            } else {
                crate::GreekMethod::Native
            },
        )
    }

    /// Prices through inclusive expiry, including before the contract's effective time.
    ///
    /// See the [crate example](crate) for construction and pricing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for non-BSM models,
    /// [`Error::InvalidInput`] after expiry or outside required curve
    /// coverage, and [`Error::ComputationFailure`] for non-finite results.
    ///
    fn price(&self, option: &EuropeanOption, context: &PricingContext) -> Result<f64> {
        let model = context.natural_bsm_parameters()?;
        let time = context.valuation_time().years_until(option.expiry_time());
        let payoff = crate::engines::Payoff::vanilla(option.option_type(), option.strike(), false);
        if model.volatility() == 0.0 {
            return crate::engines::deterministic::vanilla(option, payoff, context);
        }
        if time == 0.0 {
            return Ok(payoff.value(context.spot_price()));
        }
        Ok(european_value(option, context, model.volatility(), time.sqrt())?.price)
    }

    /// Returns the price and selected analytic Greeks.
    ///
    /// Uses the request's shifts for deterministic pricing before expiry. See
    /// [`Self::price_with_greeks`] for estimation with default shifts.
    /// At expiry spot Greeks are exact payoff derivatives, independent of numerical bumps.
    /// Delta, gamma, speed, vanna and zomma are absent exactly at the strike;
    /// volatility and rate Greeks are zero, while time Greeks are absent.
    /// Before expiry, time derivatives hold curve nodes fixed and use right-hand
    /// rates at knots. Native derivatives require no numerical bumps.
    /// See the [crate example](crate).
    ///
    /// # Errors
    ///
    /// Propagates [`Self::price`] errors. Non-finite requested derivatives
    /// return [`Error::ComputationFailure`].
    fn price_with_greeks_with_settings(
        &self,
        option: &EuropeanOption,
        context: &PricingContext,
        request: GreeksRequest,
        settings: crate::NumericalShiftSettings,
    ) -> Result<PricingResult> {
        let model = context.natural_bsm_parameters()?;
        let valuation = context.valuation_time();
        let expiry = option.expiry_time();
        let time = valuation.years_until(expiry);
        if time > 0.0 && model.volatility() == 0.0 {
            return crate::numerical_greeks(self, option, context, request, settings);
        }
        settings.validate()?;
        if time == 0.0 {
            let payoff =
                crate::engines::Payoff::vanilla(option.option_type(), option.strike(), false);
            let result = PricingResult::new(payoff.value(context.spot_price()))?
                .with_request(request, GreeksRequest::all());
            return crate::risk::analytics::vanilla_expiry_greeks(
                option.option_type(),
                option.strike(),
                context,
                result,
            );
        }
        let spot = context.spot_price();
        let strike = option.strike();
        let sigma = model.volatility();
        let root = time.sqrt();
        let width = sigma * root;
        let LognormalValue {
            price,
            sign,
            risk_log,
            dividend_log,
            moneyness,
            d1,
            d2,
        } = european_value(option, context, sigma, root)?;
        let mut result = PricingResult::new(price)?.with_request(request, GreeksRequest::all());
        let want = |g| request.has(g);
        let probability = weighted_cdf(1.0, dividend_log, sign * d1);
        if want(Greek::Delta) {
            result.set(request, Greek::Delta, sign * probability)?;
        }
        if want(Greek::Rho) {
            let rate_time = model
                .risk_free_curve()
                .accrual_year_fraction(valuation, expiry);
            result.set(
                request,
                Greek::Rho,
                sign * rate_time * weighted_cdf(strike, risk_log, sign * d2),
            )?;
        }
        if want(Greek::DividendRho) {
            let dividend_time = model
                .dividend_curve()
                .accrual_year_fraction(valuation, expiry);
            result.set(
                request,
                Greek::DividendRho,
                -sign * dividend_time * spot * probability,
            )?;
        }
        if !Greek::ALL
            .into_iter()
            .any(|g| want(g) && result.get(g).is_none())
        {
            return Ok(result);
        }
        let rate = model.risk_free_curve().covered_forward_rate(valuation);
        let dividend = model.dividend_curve().covered_forward_rate(valuation);
        let density = (dividend_log - 0.5 * d1 * d1 + LOG_DENSITY).exp();
        let gamma = density / spot / width;
        let vega = spot * density * root;
        for greek in Greek::ALL {
            if !want(greek) {
                continue;
            }
            let value = match greek {
                Greek::Delta | Greek::Rho | Greek::DividendRho => continue,
                Greek::Gamma => gamma,
                Greek::Speed => -gamma * (1.0 + d1 / width) / spot,
                Greek::Theta => {
                    let drift = rate - dividend;
                    let carry = if drift.abs() <= 0.5 * rate.abs() {
                        // Use the option price when the two carry legs nearly cancel.
                        rate * price - sign * spot * probability * drift
                    } else {
                        let cash = rate * weighted_cdf(1.0, risk_log, sign * d2);
                        sign * (spot * probability * dividend - strike * cash)
                    };
                    carry - 0.5 * vega * sigma / time
                }
                Greek::Charm => {
                    let drift = (-0.5 / time).mul_add(moneyness, rate - dividend);
                    sign * probability * dividend - density * (drift / width + 0.25 * sigma / root)
                }
                Greek::Color => {
                    gamma
                        * (dividend
                            + d1 * (rate - dividend) / width
                            + (1.0 - d1 * d2) / (2.0 * time))
                }
                Greek::Vega => vega,
                Greek::Volga => vega * d1 * (d2 / sigma),
                Greek::Vanna => -density * (d2 / sigma),
                Greek::Zomma => gamma * (d1 * d2 - 1.0) / sigma,
            };
            result.set(request, greek, value)?;
        }
        Ok(result)
    }
}

struct LognormalValue {
    price: f64,
    sign: f64,
    risk_log: f64,
    dividend_log: f64,
    moneyness: f64,
    d1: f64,
    d2: f64,
}

fn european_value(
    option: &EuropeanOption,
    context: &PricingContext,
    sigma: f64,
    root: f64,
) -> Result<LognormalValue> {
    let expiry = option.expiry_time();
    crate::instruments::monitoring::validate_life(option, context)?;
    let (risk_log, dividend_log) = context.log_discounts(expiry)?;
    let sign = match option.option_type() {
        OptionType::Call => 1.0,
        OptionType::Put => -1.0,
    };
    lognormal_value(
        context.spot_price(),
        option.strike(),
        context.log_forward_moneyness(expiry, option.strike(), dividend_log - risk_log),
        (dividend_log, risk_log),
        sigma,
        root,
        sign,
    )
}

pub(crate) fn lognormal_price(
    spot: f64,
    strike: f64,
    moneyness: f64,
    discounts: (f64, f64),
    sigma: f64,
    root: f64,
    sign: f64,
) -> Result<f64> {
    Ok(lognormal_value(spot, strike, moneyness, discounts, sigma, root, sign)?.price)
}

fn lognormal_value(
    spot: f64,
    strike: f64,
    log_moneyness: f64,
    log_discounts: (f64, f64),
    volatility: f64,
    root_time: f64,
    sign: f64,
) -> Result<LognormalValue> {
    let (asset_log, risk_log) = log_discounts;
    let width = volatility * root_time;
    if !width.is_normal() {
        return Err(Error::ComputationFailure(
            "unstable volatility limit".into(),
        ));
    }
    let standardized = standardize(log_moneyness, volatility, root_time);
    let (d1, d2) = arguments(standardized, width);
    let value = if width < 1e-5 || standardized.abs() - 0.5 * width >= 10.0 {
        narrow_or_tail_price(
            spot.ln() + asset_log,
            strike.ln() + risk_log,
            log_moneyness,
            standardized,
            width,
            sign,
        )
    } else {
        let asset = weighted_cdf(spot, asset_log, sign * d1);
        let cash = weighted_cdf(strike, risk_log, sign * d2);
        sign * (asset - cash)
    };
    Ok(LognormalValue {
        price: checked(value)?,
        sign,
        risk_log,
        dividend_log: asset_log,
        moneyness: log_moneyness,
        d1,
        d2,
    })
}

// Conditional Asian payoffs use the same Black formula with discounted forward and strike.
pub(in crate::engines) fn narrow_or_tail_price(
    log_asset: f64,
    log_cash: f64,
    moneyness: f64,
    center: f64,
    width: f64,
    sign: f64,
) -> f64 {
    let distance = center.abs();
    let log_width = width.ln();
    let log_fraction = |gap: f64| (-gap).exp_m1().abs().ln();
    if distance < 10.0 {
        let squared = center * center;
        let time_value = log_width - 0.5 * squared
            + LOG_DENSITY
            + ((squared - 1.0) * width * width / 24.0).ln_1p();
        let intrinsic = log_fraction(moneyness) + log_normal_cdf(sign * (center - 0.5 * width));
        return if sign * center >= 0.0 {
            (log_asset + time_value).exp() + (log_asset + intrinsic).exp()
        } else {
            (log_asset + log_difference(time_value, intrinsic)).exp()
        };
    }
    // Put-call parity preserves intrinsic value when the two paying legs round alike.
    let intrinsic = if sign * center > 0.0 {
        let leg = if sign > 0.0 { log_asset } else { log_cash };
        (leg + log_fraction(sign * moneyness)).exp()
    } else {
        0.0
    };
    if distance.is_infinite() {
        return intrinsic;
    }
    // Subtract the Mills ratios before restoring the common weighted density.
    let (upper, lower) = arguments(distance, width);
    let density =
        (-0.5 * center).mul_add(center, log_asset) - 0.5 * moneyness - (0.125 * width) * width;
    intrinsic
        + (density + LOG_DENSITY + log_width - lower.ln() - upper.ln()
            + mills_difference_factor(lower, upper).ln())
        .exp()
}

fn mills_difference_factor(lower: f64, upper: f64) -> f64 {
    let ratio = lower / upper;
    let inverse_square = (1.0 / lower) / lower;
    let (mut term, mut weight, mut sum) = (1.0, 1.0, 1.0);
    for order in 1..=20 {
        term *= -f64::from(2 * order - 1) * inverse_square;
        // Factor (1/lower - 1/upper) out of each difference of inverse powers.
        weight = 1.0 + ratio + ratio * ratio * weight;
        sum += term * weight;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::black_scholes_arguments;

    #[test]
    fn arguments_preserve_near_strike_moneyness() {
        for (spot, strike, expected) in [
            (100.0, 50.0, std::f64::consts::LN_2),
            (1.0 + f64::EPSILON, 1.0, f64::EPSILON.ln_1p()),
        ] {
            let (d1, d2) =
                black_scholes_arguments(crate::numerics::log_ratio(spot, strike), 1.0, 1.0);
            assert!((d1 - (expected + 0.5)).abs() <= f64::EPSILON);
            assert!((d2 - (expected - 0.5)).abs() <= f64::EPSILON);
        }
    }
}
