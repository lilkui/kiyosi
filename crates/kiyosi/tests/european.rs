use kiyosi::{
    AnalyticEuropeanEngine, BlackScholesMertonParameters, Date, Error, EuropeanOption,
    FiniteDifferenceVanillaEngine, Greek, GreeksRequest, OptionType, PricingContext, PricingEngine,
    RateTermStructure, Result, Timestamp,
};

#[test]
fn tiny_volatility_preserves_quoted_intrinsic_value() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    for (direction, factor) in [
        (OptionType::Call, 0.909_090_909_090_909_1),
        (OptionType::Put, 0.909_090_909_090_909_2),
    ] {
        let option = EuropeanOption::new(direction, 110.0, start, end)?;
        let curve = RateTermStructure::new(start, vec![end], vec![factor])?;
        let model = BlackScholesMertonParameters::new(curve, 0.0, 1e-22)?;
        let context = PricingContext::new(model, 100.0, start)?;
        let expected = 110.0_f64.mul_add(factor, -100.0).abs();
        assert!((AnalyticEuropeanEngine.price(&option, &context)? / expected - 1.0).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn european_call_and_put_match_independent_bsm_prices() {
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let parameters = BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap();
    let context = PricingContext::new(parameters, 100.0, start).unwrap();
    for (direction, expected) in [
        (OptionType::Call, 9.227_005_508_154_036),
        (OptionType::Put, 6.330_080_627_549_918),
    ] {
        let option = EuropeanOption::new(direction, 100.0, start, end).unwrap();
        let price = AnalyticEuropeanEngine.price(&option, &context).unwrap();
        assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
    }
}

#[test]
fn valuation_uses_microseconds_and_expiry_is_midnight() {
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let model = BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let at = Timestamp::new(start.date(), 12, 9, 10, 123_456).unwrap();
    assert_eq!(at.date(), start.date());
    assert_eq!(at.micros_since_midnight(), 43_750_123_456);
    let context = PricingContext::new(model.clone(), 110.0, at).unwrap();
    let earlier = PricingContext::new(model.clone(), 110.0, start).unwrap();
    assert!(
        AnalyticEuropeanEngine.price(&option, &context).unwrap()
            < AnalyticEuropeanEngine.price(&option, &earlier).unwrap()
    );
    let expired = PricingContext::new(model.clone(), 110.0, end).unwrap();
    assert_eq!(
        AnalyticEuropeanEngine.price(&option, &expired).unwrap(),
        10.0
    );
    let outside = PricingContext::new(
        model.clone(),
        110.0,
        Timestamp::new(end.date(), 0, 0, 0, 1).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        AnalyticEuropeanEngine.price(&option, &outside),
        Err(Error::InvalidInput(_))
    ));
    let same_day = EuropeanOption::new(OptionType::Put, 120.0, end, end).unwrap();
    assert_eq!(
        AnalyticEuropeanEngine.price(&same_day, &expired).unwrap(),
        10.0
    );
}

#[test]
fn invalid_domain_values_are_rejected_before_construction() {
    for date in [(2025, 2, 29), (2024, 13, 1), (-32768, 1, 1), (32768, 1, 1)] {
        assert!(matches!(
            Date::new(date.0, date.1, date.2).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for year in [-32767, -1, 0, 1600, 2500, 9999, 32767] {
        let day = Date::new(year, 1, 1).unwrap().start_of_day();
        assert_eq!(
            Timestamp::new(day.date(), 23, 59, 59, 999_999)
                .unwrap()
                .date(),
            day.date()
        );
    }
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            EuropeanOption::new(OptionType::Call, bad, start, end).unwrap_err(),
            Error::InvalidInput(_)
        ));
        if bad != 0.0 {
            assert!(matches!(
                BlackScholesMertonParameters::new(0.0, 0.0, bad),
                Err(Error::InvalidInput(_))
            ));
        }
        let model = BlackScholesMertonParameters::new(0.0, 0.0, 0.2).unwrap();
        assert!(matches!(
            PricingContext::new(model, bad, start).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            BlackScholesMertonParameters::new(bad, 0.0, 0.2).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            BlackScholesMertonParameters::new(0.0, bad, 0.2).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    assert!(BlackScholesMertonParameters::new(-0.05, -0.02, 0.2).is_ok());
    assert!(matches!(
        EuropeanOption::new(OptionType::Put, 100.0, end, start).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        Timestamp::new(start.date(), 24, 0, 0, 0).unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn analytic_prices_resolve_narrow_normal_tails() {
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    // Independent high-precision references for narrow tail prices.
    for (direction, spot, strike, sigma, expected, tolerance) in [
        (
            OptionType::Call,
            100.0,
            100.000_000_000_13,
            1e-13,
            4.645_908_059_169_899e-51,
            1e-10,
        ),
        (
            OptionType::Put,
            100.0,
            99.999_999_999_87,
            1e-13,
            4.645_908_058_131_258e-51,
            1e-10,
        ),
        (
            OptionType::Call,
            100.0,
            100.000_999_004_990_02,
            1e-6,
            8.276_374_696_508_508e-29,
            1e-10,
        ),
        (
            OptionType::Call,
            100.0,
            100.001_001_005_010_01,
            1e-6,
            6.749_830_430_787_083e-29,
            1e-10,
        ),
        (
            OptionType::Put,
            100.0,
            99.997_000_044_999_55,
            1e-6,
            1.631_932_256_107_043_4e-203,
            1e-10,
        ),
    ] {
        let model = BlackScholesMertonParameters::new(0.0, 0.0, sigma).unwrap();
        let context = PricingContext::new(model, spot, start).unwrap();
        let option = EuropeanOption::new(direction, strike, start, end).unwrap();
        let price = AnalyticEuropeanEngine.price(&option, &context).unwrap();
        assert!(
            (price / expected - 1.0).abs() < tolerance,
            "{price} != {expected}"
        );
    }
}

#[test]
fn unrepresentable_discounted_put_returns_a_computation_error() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let option = EuropeanOption::new(OptionType::Put, 100.0, start, start.add_days(365)?)?;
    let model = BlackScholesMertonParameters::new(-1000.0, 0.0, 0.3)?;
    let context = PricingContext::new(model, 100.0, start)?;
    assert!(matches!(
        AnalyticEuropeanEngine.price(&option, &context),
        Err(Error::ComputationFailure(_))
    ));
    Ok(())
}

#[test]
fn owned_values_allow_shared_and_distinct_instance_concurrent_pricing() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EuropeanOption>();
    assert_send_sync::<PricingContext>();
    assert_send_sync::<AnalyticEuropeanEngine>();
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let engine = AnalyticEuropeanEngine;
    std::thread::scope(|scope| {
        let shared = scope.spawn(|| engine.price(&option, &context).unwrap());
        let owned = context.clone();
        let owned_option = option.clone();
        let distinct =
            scope.spawn(move || AnalyticEuropeanEngine.price(&owned_option, &owned).unwrap());
        assert_eq!(shared.join().unwrap(), distinct.join().unwrap());
    });
    assert_eq!(context.spot_price(), 100.0);
}

#[test]
fn european_replacements_validate_and_preserve_originals() {
    use kiyosi::VanillaOptionChanges;
    let original = EuropeanOption::new(
        OptionType::Call,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
    .unwrap();
    let changed = original
        .replace(VanillaOptionChanges {
            option_type: Some(OptionType::Put),
            strike: Some(105.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(changed.option_type(), OptionType::Put);
    assert_eq!(changed.strike(), 105.0);
    assert_eq!(changed.expiry_time(), original.expiry_time());
    for strike in [0.0, f64::NAN] {
        assert!(matches!(
            original.replace(VanillaOptionChanges {
                strike: Some(strike),
                ..Default::default()
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    assert_eq!(original.strike(), 100.0);
    assert_eq!(original.option_type(), OptionType::Call);
}

#[test]
fn analytic_european_supports_nonflat_curve_knots_that_collapse_on_a_grid() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let knot = Date::new(2500, 1, 1)?.start_of_day();
    let end = knot.add_days(1)?;
    let curve = RateTermStructure::new(
        start,
        vec![knot, knot.add_micros(1)?, end],
        vec![1.0, 0.99, 1.0],
    )?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    for volatility in [0.0, 0.2] {
        let flat = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, volatility)?,
            110.0,
            start,
        )?;
        let curved = PricingContext::new(
            BlackScholesMertonParameters::new(curve.clone(), 0.0, volatility)?,
            110.0,
            start,
        )?;
        let expected = AnalyticEuropeanEngine.price(&option, &flat)?;
        assert!((AnalyticEuropeanEngine.price(&option, &curved)? - expected).abs() < 1e-12);
        if volatility > 0.0 {
            assert!(matches!(
                FiniteDifferenceVanillaEngine::default().price(&option, &curved),
                Err(Error::ComputationFailure(_))
            ));
        }
    }
    Ok(())
}

#[test]
fn numerical_time_greeks_ignore_redundant_flat_curve_nodes() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let valuation = start.add_days(1)?;
    let end = valuation.add_days(365)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let curve = RateTermStructure::new(start, vec![valuation.add_micros(1)?, end], vec![1.0, 1.0])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.05, 0.2)?,
        150.0,
        valuation,
    )?;
    let request = GreeksRequest::new([Greek::Theta, Greek::Charm, Greek::Color]);
    let expected = AnalyticEuropeanEngine.price_with_greeks(&option, &context, request)?;
    let actual = kiyosi::numerical_greeks(
        &AnalyticEuropeanEngine,
        &option,
        &context,
        request,
        Default::default(),
    )?;
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        let expected = expected.require(greek)?;
        let actual = actual.require(greek)?;
        assert!(
            (actual - expected).abs() < 2e-6,
            "{greek:?}: {actual} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn european_theta_preserves_nearly_equal_rate_carry() -> Result<()> {
    use kiyosi::{Greek, GreeksRequest};

    let start = Date::new(2025, 1, 1)?.start_of_day();
    let option = EuropeanOption::new(OptionType::Call, 1e12, start, start.add_days(365)?)?;
    let model = BlackScholesMertonParameters::new(0.050_000_000_000_001_39, 0.05, 1e-15)?;
    let context = PricingContext::new(model, 1e12, start)?;
    let theta = AnalyticEuropeanEngine
        .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Theta]))?
        .require(Greek::Theta)?;
    // Black–Scholes theta evaluated with 60 decimal digits and exact binary64 inputs.
    assert!(
        (theta - (-0.001_215_692_982_993_235_6)).abs() < 1e-15,
        "{theta}"
    );
    Ok(())
}
