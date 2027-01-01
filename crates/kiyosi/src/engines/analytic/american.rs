use std::f64::consts::{PI, SQRT_2};
use std::sync::LazyLock;

use crate::numerics::log_normal_cdf;
use crate::{
    AmericanOption, AnalyticEuropeanEngine, Error, OptionType, PricingContext, PricingEngine,
    Result,
};

fn exponential_cdf(weight: f64, argument: f64) -> f64 {
    (weight + log_normal_cdf(argument)).exp()
}

#[expect(
    clippy::too_many_arguments,
    reason = "matches the Bjerksund-Stensland 2002 formula parameters"
)]
fn phi(
    spot: f64,
    time: f64,
    gamma: f64,
    boundary: f64,
    strike_boundary: f64,
    rate: f64,
    dividend: f64,
    volatility: f64,
    power_boundary: f64,
) -> f64 {
    let variance = volatility * volatility;
    let root = volatility * time.sqrt();
    let lambda = -rate + gamma * (rate - dividend) + 0.5 * gamma * (gamma - 1.0) * variance;
    let kappa = 2.0 * (rate - dividend) / variance + 2.0 * gamma - 1.0;
    let log_spot = spot.ln();
    let log_boundary = boundary.ln();
    let log_strike_boundary = strike_boundary.ln();
    let first =
        -(log_spot - log_boundary + (rate - dividend + (gamma - 0.5) * variance) * time) / root;
    let second = -(2.0 * log_strike_boundary - log_spot - log_boundary
        + (rate - dividend + (gamma - 0.5) * variance) * time)
        / root;
    let log_weight = lambda * time + gamma * (log_spot - power_boundary.ln());
    exponential_cdf(log_weight, first)
        - exponential_cdf(
            log_weight + kappa * (log_strike_boundary - log_spot),
            second,
        )
}

struct BivariateQuadrature {
    angle: f64,
    points: [(f64, f64); 20],
}

fn bivariate_quadrature(correlation: f64) -> BivariateQuadrature {
    let abscissas = [
        0.076_526_521_133_497_33,
        0.227_785_851_141_645_08,
        0.373_706_088_715_419_56,
        0.510_867_001_950_827_1,
        0.636_053_680_726_515,
        0.746_331_906_460_150_8,
        0.839_116_971_822_218_8,
        0.912_234_428_251_326,
        0.963_971_927_277_913_8,
        0.993_128_599_185_094_9,
    ];
    let angle = correlation.asin();
    let points = std::array::from_fn(|index| {
        let sign = if index % 2 == 0 { -1.0 } else { 1.0 };
        let sine = (angle * 0.5 * (1.0 + sign * abscissas[index / 2])).sin();
        (sine, 1.0 - sine * sine)
    });
    BivariateQuadrature { angle, points }
}

fn exponential_bivariate_cdf(
    log_weight: f64,
    first: f64,
    second: f64,
    quadrature: &BivariateQuadrature,
    sign: f64,
) -> f64 {
    let weights = [
        0.152_753_387_130_725_85,
        0.149_172_986_472_603_75,
        0.142_096_109_318_382_05,
        0.131_688_638_449_176_63,
        0.118_194_531_961_518_42,
        0.101_930_119_817_240_44,
        0.083_276_741_576_704_75,
        0.062_672_048_334_109_06,
        0.040_601_429_800_386_94,
        0.017_614_007_139_152_12,
    ];
    let product = first * second;
    let half_sum = f64::midpoint(first * first, second * second);
    let mut integral = 0.0;
    for (index, &(sine, denominator)) in quadrature.points.iter().enumerate() {
        integral += weights[index / 2]
            * (log_weight + (sign * sine * product - half_sum) / denominator).exp();
    }
    (log_weight + log_normal_cdf(first) + log_normal_cdf(second)).exp()
        + (sign * quadrature.angle) * integral / (4.0 * PI)
}

