use kiyosi::engines::{FiniteDifferenceScheme, FiniteDifferenceSettings};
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
    for greek in [Greek::Delta, Greek::Gamma, Greek::Speed] {
        assert_eq!(
            collapsed.status(greek),
            GreekStatus::StencilUnavailable,
            "{greek:?}"
        );
        assert_eq!(collapsed.get(greek), None);
    }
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

pub fn market(spot: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        spot,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

#[track_caller]
pub fn assert_history_before_grid<I: OptionContract>(
    engine: &impl PricingEngine<I>,
    option: &I,
    upper: f64,
    paid: &I,
    untouched: &I,
) -> Result<()> {
    assert_eq!(engine.price(option, &market(upper))?, 3.0);
    let later = market(100.0).replace(PricingContextChanges {
        valuation_time: Some(option.effective_time().add_days(1)?),
        ..Default::default()
    })?;
    assert!(matches!(
        engine.price(option, &later),
        Err(Error::MissingHistory(_))
    ));
    assert_eq!(engine.price(paid, &later)?, 0.0);
    assert!(matches!(
        engine.price(paid, &market(100.0)),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        implied_volatility(
            engine,
            paid,
            &later,
            0.0,
            ImpliedVolatilitySettings::new(0.0, 4.0)
        ),
        Err(Error::UnsupportedOperation(_))
    ));

    let at_expiry = later.replace(PricingContextChanges {
        valuation_time: Some(option.expiry_time()),
        ..Default::default()
    })?;
    let result = engine.price_with_greeks(untouched, &at_expiry, GreeksRequest::all())?;
    assert_eq!(result.price(), 0.0);
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        assert_eq!(result.status(greek), GreekStatus::Undefined, "{greek:?}");
        assert_eq!(result.get(greek), None);
    }
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        assert_eq!(result.require(greek)?, 0.0, "{greek:?} at expiry");
    }
    Ok(())
}

#[track_caller]
pub fn assert_rebate_discounts<I: OptionContract>(
    engine: &impl PricingEngine<I>,
    first: Timestamp,
    at_hit: &I,
    at_expiry: &I,
) -> Result<()> {
    let start = at_hit.effective_time();
    let discounts = [(-0.08_f64 * 91.0 / 365.0).exp(), (-0.01_f64).exp()];
    let curve =
        RateTermStructure::new(start, vec![first, at_hit.expiry_time()], discounts.to_vec())?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(curve.clone(), curve, 1e-12)?,
        150.0,
        start,
    )?;
    for (option, discount) in [at_hit, at_expiry].into_iter().zip(discounts) {
        let price = engine.price(option, &context)?;
        let expected = 7.0 * discount;
        assert!((price - expected).abs() < 1e-5, "{price} != {expected}");
    }
    let short = RateTermStructure::new(start, vec![first], vec![0.99])?;
    let uncovered = PricingContext::new(
        BlackScholesMertonParameters::new(short, 0.0, 0.2)?,
        150.0,
        start,
    )?;
    assert!(matches!(
        engine.price(at_expiry, &uncovered),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[track_caller]
pub fn assert_explicit_stability<I: OptionContract, E: PricingEngine<I>>(
    build: fn(FiniteDifferenceSettings) -> Result<E>,
    option: &I,
) -> Result<()> {
    let settings = FiniteDifferenceSettings {
        asset_step_count: 200,
        time_step_count: 100,
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        asset_upper_boundary: Some(400.0),
    };
    let context = market(100.0);
    assert!(matches!(
        build(settings)?.price(option, &context),
        Err(Error::InvalidInput(_))
    ));
    let stable = build(FiniteDifferenceSettings {
        time_step_count: 800,
        ..settings
    })?;
    // Discounted lognormal integral of (S - 100) over 100 < S < 120.13 at the sole fixing.
    let expected = 2.872_824_483_384_122;
    let price = stable.price(option, &context)?;
    assert!((price - expected).abs() < 0.002, "{price} != {expected}");
    Ok(())
}
