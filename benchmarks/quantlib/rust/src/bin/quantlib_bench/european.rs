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
    let spot = request.number("spot")?;
    let strike = request.number("strike")?;
    let rate: f64 = request.number("rate")?;
    let dividend: f64 = request.number("dividend")?;
    let volatility = request.number("volatility")?;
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
