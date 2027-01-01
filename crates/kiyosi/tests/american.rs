use kiyosi::engines::{BinomialVanillaSettings, MonteCarloSettings};
use kiyosi::*;

fn day(year: i32, month: u32, day: u32) -> Timestamp {
    Date::new(year, month, day).unwrap().start_of_day()
}

fn market(spot: f64, rate: f64, dividend: f64, volatility: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, volatility).unwrap(),
        spot,
        day(2025, 1, 1),
    )
    .unwrap()
}

#[test]
fn puts_without_early_exercise_use_terminal_pricing() -> Result<()> {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let european = EuropeanOption::new(OptionType::Put, 100.0, start, end)?;
    let tree = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 16_001, // Above the full rollback limit.
        ..Default::default()
    })?;
    let sampling = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1024,
            seed: Some(42),
            ..Default::default()
        }
        .into(),
    )?;
    let quadrature = QuadratureVanillaEngine::default();
    for (rate, dividend) in [(0.0, 0.05), (-0.05, 0.0), (0.0, 0.0)] {
        let context = market(100.0, rate, dividend, 0.2);
        assert_eq!(
            tree.price(&put, &context)?,
            tree.price(&european, &context)?
        );
        assert_eq!(
            sampling.price(&put, &context)?,
            sampling.price(&european, &context)?
        );
        assert_eq!(
            quadrature.price(&put, &context)?,
            AnalyticEuropeanEngine.price(&european, &context)?
        );
    }
    Ok(())
}

#[test]
fn implied_volatility_rejects_matching_exercise_endpoints() -> Result<()> {
    let option = AmericanOption::new(OptionType::Put, 100.0, day(2025, 1, 1), day(2026, 1, 1))?;
    for lower in [0.0, 0.1] {
        assert!(matches!(
            implied_volatility(
                &CoxRossRubinsteinVanillaEngine::default(),
                &option,
                &market(20.0, 0.05, 0.0, 0.2),
                80.0,
                ImpliedVolatilitySettings::new(lower, 0.3),
            ),
            Err(Error::UnsupportedOperation(message)) if message.contains("immediate exercise")
        ));
    }
    Ok(())
}

#[test]
fn matching_immediate_exercise_rejects_a_non_finite_upper_price() -> Result<()> {
    struct NonFiniteUpper;
    impl PricingEngine<AmericanOption> for NonFiniteUpper {
        fn price(&self, _: &AmericanOption, context: &PricingContext) -> Result<f64> {
            let volatility = context.model_parameters().as_bsm()?.volatility();
            Ok(if volatility == 0.0 { 20.0 } else { f64::NAN })
        }
    }
    let option = AmericanOption::new(OptionType::Put, 100.0, day(2025, 1, 1), day(2026, 1, 1))?;
    let result = implied_volatility(
        &NonFiniteUpper,
        &option,
        &market(80.0, 0.05, 0.0, 0.2),
        20.0,
        ImpliedVolatilitySettings::new(0.0, 0.3),
    );
    assert!(matches!(result, Err(Error::ComputationFailure(_))));
    Ok(())
}

