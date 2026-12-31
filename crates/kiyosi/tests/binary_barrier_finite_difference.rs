#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::engines::{FiniteDifferenceEngine, FiniteDifferenceScheme, FiniteDifferenceSettings};
use kiyosi::*;

fn start() -> Timestamp {
    Date::new(2025, 1, 1).unwrap().start_of_day()
}
fn end() -> Timestamp {
    Date::new(2026, 1, 1).unwrap().start_of_day()
}
fn market() -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        100.0,
        start(),
    )
    .unwrap()
}

#[test]
fn long_dated_down_and_out_binary_put_uses_a_diffusion_aware_upper_edge() -> Result<()> {
    let start = start();
    let option = BinaryBarrierOption::cash(
        BinaryBarrierTerms::new(
            OptionType::Put,
            135.0,
            start,
            start.add_days(1825)?,
            105.0,
            BarrierType::DownAndOut,
        ),
        100.0,
    )?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.02, 0.01, 0.47)?,
        140.0,
        start,
    )?;
    let expected = AnalyticBinaryBarrierEngine.price(&option, &context)?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let actual = engine.price(&option, &context)?;
    assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    Ok(())
}

#[test]
fn scheduled_touch_rejects_a_grid_that_adds_excess_variance() -> Result<()> {
    let mut terms = TouchOptionTerms::new(start(), end(), 105.5, BarrierType::UpAndIn);
    terms.observation_schedule = Some(fixture_schedule(vec![start().add_days(180)?, end()], None));
    let option = TouchOption::cash(terms, 1.0)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, 0.001)?,
        100.0,
        start(),
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    assert!(matches!(
        engine.price(&option, &context),
        Err(Error::ComputationFailure(_))
    ));
    assert!(matches!(
        engine.solve(&option, &context, 95.0..=105.0),
        Err(Error::ComputationFailure(_))
    ));
    Ok(())
}

#[test]
fn daily_binary_knock_in_respects_the_continuous_price_bound() -> Result<()> {
    let start = start();
    let calendar = TradingCalendar::all_days();
    let mut terms = BinaryBarrierTerms::new(
        OptionType::Call,
        105.0,
        start,
        start.add_days(30)?,
        90.0,
        BarrierType::DownAndIn,
    );
    terms.calendar = Some(calendar.clone());
    terms.observation_schedule = Some(fixture_schedule(
        (1..=30)
            .map(|day| start.add_days(day))
            .collect::<Result<_>>()?,
        Some(&calendar),
    ));
    let option = BinaryBarrierOption::cash(terms, 100.0)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.03, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let saved = engine.solve(&option, &context, 99.0..=101.0)?;
    // Brownian reflection gives this upper bound for continuous monitoring.
    let upper = 0.000_304_387_464_646_8;
    for price in [engine.price(&option, &context)?, saved.price(100.0)?] {
        assert!(price > 0.0 && price < upper, "{price} outside (0, {upper})");
    }
    Ok(())
}

#[test]
fn continuous_one_touch_resolves_low_volatility_near_the_edge() -> Result<()> {
    let start = start();
    let mut terms = TouchOptionTerms::new(start, start.add_days(7)?, 100.1, BarrierType::UpAndIn);
    terms.settlement_timing = SettlementTiming::AtHit;
    let option = TouchOption::cash(terms, 1.0)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.2, 0.01)?,
        100.0,
        start,
    )?;
    let expected = AnalyticBinaryBarrierEngine.price(&option, &context)?;
    let actual = FiniteDifferenceBinaryBarrierEngine::default().price(&option, &context)?;
    assert!(
        (actual - expected).abs() < 0.02 * expected,
        "{actual} != {expected}"
    );
    Ok(())
}

