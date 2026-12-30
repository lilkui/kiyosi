use crate::instruments::double_barrier::DoubleBarrierOption;
use crate::market::PricingContext;
use pyo3::prelude::*;

use super::ShortPricing;

fn short(option: &kiyosi::DoubleBarrierOption, context: &kiyosi::PricingContext) -> ShortPricing {
    if super::short_barrier(None, true, context) != ShortPricing::Scalar {
        return ShortPricing::Never;
    }
    if option.touch_state() == Some(kiyosi::BarrierTouchState::Touched) {
        ShortPricing::WholeCurves
    } else if option.observation_schedule().is_none() && option.rebate() == 0.0 {
        ShortPricing::ScalarOnly
    } else {
        ShortPricing::Never
    }
}

analytic_engine!(
    /// Flat-rate continuous double-barrier analytics.
    ///
    /// Zero-volatility BSM paths are evaluated exactly, including scheduled
    /// monitoring.
    ///
    /// See Also
    /// --------
    /// DoubleBarrierOption : Supported contract.
    ///
    AnalyticDoubleBarrierEngine,
    PyRef<'_, DoubleBarrierOption>,
    with_contract,
    |option, context| short(&option.0, context)
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{NativeGreeksRequest, ScalarRequest};
    use kiyosi::{
        BlackScholesMertonParameters, Date, DoubleBarrierOptionTerms, DoubleBarrierType, Greek,
        GreeksRequest, OptionType,
    };

    #[test]
    fn continuous_zero_rebate_double_barrier_prices_dispatch_inline() -> kiyosi::Result<()> {
        let start = Date::new(2025, 1, 1)?.start_of_day();
        let end = start.add_days(365)?;
        let terms = DoubleBarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            80.0,
            120.0,
            DoubleBarrierType::KnockIn,
        );
        let option = kiyosi::DoubleBarrierOption::new(terms.clone())?;
        let market = |sigma| {
            kiyosi::PricingContext::new(
                BlackScholesMertonParameters::new(0.05, 0.02, sigma)?,
                100.0,
                start,
            )
        };
        let context = market(0.2)?;
        let policy = short(&option, &context);
        assert!(policy.allows_inline(ScalarRequest::Price, &context));
        assert!(!policy.allows_inline(
            NativeGreeksRequest {
                request: GreeksRequest::new([Greek::Delta]),
                settings: Default::default(),
            },
            &context,
        ));
        let deterministic = market(0.0)?;
        assert!(
            !short(&option, &deterministic).allows_inline(ScalarRequest::Price, &deterministic)
        );
        for (rebate, inline) in [(0.0, true), (1.0, false)] {
            let knock_out = kiyosi::DoubleBarrierOption::new(DoubleBarrierOptionTerms {
                barrier_type: DoubleBarrierType::KnockOut,
                rebate,
                ..terms.clone()
            })?;
            assert_eq!(
                short(&knock_out, &context).allows_inline(ScalarRequest::Price, &context),
                inline
            );
        }
        Ok(())
    }
}