#[test]
fn american_construction_and_replacement_validate_without_mutating() {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap();
    for strike in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        assert!(matches!(
            AmericanOption::new(OptionType::Call, strike, end, start).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            option
                .replace(VanillaOptionChanges {
                    strike: Some(strike),
                    ..Default::default()
                })
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    assert!(matches!(
        AmericanOption::new(OptionType::Call, 100.0, end, start).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        option
            .replace(VanillaOptionChanges {
                expiry_time: Some(start),
                effective_time: Some(end),
                ..Default::default()
            })
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(option.replace(Default::default()).unwrap(), option);
    let replaced = option
        .replace(VanillaOptionChanges {
            option_type: Some(OptionType::Call),
            strike: Some(105.0),
            effective_time: Some(end),
            expiry_time: Some(end),
        })
        .unwrap();
    assert_eq!(replaced.option_type(), OptionType::Call);
    assert_eq!(replaced.strike(), 105.0);
    assert_eq!(replaced.effective_time(), end);
    assert_eq!(replaced.expiry_time(), end);
    assert_eq!(
        option,
        AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap()
    );
}

#[test]
fn american_approximation_stays_continuous_at_zero_volatility() -> Result<()> {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let call = AmericanOption::new(OptionType::Call, 100.0, start, end)?;
    // The deterministic discounted payoff increases up to expiry.
    let expected = 100.0 * ((-0.001_f64).exp() - (-0.02_f64).exp());
    for volatility in [0.0, 1e-10, 1e-9, 1e-8] {
        let context = market(100.0, 0.02, 0.001, volatility);
        let price = BjerksundStenslandVanillaEngine.price(&call, &context)?;
        assert!((price - expected).abs() < 1e-12, "{volatility}: {price}");
    }
    Ok(())
}

#[test]
fn american_approximation_preserves_the_near_zero_exercise_premium_limit() -> Result<()> {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    for tiny_rate in [1e-17, 1e-20, 1e-308] {
        for (direction, rate, dividend) in [
            (OptionType::Call, 0.05, tiny_rate),
            (OptionType::Put, tiny_rate, 0.05),
        ] {
            let context = market(100.0, rate, dividend, 0.2);
            let american = AmericanOption::new(direction, 100.0, start, end)?;
            let european = EuropeanOption::new(direction, 100.0, start, end)?;
            let expected = AnalyticEuropeanEngine.price(&european, &context)?;
            let actual = BjerksundStenslandVanillaEngine.price(&american, &context)?;
            assert!(
                (actual - expected).abs() < 1e-12,
                "{direction:?}: {actual} != {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn american_early_exercise_and_european_limits() {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let engine = BjerksundStenslandVanillaEngine;
    for (direction, spot, rate, dividend, expected) in [
        (OptionType::Call, 200.0, 0.03, 0.1, 100.0),
        (OptionType::Put, 50.0, 0.1, 0.03, 50.0),
    ] {
        let option = AmericanOption::new(direction, 100.0, start, end).unwrap();
        let context = market(spot, rate, dividend, 0.2);
        assert_eq!(engine.price(&option, &context).unwrap(), expected);
    }
    for (direction, rate, dividend) in [
        (OptionType::Call, 0.05, 0.0),
        (OptionType::Call, 0.05, -0.01),
        (OptionType::Put, 0.0, 0.05),
    ] {
        let american = AmericanOption::new(direction, 100.0, start, end).unwrap();
        let european = EuropeanOption::new(direction, 100.0, start, end).unwrap();
        let context = market(100.0, rate, dividend, 0.2);
        assert_eq!(
            engine.price(&american, &context).unwrap(),
            AnalyticEuropeanEngine.price(&european, &context).unwrap()
        );
    }
}

#[test]
fn american_expiry_and_exercise_window_are_inclusive() {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let engine = BjerksundStenslandVanillaEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        let option = AmericanOption::new(direction, 100.0, start, end).unwrap();
        for spot in [90.0, 100.0, 110.0] {
            let context = market(spot, -0.05, -0.03, 0.2)
                .replace(PricingContextChanges {
                    valuation_time: Some(end),
                    ..Default::default()
                })
                .unwrap();
            let expected = (if direction == OptionType::Call {
                spot - 100.0
            } else {
                100.0 - spot
            })
            .max(0.0);
            let result = engine
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap();
            assert_eq!(result.price(), expected);
            assert_eq!(result.get(Greek::Theta), None);
            assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
            if (spot - 100.0).abs() <= 0.01 {
                assert_eq!(result.get(Greek::Delta), None);
            } else {
                let delta = if expected == 0.0 {
                    0.0
                } else if direction == OptionType::Call {
                    1.0
                } else {
                    -1.0
                };
                assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-10);
            }
            assert!(matches!(
                implied_volatility(
                    &engine,
                    &option,
                    &context,
                    expected,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                )
                .unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
        }
        for time in [
            Timestamp::new(day(2024, 12, 31).date(), 23, 59, 59, 999_999).unwrap(),
            Timestamp::new(end.date(), 0, 0, 0, 1).unwrap(),
        ] {
            let context = market(100.0, 0.05, 0.03, 0.2)
                .replace(PricingContextChanges {
                    valuation_time: Some(time),
                    ..Default::default()
                })
                .unwrap();
            assert!(matches!(
                engine.price(&option, &context).unwrap_err(),
                Error::InvalidInput(_)
            ));
        }
        let context = market(100.0, 0.05, 0.03, 0.2)
            .replace(PricingContextChanges {
                valuation_time: Some(
                    Timestamp::new(day(2025, 12, 31).date(), 23, 59, 59, 999_999).unwrap(),
                ),
                ..Default::default()
            })
            .unwrap();
        assert!(engine.price(&option, &context).unwrap() >= 0.0);
    }
}

#[test]
fn bjerksund_stensland_preserves_other_greeks_at_rate_boundaries() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let engine = BjerksundStenslandVanillaEngine;
    for (kind, rate, dividend, unavailable, available) in [
        (OptionType::Call, 0.0, 0.02, Greek::Rho, Greek::DividendRho),
        (OptionType::Put, 0.05, 0.0, Greek::DividendRho, Greek::Rho),
    ] {
        let option = AmericanOption::new(kind, 100.0, start, end)?;
        let context = market(100.0, rate, dividend, 0.2);
        let expected = engine.price_with_greeks(
            &option,
            &context,
            GreeksRequest::new([Greek::Delta, available]),
        )?;
        let result = engine.price_with_greeks(
            &option,
            &context,
            GreeksRequest::new([Greek::Delta, available, unavailable]),
        )?;
        assert_eq!(result.price().to_bits(), expected.price().to_bits());
        assert_eq!(
            result.get(Greek::Delta),
            Some(expected.require(Greek::Delta)?)
        );
        assert_eq!(result.get(available), Some(expected.require(available)?));
        assert_eq!(result.get(unavailable), None);
        assert_eq!(result.status(unavailable), GreekStatus::StencilUnavailable);
    }
    Ok(())
}

#[test]
fn american_analysis_defaults_selection_solving_and_failure_state() {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let option = AmericanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let engine = BjerksundStenslandVanillaEngine;
    let context = market(100.0, 0.05, 0.03, 0.2);
    let original = context.clone();
    let all = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let scalar = numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::all(),
        Default::default(),
    )
    .unwrap();
    assert_eq!(all, scalar);
    for greek in Greek::ALL {
        let result = engine
            .price_with_greeks(&option, &context, GreeksRequest::new([greek]))
            .unwrap();
        assert_eq!(result.require(greek).unwrap(), all.require(greek).unwrap());
        assert_eq!(result.values().iter().flatten().count(), 1);
    }
    // Independent integration of the Bjerksund–Stensland 2002 exercise policy and its bumps.
    assert!((all.price() - 8.652_723_435_750_14).abs() < 1e-10);
    assert!((all.require(Greek::Delta).unwrap() - 0.562_176_338_141_64).abs() < 1e-7);
    assert!((all.require(Greek::Gamma).unwrap() - 0.018_980_284_508_53).abs() < 1e-7);
    assert!((all.require(Greek::Vega).unwrap() - 37.958_269_346_169_97).abs() < 1e-7);
    assert!(
        (implied_volatility(
            &engine,
            &option,
            &context,
            all.price(),
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap()
            - 0.2)
            .abs()
            < 1e-6
    );
    for (settings, quote, expected) in [
        (
            ImpliedVolatilitySettings::new(0.0, 4.0),
            -1.0,
            (|error| matches!(error, Error::RootNotBracketed(_))) as fn(Error) -> bool,
        ),
        (
            ImpliedVolatilitySettings {
                max_iterations: 0,
                ..ImpliedVolatilitySettings::new(0.0, 4.0)
            },
            all.price(),
            (|error| matches!(error, Error::InvalidInput(_))) as fn(Error) -> bool,
        ),
        (
            ImpliedVolatilitySettings {
                max_iterations: 1,
                price_tolerance: 1e-16,
                parameter_tolerance: 1e-16,
                ..ImpliedVolatilitySettings::new(0.0, 4.0)
            },
            all.price(),
            (|error| matches!(error, Error::NonConvergence(_))) as fn(Error) -> bool,
        ),
    ] {
        assert!(expected(
            implied_volatility(&engine, &option, &context, quote, settings).unwrap_err()
        ));
    }

    assert!(matches!(
        kiyosi::numerical_greeks(
            &engine,
            &option,
            &context,
            GreeksRequest::all(),
            NumericalShiftSettings {
                spot_shift: Some(0.0),
                ..Default::default()
            }
        )
        .unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(context, original);
    assert_eq!(engine.price(&option, &context).unwrap(), all.price());
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap();
    let quote = engine.price(&put, &context).unwrap();
    assert!(
        (implied_volatility(
            &engine,
            &put,
            &context,
            quote,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap()
            - 0.2)
            .abs()
            < 1e-8
    );
    assert!(
        (implied_volatility(
            &engine,
            &put,
            &context,
            quote,
            ImpliedVolatilitySettings::new(0.1, 0.4)
        )
        .unwrap()
            - 0.2)
            .abs()
            < 1e-6
    );
    assert_eq!(context, original);
}

#[test]
fn american_approximation_rejects_reversed_exercise_boundaries() -> Result<()> {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    for (direction, rate, dividend) in [
        (OptionType::Call, 0.0001, 0.1),
        (OptionType::Put, 0.1, 0.0001),
    ] {
        let option = AmericanOption::new(direction, 100.0, start, end)?;
        let context = market(100.0, rate, dividend, 0.05);
        assert!(matches!(
            BjerksundStenslandVanillaEngine.price(&option, &context),
            Err(Error::UnsupportedOperation(message)) if message.contains("decrease")
        ));
    }
    Ok(())
}

#[test]
fn american_applicability_and_error_order_are_preserved() {
    let (start, end) = (day(2025, 1, 1), day(2026, 1, 1));
    let engine = BjerksundStenslandVanillaEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        let option = AmericanOption::new(direction, 100.0, start, end).unwrap();
        for (r, q, vol, category) in [
            (
                -0.01,
                0.02,
                0.2,
                (|error| matches!(error, Error::UnsupportedOperation(_))) as fn(Error) -> bool,
            ),
            (
                0.05,
                0.1,
                0.02,
                (|error| matches!(error, Error::UnsupportedOperation(_))) as fn(Error) -> bool,
            ),
            (
                0.0,
                0.02,
                0.01,
                (|error| matches!(error, Error::UnsupportedOperation(_))) as fn(Error) -> bool,
            ),
            (
                0.05,
                0.03,
                1e200,
                (|error| matches!(error, Error::ComputationFailure(_))) as fn(Error) -> bool,
            ),
            (
                0.1,
                0.05,
                1e-200,
                (|error| matches!(error, Error::ComputationFailure(_))) as fn(Error) -> bool,
            ),
        ] {
            let (r, q) = if direction == OptionType::Call {
                (r, q)
            } else {
                (q, r)
            };
            let context = market(100.0, r, q, vol);
            assert!(category(engine.price(&option, &context).unwrap_err()));
            assert!(category(
                engine
                    .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Delta]))
                    .unwrap_err()
            ));
        }
        let curve = RateTermStructure::new(
            start,
            vec![end, (end).add_days(1).unwrap()],
            vec![(-0.05_f64).exp(), ((-0.05_f64).exp()) * 0.99],
        )
        .unwrap();
        for model in [
            BlackScholesMertonParameters::new(curve.clone(), 0.03, 0.2).unwrap(),
            BlackScholesMertonParameters::new(0.05, curve, 0.2).unwrap(),
        ] {
            let context = PricingContext::new(model, 100.0, end).unwrap();
            assert!(matches!(
                engine.price(&option, &context).unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
            assert!(matches!(
                engine
                    .price_with_greeks(&option, &context, GreeksRequest::new([]))
                    .unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
        }
    }
}

#[test]
fn american_numerical_stability_regressions() {
    let start = day(2025, 1, 1);
    let engine = BjerksundStenslandVanillaEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        let call = direction == OptionType::Call;
        let option = AmericanOption::new(
            direction,
            if call { 100.0 } else { 150.0 },
            start,
            day(2035, 1, 1),
        )
        .unwrap();
        for sigma in [1e-6, 1e-10, 1e-20, 1e-100, 1e-150] {
            let context = market(
                if call { 150.0 } else { 100.0 },
                if call { 0.1 } else { 0.05 },
                if call { 0.05 } else { 0.1 },
                sigma,
            );
            assert!((engine.price(&option, &context).unwrap() - 56.25).abs() < 1e-8);
        }
        for spot in [80.0, 100.0, 120.0] {
            let price = |scale| {
                let option =
                    AmericanOption::new(direction, 100.0 * scale, start, day(2026, 1, 1)).unwrap();
                engine
                    .price(&option, &market(spot * scale, 0.05, 0.03, 0.2))
                    .unwrap()
                    / scale
            };
            let base = price(1.0);
            for scale in [1e155, 1e-170, 1e-200] {
                assert!((price(scale) - base).abs() < 1e-9);
            }
        }
        let option = AmericanOption::new(
            direction,
            if call { 1e304 } else { 1e300 },
            start,
            day(2026, 1, 1),
        )
        .unwrap();
        let value = engine
            .price(
                &option,
                &market(if call { 1e300 } else { 1e304 }, 0.0, 0.0, 0.2),
            )
            .unwrap();
        assert!((value / 1.136_703_836_423_251_5e-163 - 1.0).abs() < 1e-8);
    }
}
