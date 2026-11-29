macro_rules! analytic_engine {
    ($(#[$doc:meta])* $engine:ident, $instrument:ty, $with:path) => {
        analytic_engine!($(#[$doc])* $engine, $instrument, $with, |_option, _context| false);
    };
    ($(#[$doc:meta])* $engine:ident, $instrument:ty, $with:path,
     |$contract:ident, $market:ident| $short:expr) => {
        analytic_engine!(
            $(#[$doc])* $engine, $instrument, $with, |$contract, $market| $short,
            [
                ///
                /// Notes
                /// -----
                /// Before expiry, requested Greeks use scalar numerical differences with
                /// the request's shift controls. Omitted controls use engine defaults.
                ///
            ]
        );
    };
    ($(#[$doc:meta])* $engine:ident, $instrument:ty, $with:path,
     |$contract:ident, $market:ident| $short:expr,
     [$(#[$greeks_doc:meta])*]) => {
        $(#[$doc])*
        #[pyclass(frozen, eq, module = "kiyosi._native")]
        #[derive(PartialEq)]
        pub(crate) struct $engine;
        engine_methods!(@price $engine, $instrument,
            [
                $(#[$greeks_doc])*
            ],
            [],
            {
                #[classattr]
                const _STATE_FIELDS: &'static [&'static str] = &[];

                #[new]
                fn new() -> Self {
                    Self
                }
            }
        );
        impl $engine {
            pub(crate) fn evaluate<R: Send>(
                &self,
                py: Python<'_>,
                instrument: $instrument,
                context: &PricingContext,
                request: impl crate::engines::PricingRequest<R>,
            ) -> PyResult<R> {
                let $market = &context.0;
                let short = {
                    let $contract = &instrument;
                    $short
                };
                $with!(&instrument, $contract, crate::engines::evaluate(
                    py, &kiyosi::$engine, $contract, context, request, short.into(),
                ))
            }
        }
    };
}

pub(crate) mod american;
pub(crate) mod asian;
pub(crate) mod barrier;
pub(crate) mod binary_barrier;
pub(crate) mod digital;
pub(crate) mod double_barrier;
pub(crate) mod double_touch;
pub(crate) mod european;
pub(crate) mod heston;
pub(crate) mod range_accrual;

use super::ShortPricing;

fn short_barrier(
    observations: Option<&[kiyosi::Timestamp]>,
    closed_form: bool,
    context: &kiyosi::PricingContext,
) -> ShortPricing {
    // Bound time-stencil scans; integration and deterministic paths need cancellation.
    if closed_form
        && observations.is_none_or(|times| times.len() <= 1024)
        && matches!(context.model_parameters(), kiyosi::ModelParameters::BlackScholesMerton(model)
            if model.volatility() > 0.0)
    {
        ShortPricing::Scalar
    } else {
        ShortPricing::Never
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{NativeGreeksRequest, ScalarRequest};

    #[test]
    fn short_barrier_calls_bound_schedules_and_exclude_long_pricing_paths() -> kiyosi::Result<()> {
        let start = kiyosi::Date::new(2025, 1, 1)?.start_of_day();
        let context = kiyosi::PricingContext::new(
            kiyosi::BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
            100.0,
            start,
        )?;
        let times = (1..=1025)
            .map(|offset| start.add_micros(offset))
            .collect::<kiyosi::Result<Vec<_>>>()?;
        let inline = |times, closed_form, context| {
            short_barrier(times, closed_form, context).allows_inline(ScalarRequest::Price, context)
        };
        assert!(inline(None, true, &context));
        assert!(inline(Some(&times[..1]), true, &context));
        assert!(inline(Some(&times[..1024]), true, &context));
        assert!(!inline(Some(&times), true, &context));
        assert!(!inline(None, false, &context));
        assert!(!inline(Some(&times[..1]), false, &context));
        let deterministic = context.replace(kiyosi::PricingContextChanges {
            model_parameters: Some(
                kiyosi::BlackScholesMertonParameters::new(0.05, 0.02, 0.0)?.into(),
            ),
            ..Default::default()
        })?;
        assert!(!inline(None, true, &deterministic));
        assert!(!inline(Some(&times[..1]), true, &deterministic));
        let factors = vec![1.0; times.len()];
        let curve = kiyosi::RateTermStructure::new(start, times.clone(), factors)?;
        let tabulated = context.replace(kiyosi::PricingContextChanges {
            model_parameters: Some(
                kiyosi::BlackScholesMertonParameters::new(curve, 0.0, 0.2)?.into(),
            ),
            ..Default::default()
        })?;
        assert!(inline(None, true, &tabulated));
        assert!(!short_barrier(None, true, &tabulated).allows_inline(
            NativeGreeksRequest {
                request: kiyosi::GreeksRequest::all(),
                settings: Default::default(),
            },
            &tabulated,
        ));
        Ok(())
    }
}