#[expect(
    clippy::too_many_arguments,
    reason = "matches the Bjerksund-Stensland 2002 formula parameters"
)]
fn ksi(
    spot: f64,
    time: f64,
    gamma: f64,
    boundary: f64,
    outer_boundary: f64,
    inner_boundary: f64,
    split_time: f64,
    rate: f64,
    carry: f64,
    volatility: f64,
    power_boundary: f64,
    quadrature: &BivariateQuadrature,
) -> f64 {
    let variance = volatility * volatility;
    let split_root = volatility * split_time.sqrt();
    let root = volatility * time.sqrt();
    let drift = carry + (gamma - 0.5) * variance;
    let log_spot = spot.ln();
    let log_boundary = boundary.ln();
    let log_outer = outer_boundary.ln();
    let log_inner = inner_boundary.ln();
    let e1 = (log_spot - log_inner + drift * split_time) / split_root;
    let e2 = (2.0 * log_outer - log_spot - log_inner + drift * split_time) / split_root;
    let e3 = (log_spot - log_inner - drift * split_time) / split_root;
    let e4 = (2.0 * log_outer - log_spot - log_inner - drift * split_time) / split_root;
    let f1 = (log_spot - log_boundary + drift * time) / root;
    let f2 = (2.0 * log_outer - log_spot - log_boundary + drift * time) / root;
    let f3 = (2.0 * log_inner - log_spot - log_boundary + drift * time) / root;
    let f4 = (log_spot - log_boundary + 2.0 * (log_inner - log_outer) + drift * time) / root;
    let lambda = -rate + gamma * carry + 0.5 * gamma * (gamma - 1.0) * variance;
    let kappa = 2.0 * carry / variance + 2.0 * gamma - 1.0;
    let log_weight = lambda * time + gamma * (log_spot - power_boundary.ln());
    exponential_bivariate_cdf(log_weight, -e1, -f1, quadrature, 1.0)
        - exponential_bivariate_cdf(
            log_weight + kappa * (log_outer - log_spot),
            -e2,
            -f2,
            quadrature,
            1.0,
        )
        - exponential_bivariate_cdf(
            log_weight + kappa * (log_inner - log_spot),
            -e3,
            -f3,
            quadrature,
            -1.0,
        )
        + exponential_bivariate_cdf(
            log_weight + kappa * (log_inner - log_outer),
            -e4,
            -f4,
            quadrature,
            -1.0,
        )
}

fn unsupported_boundary() -> Error {
    Error::UnsupportedOperation(
        "Bjerksund-Stensland exercise boundaries must exceed the strike".into(),
    )
}