#[test]
fn continuous_cash_binary_converges_to_analytic_price() {
    let option = BinaryBarrierOption::cash(
        BinaryBarrierTerms::new(
            OptionType::Call,
            100.0,
            start(),
            end(),
            120.13,
            BarrierType::UpAndOut,
        ),
        10.0,
    )
    .unwrap();
    let expected = AnalyticBinaryBarrierEngine
        .price(&option, &market())
        .unwrap();
    let price = FiniteDifferenceBinaryBarrierEngine::default()
        .price(&option, &market())
        .unwrap();
    assert!((price - expected).abs() < 0.003, "{price} != {expected}");
}

fn engine(steps: i32) -> FiniteDifferenceBinaryBarrierEngine {
    FiniteDifferenceBinaryBarrierEngine::new(FiniteDifferenceSettings {
        asset_step_count: steps,
        time_step_count: steps,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn continuous_binary_matrix_matches_analytics_and_touch_settlements_converge() {
    for (inside, outside, level) in [
        (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.13),
        (BarrierType::DownAndIn, BarrierType::DownAndOut, 79.87),
    ] {
        for kind in [inside, outside] {
            for asset in [false, true] {
                for direction in [OptionType::Call, OptionType::Put] {
                    for strike in [70.0, 100.0, 130.0] {
                        let terms =
                            BinaryBarrierTerms::new(direction, strike, start(), end(), level, kind);
                        let option = if asset {
                            BinaryBarrierOption::asset(terms)
                        } else {
                            BinaryBarrierOption::cash(terms, 10.0)
                        }
                        .unwrap();
                        let expected = AnalyticBinaryBarrierEngine
                            .price(&option, &market())
                            .unwrap();
                        let fine = engine(1600).price(&option, &market()).unwrap();
                        let tolerance = if asset { 0.008 } else { 0.0008 };
                        assert!(
                            (fine - expected).abs() < tolerance,
                            "{kind:?} {direction:?} {asset} {strike}: {fine} != {expected}"
                        );
                    }
                }
                for timing in [SettlementTiming::AtExpiry, SettlementTiming::AtHit] {
                    if kind == outside && timing == SettlementTiming::AtHit {
                        continue;
                    }
                    let mut terms = TouchOptionTerms::new(start(), end(), level, kind);
                    terms.settlement_timing = timing;
                    let option = if asset {
                        TouchOption::asset(terms)
                    } else {
                        TouchOption::cash(terms, 10.0)
                    }
                    .unwrap();
                    let expected = AnalyticBinaryBarrierEngine
                        .price(&option, &market())
                        .unwrap();
                    let coarse = engine(80).price(&option, &market()).unwrap();
                    let fine = engine(1600).price(&option, &market()).unwrap();
                    assert!(
                        (fine - expected).abs() < if asset { 0.004 } else { 0.0004 },
                        "{kind:?} {asset} {timing:?}: {fine} != {expected}"
                    );
                    assert!((fine - expected).abs() <= (coarse - expected).abs());
                }
            }
        }
    }
}

#[test]
fn short_scheduled_binary_knock_out_matches_the_plain_digital() -> Result<()> {
    let start = start();
    let expiry = start.add_days(1)?;
    let mut terms = BinaryBarrierTerms::new(
        OptionType::Call,
        100.0,
        start,
        expiry,
        99.99,
        BarrierType::DownAndOut,
    );
    terms.observation_schedule = Some(fixture_schedule(vec![expiry], terms.calendar.as_ref()));
    let option = BinaryBarrierOption::cash(terms, 10.0)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.005)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    assert_eq!(
        engine.greek_method(&option, &context)?,
        GreekMethod::Numerical
    );
    let saved = engine.solve(&option, &context, 99.9..=100.1)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, expiry)?;
    let expected = AnalyticDigitalEngine.price(&digital, &context)?;
    for actual in [engine.price(&option, &context)?, saved.price(100.0)?] {
        assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
    }
    Ok(())
}

#[test]
fn redundant_current_knock_in_preserves_business_time_digital_gamma() -> Result<()> {
    let start = start();
    let expiry = start.add_days(1)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let request = GreeksRequest::new([Greek::Gamma]);
    let shifts = NumericalShiftSettings {
        spot_shift: Some(0.001),
        ..Default::default()
    };
    for (direction, kind, strike) in [
        (OptionType::Call, BarrierType::UpAndIn, 101.2_f64),
        (OptionType::Put, BarrierType::DownAndIn, 98.8),
    ] {
        let mut terms = BinaryBarrierTerms::new(direction, strike, start, expiry, 100.0, kind);
        terms.observation_schedule = Some(fixture_schedule(vec![start, expiry], None));
        let option = BinaryBarrierOption::cash(terms, 1.0)?;
        // Every paying expiry spot activates the digital. Differentiate its normal CDF.
        let width = 0.2 / 261.0_f64.sqrt();
        let d2 = (100.0 / strike).ln() / width - 0.5 * width;
        let density = (-0.5 * d2 * d2).exp() / (2.0 * std::f64::consts::PI).sqrt();
        let sign = if direction == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        let expected = -sign * density * (1.0 + d2 / width) / (10000.0 * width);
        let saved = engine.solve(&option, &context, 95.0..=105.0)?;
        for result in [
            engine.price_with_greeks_with_settings(&option, &context, request, shifts)?,
            saved.price_with_greeks(100.0, request, shifts.spot_shift)?,
        ] {
            let gamma = result.require(Greek::Gamma)?;
            assert!((gamma - expected).abs() < 1e-7, "{gamma} != {expected}");
        }
    }
    Ok(())
}

#[test]
fn short_two_fixing_binary_uses_the_exact_payoff_when_expiry_implies_touch() -> Result<()> {
    let start = start();
    let expiry = start.add_days(1)?;
    let mut terms = BinaryBarrierTerms::new(
        OptionType::Put,
        100.0,
        start,
        expiry,
        100.0,
        BarrierType::DownAndIn,
    );
    terms.observation_schedule = Some(fixture_schedule(
        vec![start.add_micros(43_200_000_000)?, expiry],
        terms.calendar.as_ref(),
    ));
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.005)?,
        100.01,
        start,
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let digital = DigitalOption::cash_or_nothing(OptionType::Put, 100.0, 10.0, start, expiry)?;
    let expected = AnalyticDigitalEngine.price(&digital, &context)?;
    for (kind, expected) in [
        (BarrierType::DownAndIn, expected),
        (BarrierType::DownAndOut, 0.0),
    ] {
        terms.barrier_type = kind;
        let option = BinaryBarrierOption::cash(terms.clone(), 10.0)?;
        let saved = engine.solve(&option, &context, 100.0..=100.02)?;
        for actual in [engine.price(&option, &context)?, saved.price(100.01)?] {
            assert!(
                (actual - expected).abs() < 1e-12,
                "{kind:?}: {actual} != {expected}"
            );
        }
        assert_eq!(
            engine.greek_method(&option, &context)?,
            GreekMethod::Numerical
        );
    }
    Ok(())
}

