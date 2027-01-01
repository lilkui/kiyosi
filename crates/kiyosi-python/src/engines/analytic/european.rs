use crate::engines::ShortPricing;
use crate::instruments::vanilla::EuropeanOption;
use crate::market::PricingContext;
use pyo3::prelude::*;

fn short(context: &kiyosi::PricingContext) -> ShortPricing {
    // Native Greeks use point lookups. Zero-volatility stencils can inspect curve knots.
    if matches!(context.model_parameters(), kiyosi::ModelParameters::BlackScholesMerton(model)
        if model.volatility() > 0.0
            || (model.risk_free_curve().nodes().is_empty()
                && model.dividend_curve().nodes().is_empty()))
    {
        ShortPricing::AnalyticEuropean
    } else {
        ShortPricing::Scalar
    }
}

analytic_engine!(
    /// Analytic European vanilla pricing with deterministic rate curves.
    ///
    /// See Also
    /// --------
    /// EuropeanOption : Supported contract.
    ///
    AnalyticEuropeanEngine,
    PyRef<'_, EuropeanOption>,
    with_contract,
    |_option, context| short(context),
    [
        ///
        /// Notes
        /// -----
        /// Uses analytic Greeks at positive volatility before expiry and scalar
        /// differences at zero volatility. At expiry, supported Greeks use exact
        /// payoff derivatives; spot derivatives are undefined at the strike and
        /// time Greeks are absent. Use numerical_greeks for scalar differences.
        ///
    ]
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{NativeGreeksRequest, NumericalGreeksRequest, ScalarRequest};
    use kiyosi::{BlackScholesMertonParameters, Date, RateTermStructure};

    #[test]
    fn flat_european_numerical_greeks_and_bounded_solves_dispatch_inline() -> kiyosi::Result<()> {
        let solver = |settings| ScalarRequest::ImpliedVolatility {
            observed_price: 10.0,
            settings,
        };
        for volatility in [0.0, 0.2] {
            let context = kiyosi::PricingContext::new(
                BlackScholesMertonParameters::new(0.05, 0.02, volatility)?,
                100.0,
                Date::new(2025, 1, 1)?.start_of_day(),
            )?;
            let numerical = NumericalGreeksRequest(NativeGreeksRequest {
                request: kiyosi::GreeksRequest::all(),
                settings: Default::default(),
            });
            assert!(short(&context).allows_inline(numerical, &context));
            assert!(!ShortPricing::Scalar.allows_inline(numerical, &context));
            let mut settings = kiyosi::ImpliedVolatilitySettings::new(0.1, 0.4);
            assert!(short(&context).allows_inline(solver(settings), &context));
            assert!(!ShortPricing::Scalar.allows_inline(solver(settings), &context));
            settings.max_iterations += 1;
            assert!(!short(&context).allows_inline(solver(settings), &context));
        }
        Ok(())
    }

    #[test]
    fn native_european_greeks_dispatch_inline_with_dense_curves() -> kiyosi::Result<()> {
        let start = Date::new(2025, 1, 1)?.start_of_day();
        let times = (1..=1025)
            .map(|day| start.add_days(day))
            .collect::<kiyosi::Result<Vec<_>>>()?;
        let factors = vec![1.0; times.len()];
        let curve = RateTermStructure::new(start, times, factors)?;
        let context = |volatility| {
            kiyosi::PricingContext::new(
                BlackScholesMertonParameters::new(curve.clone(), 0.0, volatility)?,
                100.0,
                start,
            )
        };
        let market = context(0.2)?;
        let greeks = NativeGreeksRequest {
            request: kiyosi::GreeksRequest::all(),
            settings: Default::default(),
        };
        let solver = ScalarRequest::ImpliedVolatility {
            observed_price: 10.0,
            settings: kiyosi::ImpliedVolatilitySettings::new(0.1, 0.3),
        };
        let policy = short(&market);
        assert!(policy.allows_inline(ScalarRequest::Price, &market));
        assert!(policy.allows_inline(greeks, &market));
        assert!(!policy.allows_inline(NumericalGreeksRequest(greeks), &market));
        assert!(!policy.allows_inline(solver, &market));
        let deterministic = context(0.0)?;
        assert!(!short(&deterministic).allows_inline(greeks, &deterministic));
        Ok(())
    }
}