fn bjerksund_call(
    spot: f64,
    strike: f64,
    time: f64,
    rate: f64,
    dividend: f64,
    volatility: f64,
    european_value: f64,
) -> Result<f64> {
    static QUADRATURE: LazyLock<BivariateQuadrature> =
        LazyLock::new(|| bivariate_quadrature((0.5 * (5.0_f64.sqrt() - 1.0)).sqrt()));

    if time == 0.0 {
        return Ok((spot - strike).max(0.0));
    }
    if dividend <= 0.0 {
        return Ok(european_value);
    }
    let carry = rate - dividend;
    let boundary_driver = |duration: f64| carry * duration + 2.0 * volatility * duration.sqrt();
    let outer_driver = boundary_driver(time);
    if outer_driver <= 0.0 {
        return Err(unsupported_boundary());
    }
    let variance = volatility * volatility;
    let offset = carry + 0.5 * variance;
    let root = offset.hypot(SQRT_2 * dividend.sqrt() * volatility);
    // Solve for beta - 1 directly so small dividend yields retain a finite boundary.
    let excess = if offset > 0.0 {
        dividend / (0.5 * root + 0.5 * offset)
    } else {
        (root - offset) / variance
    };
    if variance == 0.0 || !variance.is_finite() || !excess.is_finite() || excess <= 0.0 {
        return Err(Error::ComputationFailure(
            "Bjerksund-Stensland exercise exponent is numerically unstable".into(),
        ));
    }
    let beta = 1.0 + excess;
    let b_zero = strike.max(rate / dividend * strike);
    // dividend / excess = carry + variance * beta / 2. Avoid subtracting
    // nearly equal exercise boundaries when volatility approaches zero.
    let gap = if carry > 0.0 {
        strike * (0.5 * variance * beta / dividend)
    } else {
        strike / excess
    };
    if !(b_zero + gap).is_finite() {
        // The no-dividend European call bounds the American value from above.
        // Its premium over the dividend-paying European call is at most S*q*T.
        let log_premium_bound = spot.ln() + dividend.ln() + time.ln();
        if log_premium_bound <= european_value.ln() + (0.25 * f64::EPSILON).ln() {
            return Ok(european_value);
        }
    }
    let split_ratio = 0.5 * (5.0_f64.sqrt() - 1.0);
    let split_time = split_ratio * time;
    let inner_driver = boundary_driver(time - split_time);
    let scale = (strike / gap) * (strike / b_zero);
    let h1 = -inner_driver * scale;
    let h2 = -outer_driver * scale;
    let inner = b_zero - gap * h1.exp_m1();
    let outer = b_zero - gap * h2.exp_m1();
    if inner <= strike || outer <= strike {
        return Err(unsupported_boundary());
    }
    // Compare the drivers before rounding or saturation can make the boundaries coincide.
    if outer_driver <= inner_driver {
        return Err(Error::UnsupportedOperation(
            "Bjerksund-Stensland exercise boundaries must decrease over time".into(),
        ));
    }
    if spot >= outer {
        return Ok(spot - strike);
    }

    let quadrature = &QUADRATURE;
    // Normalize powers so alpha and spot^beta never overflow separately.
    Ok((outer - strike) * (beta * (spot.ln() - outer.ln())).exp()
        - (outer - strike)
            * phi(
                spot, split_time, beta, outer, outer, rate, dividend, volatility, outer,
            )
        + phi(
            spot, split_time, 1.0, outer, outer, rate, dividend, volatility, 1.0,
        )
        - phi(
            spot, split_time, 1.0, inner, outer, rate, dividend, volatility, 1.0,
        )
        - strike
            * phi(
                spot, split_time, 0.0, outer, outer, rate, dividend, volatility, 1.0,
            )
        + strike
            * phi(
                spot, split_time, 0.0, inner, outer, rate, dividend, volatility, 1.0,
            )
        + (inner - strike)
            * phi(
                spot, split_time, beta, inner, outer, rate, dividend, volatility, inner,
            )
        - (inner - strike)
            * ksi(
                spot, time, beta, inner, outer, inner, split_time, rate, carry, volatility, inner,
                quadrature,
            )
        + ksi(
            spot, time, 1.0, inner, outer, inner, split_time, rate, carry, volatility, 1.0,
            quadrature,
        )
        - ksi(
            spot, time, 1.0, strike, outer, inner, split_time, rate, carry, volatility, 1.0,
            quadrature,
        )
        - strike
            * ksi(
                spot, time, 0.0, inner, outer, inner, split_time, rate, carry, volatility, 1.0,
                quadrature,
            )
        + strike
            * ksi(
                spot, time, 0.0, strike, outer, inner, split_time, rate, carry, volatility, 1.0,
                quadrature,
            ))
}

/// Prices American vanilla options using the Bjerksund-Stensland 2002 approximation.
///
/// This synchronous, stateless engine supports shared concurrent use. It accepts
/// scalar or constant rates only; it never substitutes another American algorithm.
/// See [`Self::price`] for an example and applicability limits.
#[derive(Clone, Copy, Debug, Default)]
pub struct BjerksundStenslandVanillaEngine;