#[test]
fn short_two_fixing_binary_resolves_distinct_strike_and_barrier() -> Result<()> {
    let start = start();
    let expiry = start.add_days(1)?;
    let mut terms = BinaryBarrierTerms::new(
        OptionType::Call,
        100.02,
        start,
        expiry,
        100.0,
        BarrierType::DownAndOut,
    );
    terms.observation_schedule = Some(fixture_schedule(
        vec![start.add_micros(43_200_000_000)?, expiry],
        terms.calendar.as_ref(),
    ));
    let option = BinaryBarrierOption::cash(terms, 10.0)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.005)?,
        100.01,
        start,
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let saved = engine.solve(&option, &context, 100.0..=100.02)?;
    // Integrate the terminal lognormal call probability over surviving first fixings.
    let expected = 4.515_477_780_482_528;
    for actual in [engine.price(&option, &context)?, saved.price(100.01)?] {
        assert!((actual - expected).abs() < 0.005, "{actual} != {expected}");
    }
    Ok(())
}

#[test]
fn scheduled_single_expiry_observation_matches_digital_portfolios() {
    for (inside, outside, level) in [
        (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.125),
        (BarrierType::DownAndIn, BarrierType::DownAndOut, 79.875),
    ] {
        for asset in [false, true] {
            let digital = |direction, strike| {
                let option = if asset {
                    DigitalOption::asset_or_nothing(direction, strike, start(), end())
                } else {
                    DigitalOption::cash_or_nothing(direction, strike, 10.0, start(), end())
                }
                .unwrap();
                AnalyticDigitalEngine.price(&option, &market()).unwrap()
            };
            let touched = digital(
                if level > 100.0 {
                    OptionType::Call
                } else {
                    OptionType::Put
                },
                level,
            );
            let total = if asset {
                100.0 * (-0.01_f64).exp()
            } else {
                10.0 * (-0.04_f64).exp()
            };
            for kind in [inside, outside] {
                let mut terms = TouchOptionTerms::new(start(), end(), level, kind);
                terms.observation_schedule =
                    Some(fixture_schedule(vec![end()], terms.calendar.as_ref()));
                let option = if asset {
                    TouchOption::asset(terms)
                } else {
                    TouchOption::cash(terms, 10.0)
                }
                .unwrap();
                let expected = if kind == inside {
                    touched
                } else {
                    total - touched
                };
                assert!(
                    (engine(1600).price(&option, &market()).unwrap() - expected).abs()
                        < if asset { 0.003 } else { 0.0003 }
                );
                for direction in [OptionType::Call, OptionType::Put] {
                    let mut terms =
                        BinaryBarrierTerms::new(direction, 100.0, start(), end(), level, kind);
                    terms.observation_schedule =
                        Some(fixture_schedule(vec![end()], terms.calendar.as_ref()));
                    let option = if asset {
                        BinaryBarrierOption::asset(terms)
                    } else {
                        BinaryBarrierOption::cash(terms, 10.0)
                    }
                    .unwrap();
                    let hit_payoff = if (level > 100.0) == (direction == OptionType::Call) {
                        touched
                    } else {
                        0.0
                    };
                    let expected = if kind == inside {
                        hit_payoff
                    } else {
                        digital(direction, 100.0) - hit_payoff
                    };
                    assert!(
                        (engine(1600).price(&option, &market()).unwrap() - expected).abs()
                            < if asset { 0.004 } else { 0.0004 }
                    );
                }
            }
        }
    }
}

