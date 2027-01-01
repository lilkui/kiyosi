use super::{Error, Greek, GreeksRequest, OptionContract, PricingContext, Result};
use crate::{GreekMethod, LocalVolatilityParameters, ModelParameters, Timestamp};

pub(super) fn greek_method(
    option: &impl OptionContract,
    context: &PricingContext,
) -> Result<GreekMethod> {
    validate_model(context)?;
    let deterministic =
        crate::engines::deterministic::enabled_until(context, option.expiry_time())?;
    let method = match (local_model(context).is_some(), deterministic) {
        (true, true) => GreekMethod::NumericalWithSpotControl,
        (true, false) => GreekMethod::NativeWithSpotControl,
        (false, true) => GreekMethod::Numerical,
        (false, false) => GreekMethod::Mixed,
    };
    Ok(GreekMethod::for_valuation(option, context, method))
}

pub(super) fn validate_request(
    context: &PricingContext,
    request: GreeksRequest,
) -> Result<GreeksRequest> {
    validate_model(context)?;
    Ok(if local_model(context).is_some() {
        GreeksRequest::new(
            [Greek::Delta, Greek::Gamma]
                .into_iter()
                .filter(|&g| request.has(g)),
        )
    } else {
        request
    })
}

pub(super) fn validate_model(context: &PricingContext) -> Result<()> {
    if matches!(context.model_parameters(), ModelParameters::Heston(_)) {
        return Err(Error::UnsupportedOperation(
            "finite differences do not support Heston".into(),
        ));
    }
    Ok(())
}

pub(super) fn local_model(context: &PricingContext) -> Option<&LocalVolatilityParameters> {
    match context.model_parameters() {
        ModelParameters::LocalVolatility(m) => Some(m),
        ModelParameters::BlackScholesMerton(_) | ModelParameters::Heston(_) => None,
    }
}

pub(super) fn validate_coverage(context: &PricingContext, horizon: Timestamp) -> Result<()> {
    if let Some(model) = local_model(context) {
        let clock = model.variance_time_convention();
        let surface = model.surface();
        let times = surface.times();
        let surface_end = times[times.len() - 1];
        // The interpolator clamps to the last row, whose volatility is multiplied
        // by zero on uncovered closed dates. Carry and discounting still run.
        if surface_end < horizon && clock.variance_start(surface_end, horizon)? < horizon {
            surface.validate_time(horizon)?;
        }
    }
    Ok(())
}