impl PricingEngine<AmericanOption> for BjerksundStenslandVanillaEngine {
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        crate::engines::flat_rates(context).map(|_| ())
    }

    /// Returns the approximation, bounded below by intrinsic and European values.
    ///
    /// At expiry returns intrinsic value, including under negative rates.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves (before life
    /// validation), or, at positive volatility before expiry, negative transformed
    /// interest rates (call: rate; put: dividend), exercise boundaries at or below
    /// the strike, or boundaries out of decreasing order. Returns
    /// [`Error::InvalidInput`] outside the inclusive exercise window and
    /// [`Error::ComputationFailure`] for unstable exponents or non-finite results.
    /// European continuation pricing errors propagate.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{PricingEngine, AmericanOption, BjerksundStenslandVanillaEngine,
    ///     BlackScholesMertonParameters, Date, OptionType, PricingContext};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = AmericanOption::new(OptionType::Put, 100.0, start, Date::new(2026, 1, 1)?.start_of_day())?;
    /// let context = PricingContext::new(
    ///     BlackScholesMertonParameters::new(0.05, 0.03, 0.2)?, 100.0, start.into())?;
    /// let price = BjerksundStenslandVanillaEngine.price(&option, &context)?;
    /// assert!((price - 6.95040044663925).abs() < 1e-11);
    /// # Ok(()) }
    /// ```
    ///
    /// # Greeks
    ///
    /// Returns the price and requested finite-difference Greeks with core bump defaults.
    ///
    /// Expiry Greeks follow terminal payoffs; time Greeks are absent. Rate bumps
    /// outside the approximation's domain leave the affected Greek unavailable.
    ///
    /// ## Errors
    ///
    /// Checks flat-rate applicability before shift validation, then reuses
    /// [`Self::price`] and [`crate::numerical_greeks`] errors.
    ///
    /// ## Examples
    ///
    /// ```rust
    /// use kiyosi::PricingEngine;
    /// use kiyosi::{AmericanOption, BjerksundStenslandVanillaEngine,
    ///     BlackScholesMertonParameters, Date, OptionType, PricingContext, Greek, GreeksRequest};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = AmericanOption::new(OptionType::Put, 100.0, start, Date::new(2026, 1, 1)?.start_of_day())?;
    /// let context = PricingContext::new(
    ///     BlackScholesMertonParameters::new(0.05, 0.03, 0.2)?, 100.0, start.into())?;
    /// let result = BjerksundStenslandVanillaEngine.price_with_greeks(&option, &context,
    ///     GreeksRequest::new([Greek::Delta]))?;
    /// assert!(result.require(Greek::Delta)? < 0.0);
    /// # Ok(()) }
    /// ```
    fn price(&self, option: &AmericanOption, context: &PricingContext) -> Result<f64> {
        let (rate, dividend) = crate::engines::flat_rates(context)?;
        if crate::engines::deterministic::enabled(context) {
            return crate::engines::deterministic::vanilla(
                option,
                crate::engines::Payoff::vanilla(option.option_type(), option.strike(), true),
                context,
            );
        }
        crate::instruments::monitoring::validate_life(option, context)?;
        let valuation = context.valuation_time();
        let expiry = option.expiry_time();
        let time = valuation.years_until(expiry);
        context.validate_curve_coverage(option.expiry_time())?;
        let volatility = context.bsm_parameters()?.volatility();
        let call = option.option_type() == OptionType::Call;
        if time > 0.0 && (if call { rate } else { dividend }) < 0.0 {
            return Err(Error::UnsupportedOperation(
                "Bjerksund-Stensland requires a non-negative transformed interest rate".into(),
            ));
        }

        let continuation = AnalyticEuropeanEngine.price(option.vanilla(), context)?;
        let (spot, strike) = (context.spot_price(), option.strike());
        let value = if call {
            bjerksund_call(spot, strike, time, rate, dividend, volatility, continuation)?
        } else {
            bjerksund_call(strike, spot, time, dividend, rate, volatility, continuation)?
        };
        if !value.is_finite() {
            return Err(Error::ComputationFailure(
                "Bjerksund-Stensland pricing produced a non-finite result".into(),
            ));
        }
        let intrinsic = (if call { spot - strike } else { strike - spot }).max(0.0);
        Ok(value.max(intrinsic).max(continuation))
    }
}