fn context(spot: f64, time: Timestamp) -> PricingContext {
    market()
        .replace(PricingContextChanges {
            spot_price: Some(spot),
            valuation_time: Some(time),
            ..Default::default()
        })
        .unwrap()
}
#[test]
fn history_current_expiry_and_prior_payments_use_core_rules() {
    let engine = engine(400);
    for asset in [false, true] {
        for timing in [SettlementTiming::AtHit, SettlementTiming::AtExpiry] {
            let mut terms = TouchOptionTerms::new(start(), end(), 120.0, BarrierType::UpAndIn);
            terms.settlement_timing = timing;
            let option = if asset {
                TouchOption::asset(terms)
            } else {
                TouchOption::cash(terms, 10.0)
            }
            .unwrap();
            let amount = if asset { 130.0 } else { 10.0 };
            let expected = if timing == SettlementTiming::AtHit {
                amount
            } else {
                amount * (-if asset { 0.01_f64 } else { 0.04_f64 }).exp()
            };
            assert!(
                (engine.price(&option, &context(130.0, start())).unwrap() - expected).abs() < 1e-12
            );
            let tomorrow = Date::new(2025, 1, 2).unwrap().start_of_day();
            assert!(matches!(
                engine
                    .price(&option, &context(130.0, tomorrow))
                    .unwrap_err(),
                Error::MissingHistory(_)
            ));
            let known = option
                .replace(TouchOptionChanges {
                    touch_state: Some(Some(BarrierTouchState::Touched)),
                    ..Default::default()
                })
                .unwrap();
            assert!(matches!(
                engine.price(&known, &market()).unwrap_err(),
                Error::InvalidInput(_)
            ));
            let value = engine.price(&known, &context(100.0, tomorrow)).unwrap();
            if timing == SettlementTiming::AtHit {
                assert_eq!(value, 0.0);
            }
            assert!(matches!(
                implied_volatility(
                    &engine,
                    &known,
                    &context(100.0, tomorrow),
                    value,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0),
                )
                .unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
            let untouched = option
                .replace(TouchOptionChanges {
                    touch_state: Some(Some(BarrierTouchState::Untouched)),
                    ..Default::default()
                })
                .unwrap();
            for spot in [100.0, 120.0, 130.0] {
                let ctx = context(spot, end());
                let expected = if spot >= 120.0 {
                    if asset { spot } else { 10.0 }
                } else {
                    0.0
                };
                let result = engine
                    .price_with_greeks(&untouched, &ctx, GreeksRequest::all())
                    .unwrap();
                assert_eq!(result.price(), expected);
                for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
                    assert_eq!(result.get(greek), None);
                }
                for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
                    assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
                }
            }
            assert_eq!(option.touch_state(), None);
        }
        for kind in [BarrierType::UpAndIn, BarrierType::UpAndOut] {
            let option = if asset {
                BinaryBarrierOption::asset(BinaryBarrierTerms::new(
                    OptionType::Call,
                    100.0,
                    start(),
                    end(),
                    120.0,
                    kind,
                ))
            } else {
                BinaryBarrierOption::cash(
                    BinaryBarrierTerms::new(OptionType::Call, 100.0, start(), end(), 120.0, kind),
                    10.0,
                )
            }
            .unwrap()
            .replace(BinaryBarrierOptionChanges {
                touch_state: Some(Some(BarrierTouchState::Untouched)),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(engine.price(&option, &context(100.0, end())).unwrap(), 0.0);
            let ctx = context(110.0, end());
            assert_eq!(
                engine.price(&option, &ctx).unwrap(),
                if kind == BarrierType::UpAndOut {
                    if asset { 110.0 } else { 10.0 }
                } else {
                    0.0
                }
            );
        }
    }
}

#[test]
fn early_scheduled_at_hit_horizon_and_resolved_flows_use_only_required_curves() {
    let fixing = Date::new(2025, 6, 30).unwrap().start_of_day();
    let curve = RateTermStructure::new(start(), vec![fixing], vec![0.97]).unwrap();
    let model = BlackScholesMertonParameters::new(curve.clone(), curve, 0.2).unwrap();
    let ctx = market()
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            ..Default::default()
        })
        .unwrap();
    let mut terms = TouchOptionTerms::new(start(), end(), 120.125, BarrierType::UpAndIn);
    terms.observation_schedule = Some(fixture_schedule(vec![fixing], terms.calendar.as_ref()));
    terms.settlement_timing = SettlementTiming::AtHit;
    let option = TouchOption::cash(terms.clone(), 10.0).unwrap();
    let digital = DigitalOption::cash_or_nothing(
        OptionType::Call,
        terms.barrier_level,
        10.0,
        start(),
        fixing,
    )
    .unwrap();
    let expected = AnalyticDigitalEngine.price(&digital, &ctx).unwrap();
    assert!((engine(1600).price(&option, &ctx).unwrap() - expected).abs() < 0.0004);
    terms.settlement_timing = SettlementTiming::AtExpiry;
    assert!(matches!(
        engine(400)
            .price(&TouchOption::cash(terms, 10.0).unwrap(), &ctx)
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    let at = context(130.0, fixing);
    assert_eq!(engine(400).price(&option, &at).unwrap(), 10.0);
    let after = context(130.0, Timestamp::new(fixing.date(), 0, 0, 0, 1).unwrap());
    assert!(matches!(
        engine(400).price(&option, &after).unwrap_err(),
        Error::MissingHistory(_)
    ));
    assert_eq!(
        engine(400)
            .price(
                &option
                    .replace(TouchOptionChanges {
                        touch_state: Some(Some(BarrierTouchState::Untouched)),
                        ..Default::default()
                    })
                    .unwrap(),
                &after
            )
            .unwrap(),
        0.0
    );
}

#[test]
fn greeks_and_implied_volatility_preserve_inputs_and_error_categories() {
    let mut terms = TouchOptionTerms::new(start(), end(), 120.13, BarrierType::UpAndIn);
    terms.touch_state = Some(BarrierTouchState::Untouched);
    let option = TouchOption::cash(terms, 10.0).unwrap();
    let engine = engine(800);
    let ctx = context(100.0, Date::new(2025, 1, 2).unwrap().start_of_day());
    let result = engine
        .price_with_greeks(&option, &ctx, GreeksRequest::all())
        .unwrap();
    assert!(Greek::ALL.into_iter().all(|g| result.get(g).is_some()));
    let scalar = numerical_greeks(
        &engine,
        &option,
        &ctx,
        GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega, Greek::Rho]),
        Default::default(),
    )
    .unwrap();
    for greek in [Greek::Delta, Greek::Gamma, Greek::Vega, Greek::Rho] {
        assert!(
            (scalar.require(greek).unwrap() - result.require(greek).unwrap()).abs() < 1e-5,
            "{greek:?}"
        );
    }
    let recovered = implied_volatility(
        &engine,
        &option,
        &ctx,
        result.price(),
        ImpliedVolatilitySettings::new(0.1, 0.3),
    )
    .unwrap();
    assert!((recovered - 0.2).abs() < 1e-7);
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &ctx,
            -1.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::RootNotBracketed(_)
    ));

    let at = context(120.13, start());
    let unknown = option
        .replace(TouchOptionChanges {
            touch_state: Some(None),
            ..Default::default()
        })
        .unwrap();
    let result_at = engine
        .price_with_greeks(&unknown, &at, GreeksRequest::all())
        .unwrap();
    assert_eq!(result_at.get(Greek::Delta), None);
    assert_eq!(result_at.get(Greek::Gamma), None);
    assert_eq!(engine.price(&option, &ctx).unwrap(), result.price());
    assert_eq!(ctx.spot_price(), 100.0);
}

