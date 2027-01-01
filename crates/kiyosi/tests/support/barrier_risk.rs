use kiyosi::instruments::OptionContract;
use kiyosi::*;

#[track_caller]
pub fn assert_greeks_and_solver<I: OptionContract>(
    engine: &impl PricingEngine<I>,
    option: &I,
    context: &PricingContext,
) -> Result<()> {
    let result = engine.price_with_greeks(option, context, GreeksRequest::all())?;
    let scalar = numerical_greeks(
        engine,
        option,
        context,
        GreeksRequest::all(),
        NumericalShiftSettings {
            spot_shift: Some(0.1),
            ..Default::default()
        },
    )?;
    for greek in Greek::ALL {
        let actual = result.require(greek)?;
        let expected = scalar.require(greek)?;
        assert!(
            (actual - expected).abs() < 0.002 * expected.abs() + 1e-6,
            "{greek:?}: {actual} != {expected}"
        );
    }
    let collapsed = numerical_greeks(
        engine,
        option,
        context,
        GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Speed]),
        NumericalShiftSettings {
            spot_shift: Some(1e-300),
            ..Default::default()
        },
    )?;
    assert!(collapsed.get(Greek::Delta).is_none() && collapsed.get(Greek::Gamma).is_none());
    assert!(collapsed.get(Greek::Speed).is_none());
    let sigma = implied_volatility(
        engine,
        option,
        context,
        result.price(),
        ImpliedVolatilitySettings::new(0.15, 0.25),
    )?;
    assert!((sigma - 0.2).abs() < 1e-7);
    assert_eq!(engine.price(option, context)?, result.price());
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
    Ok(())
}
