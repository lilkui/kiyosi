use kiyosi::{
    AnalyticEuropeanEngine, BlackScholesMertonParameters, EuropeanOption, Greek, PricingContext,
    PricingEngine,
};

use super::common::{Failure, Quote, Request, prepare_vanilla};

pub fn prepare(request: &mut Request, greeks: Option<&'static [Greek]>) -> Result<Quote, Failure> {
    let option_type = request.option()?;
    let valuation = request.date("valuation")?;
    let expiry = request.date("expiry")?;
    if expiry <= valuation {
        return Err("benchmark expiry must follow valuation".into());
    }
    let [spot, strike, rate, dividend, volatility] = request.bsm_inputs()?;
    let option = EuropeanOption::new(option_type, strike, valuation, expiry)?;
    let model = BlackScholesMertonParameters::new(rate, dividend, volatility)?;
    let context = PricingContext::new(model, spot, valuation)?;
    Ok(prepare_vanilla(
        AnalyticEuropeanEngine,
        option,
        context,
        greeks,
        PricingEngine::price_with_greeks,
    ))
}