#[test]
fn grids_schedules_and_validation_fail_before_mutating_inputs() {
    let mut terms = TouchOptionTerms::new(start(), end(), 120.13, BarrierType::UpAndIn);
    terms.observation_schedule = Some(fixture_schedule(vec![end()], terms.calendar.as_ref()));
    let option = TouchOption::cash(terms.clone(), 10.0).unwrap();
    for settings in [
        FiniteDifferenceSettings {
            asset_step_count: 2,
            ..Default::default()
        },
        FiniteDifferenceSettings {
            time_step_count: 0,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            FiniteDifferenceBinaryBarrierEngine::new(settings).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for settings in [
        FiniteDifferenceSettings {
            asset_upper_boundary: Some(120.0),
            ..Default::default()
        },
        FiniteDifferenceSettings {
            time_step_count: 1,
            scheme: FiniteDifferenceScheme::ExplicitEuler,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            FiniteDifferenceBinaryBarrierEngine::new(settings)
                .unwrap()
                .price(&option, &market())
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    terms.observation_schedule = Some(fixture_schedule(
        vec![Date::new(2025, 1, 4).unwrap().start_of_day()],
        Some(&TradingCalendar::all_days()),
    ));
    terms.calendar = Some(TradingCalendar::weekdays());
    terms.touch_state = Some(BarrierTouchState::Touched);
    assert!(matches!(
        TouchOption::cash(terms.clone(), 10.0),
        Err(Error::InvalidInput(_))
    ));
    terms.barrier_type = BarrierType::UpAndOut;
    terms.settlement_timing = SettlementTiming::AtHit;
    assert!(matches!(
        TouchOption::cash(terms, 10.0).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(option.touch_state(), None);
}

#[test]
fn two_fixing_cash_asset_and_settlement_prices_match_independent_integrals() {
    // Conditional lognormal integration reference.
    for (inside, outside, level, references) in [
        (
            BarrierType::DownAndIn,
            BarrierType::DownAndOut,
            79.875,
            [
                [
                    1.334_200_186_678_343,
                    1.344_240_099_088_197_7,
                    8.273_694_485_268_15,
                ],
                [
                    9.978_663_535_801_967,
                    9.997_735_021_151_383,
                    89.026_322_308_668_2,
                ],
            ],
        ),
        (
            BarrierType::UpAndIn,
            BarrierType::UpAndOut,
            120.125,
            [
                [
                    2.170_750_434_560_485_3,
                    2.190_815_043_056_702,
                    7.437_144_244_500_472,
                ],
                [
                    28.447_837_233_767_252,
                    28.512_856_309_452_633,
                    70.557_149_260_414_19,
                ],
            ],
        ),
    ] {
        for asset in [false, true] {
            for (index, (kind, timing)) in [
                (inside, SettlementTiming::AtExpiry),
                (inside, SettlementTiming::AtHit),
                (outside, SettlementTiming::AtExpiry),
            ]
            .into_iter()
            .enumerate()
            {
                let mut terms = TouchOptionTerms::new(start(), end(), level, kind);
                terms.observation_schedule = Some(fixture_schedule(
                    vec![Date::new(2025, 6, 30).unwrap().start_of_day(), end()],
                    terms.calendar.as_ref(),
                ));
                terms.settlement_timing = timing;
                let option = if asset {
                    TouchOption::asset(terms)
                } else {
                    TouchOption::cash(terms, 10.0)
                }
                .unwrap();
                let expected = references[usize::from(asset)][index];
                let value = engine(1600).price(&option, &market()).unwrap();
                assert!((value - expected).abs() < if asset { 0.001 } else { 0.0001 });
            }
        }
    }
}

#[test]
fn explicit_implicit_and_damped_schemes_preserve_supported_payoffs() {
    for kind in [BarrierType::UpAndIn, BarrierType::UpAndOut] {
        let option =
            TouchOption::cash(TouchOptionTerms::new(start(), end(), 120.13, kind), 10.0).unwrap();
        let expected = AnalyticBinaryBarrierEngine
            .price(&option, &market())
            .unwrap();
        for scheme in [
            FiniteDifferenceScheme::ExplicitEuler,
            FiniteDifferenceScheme::ImplicitEuler,
            FiniteDifferenceScheme::CrankNicolson,
            FiniteDifferenceScheme::Rannacher,
        ] {
            let engine = FiniteDifferenceBinaryBarrierEngine::new(FiniteDifferenceSettings {
                asset_step_count: 100,
                time_step_count: 2000,
                scheme,
                asset_upper_boundary: Some(400.0),
            })
            .unwrap();
            assert!((engine.price(&option, &market()).unwrap() - expected).abs() < 0.03);
        }
    }
}

#[test]
fn continuous_binary_domains_retain_configured_nodes_and_explicit_stability() {
    let option = TouchOption::cash(
        TouchOptionTerms::new(start(), end(), 120.0, BarrierType::UpAndIn),
        10.0,
    )
    .unwrap();
    let make = |upper, scheme| {
        FiniteDifferenceBinaryBarrierEngine::new(FiniteDifferenceSettings {
            asset_step_count: 800,
            time_step_count: 2000,
            scheme,
            asset_upper_boundary: Some(upper),
        })
        .unwrap()
    };
    let expected = make(400.0, FiniteDifferenceScheme::Rannacher)
        .price(&option, &market())
        .unwrap();
    for upper in [10_000.0, 1e9] {
        assert_eq!(
            make(upper, FiniteDifferenceScheme::Rannacher)
                .price(&option, &market())
                .unwrap(),
            expected
        );
    }
    assert!(matches!(
        make(480.0, FiniteDifferenceScheme::ExplicitEuler)
            .price(&option, &market())
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
}
