use kiyosi::{
    AnalyticGeometricAveragePriceEngine, ArithmeticAveragePriceOption,
    BlackScholesMertonParameters, GeometricAveragePriceOption, PricingContext,
    TurnbullWakemanArithmeticAveragePriceEngine,
};

use super::common::{Failure, Price, Request, prepare_price};

pub fn prepare(request: &mut Request, arithmetic: bool) -> Result<Price, Failure> {
    let option_type = request.option()?;
    let valuation = request.date("valuation")?;
    let expiry = request.date("expiry")?;
    let averaging_start = request.date("averaging_start")?;
    if expiry <= valuation || averaging_start != valuation {
        return Err(
            "Asian benchmark requires future expiry and averaging_start equal to valuation".into(),
        );
    }
    let [spot, strike, rate, dividend, volatility] = request.bsm_inputs()?;
    let carry = rate - dividend;
    if arithmetic
        && (carry.abs() < 1e-6
            || (carry + volatility * volatility).abs() < 1e-6
            || (2.0 * carry + volatility * volatility).abs() < 1e-6)
    {
        return Err(
            "arithmetic Asian benchmark requires ordinary carry and nonsingular Levy denominators"
                .into(),
        );
    }
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, volatility)?,
        spot,
        valuation,
    )?;
    if arithmetic {
        let option = ArithmeticAveragePriceOption::new(
            option_type,
            strike,
            valuation,
            averaging_start,
            expiry,
            None,
        )?;
        Ok(prepare_price(
            TurnbullWakemanArithmeticAveragePriceEngine,
            option,
            context,
        ))
    } else {
        let option = GeometricAveragePriceOption::new(
            option_type,
            strike,
            valuation,
            averaging_start,
            expiry,
            None,
        )?;
        Ok(prepare_price(
            AnalyticGeometricAveragePriceEngine,
            option,
            context,
        ))
    }
}
