use crate::engines::ShortPricing;
use crate::instruments::asian::{ArithmeticAveragePriceOption, GeometricAveragePriceOption};
use crate::market::PricingContext;
use pyo3::prelude::*;

analytic_engine!(
    /// Prices continuously monitored geometric average-price Asian options.
    ///
    /// Supports deterministic risk-free-rate and dividend-yield curves.
    ///
    /// See Also
    /// --------
    /// GeometricAveragePriceOption : Supported contract.
    ///
    AnalyticGeometricAveragePriceEngine,
    PyRef<'_, GeometricAveragePriceOption>,
    with_contract,
    |_option, context| asian_short_pricing(context)
);
analytic_engine!(
    /// Continuous arithmetic average-price Asian approximation.
    ///
    /// Requires flat rates before expiry. Uses the Turnbull-Wakeman
    /// (Levy-compatible) lognormal moment-matching approximation.
    ///
    /// See Also
    /// --------
    /// ArithmeticAveragePriceOption : Supported contract.
    ///
    TurnbullWakemanArithmeticAveragePriceEngine,
    PyRef<'_, ArithmeticAveragePriceOption>,
    with_contract,
    |_option, context| asian_short_pricing(context)
);

fn asian_short_pricing(context: &kiyosi::PricingContext) -> ShortPricing {
    let model = context.model_parameters();
    if model.risk_free_curve().exact_flat_rate().is_some()
        && model.dividend_curve().exact_flat_rate().is_some()
    {
        ShortPricing::Scalar
    } else {
        ShortPricing::WholeCurves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{NativeGreeksRequest, ScalarRequest};

    #[test]
    fn asian_scalar_dispatch_skips_dense_flat_curve_work() -> kiyosi::Result<()> {
        let start = kiyosi::Date::new(2025, 1, 1)?.start_of_day();
        let times = (1..=1025)
            .map(|day| start.add_days(day))
            .collect::<kiyosi::Result<Vec<_>>>()?;
        let greeks = NativeGreeksRequest {
            request: kiyosi::GreeksRequest::all(),
            settings: Default::default(),
        };
        for (last_factor, inline) in [(1.0, true), (0.95, false)] {
            let mut factors = vec![1.0; times.len()];
            factors[times.len() - 1] = last_factor;
            let curve = kiyosi::RateTermStructure::new(start, times.clone(), factors)?;
            for volatility in [0.0, 0.2] {
                let model =
                    kiyosi::BlackScholesMertonParameters::new(curve.clone(), 0.0, volatility)?;
                let context = kiyosi::PricingContext::new(model, 100.0, start)?;
                let policy = asian_short_pricing(&context);
                assert_eq!(policy.allows_inline(ScalarRequest::Price, &context), inline);
                assert!(!policy.allows_inline(greeks, &context));
            }
        }
        Ok(())
    }
}
