use kiyosi::{AnalyticDigitalEngine, BlackScholesMertonParameters, DigitalOption, PricingContext};

use super::common::{Failure, Price, Request, prepare_price};

pub fn prepare(request: &mut Request) -> Result<Price, Failure> {
    let option_type = request.option()?;
    let valuation = request.date("valuation")?;
    let expiry = request.date("expiry")?;
    if expiry <= valuation {
        return Err("benchmark expiry must follow valuation".into());
    }
    let [spot, strike, rate, dividend, volatility] = request.bsm_inputs()?;
    let option = match request.take("payout")?.as_str() {
        "cash" => DigitalOption::cash_or_nothing(
            option_type,
            strike,
            request.number("cash")?,
            valuation,
            expiry,
        )?,
        "asset" => DigitalOption::asset_or_nothing(option_type, strike, valuation, expiry)?,
        value => return Err(format!("invalid payout: {value}").into()),
    };
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, volatility)?,
        spot,
        valuation,
    )?;
    Ok(prepare_price(AnalyticDigitalEngine, option, context))
}
