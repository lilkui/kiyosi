#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::engines::{
    FiniteDifferenceEngine, FiniteDifferenceScheme, FiniteDifferenceSettings, QuadratureSettings,
};
use kiyosi::*;

#[test]
fn long_dated_down_and_out_put_uses_a_diffusion_aware_upper_edge() -> Result<()> {
    let start = Date::new(2025, 1, 2)?.start_of_day();
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Put,
        135.0,
        start,
        start.add_days(1825)?,
        105.0,
        BarrierType::DownAndOut,
    ))?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.02, 0.01, 0.47)?,
        140.0,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::default();
    // QuantLib 1.44 analytic barrier price.
    let expected = 0.055_089_826_904_225_7;
    let price = engine.price(&option, &context)?;
    let result = engine.price_with_greeks(&option, &context, GreeksRequest::new([Greek::Rho]))?;
    let saved = engine.solve(&option, &context, 139.0..=141.0)?;
    for actual in [price, result.price(), saved.price(140.0)?] {
        assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
    }
    Ok(())
}

#[test]
fn continuous_upper_edge_uses_barrier_for_scalar_and_saved_prices() -> Result<()> {
    let option = BarrierOption::new(terms(BarrierType::UpAndOut, OptionType::Call))?;
    let context = market(100.0);
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(110.0),
        ..Default::default()
    })?;
    let expected = FiniteDifferenceBarrierEngine::default().price(&option, &context)?;
    assert!((engine.price(&option, &context)? - expected).abs() <= 1e-12);
    let saved = engine.solve(&option, &context, 90.0..=130.0)?;
    assert!((saved.price(100.0)? - expected).abs() < 1e-4);
    assert_eq!(saved.price(130.0)?, 0.0);
    Ok(())
}

#[test]
fn explicit_grid_edge_blocks_only_the_speed_bump() -> Result<()> {
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(101.0),
        ..Default::default()
    })?;
    let context = market(100.0);
    for kind in [BarrierType::DownAndOut, BarrierType::UpAndOut] {
        let option = BarrierOption::new(terms(kind, OptionType::Call))?;
        let result = engine.price_with_greeks_with_settings(
            &option,
            &context,
            GreeksRequest::new([Greek::Delta, Greek::Speed]),
            NumericalShiftSettings {
                spot_shift: Some(2.0),
                ..Default::default()
            },
        )?;
        assert_eq!(result.price(), engine.price(&option, &context)?);
        assert_eq!(result.status(Greek::Delta), GreekStatus::Available);
        // The continuous up barrier sets its own edge above the shifted spot.
        let expected = if kind == BarrierType::UpAndOut {
            GreekStatus::Available
        } else {
            GreekStatus::StencilUnavailable
        };
        assert_eq!(result.status(Greek::Speed), expected);
    }
    Ok(())
}

#[test]
fn expiry_knock_ins_preserve_zero_and_narrow_payoff_bands() -> Result<()> {
    let context = market(100.0);
    let engine = FiniteDifferenceBarrierEngine::default();
    for (kind, direction, sign) in [
        (BarrierType::DownAndIn, OptionType::Call, 1.0),
        (BarrierType::UpAndIn, OptionType::Put, -1.0),
    ] {
        let mut t = terms(kind, direction);
        t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], None));
        for width in [0.0, 0.05] {
            t.barrier_level = t.strike + sign * width;
            let option = BarrierOption::new(t.clone())?;
            let expected = AnalyticBarrierEngine.price(&option, &context)?;
            let saved = engine.solve(&option, &context, 90.0..=110.0)?;
            for price in [engine.price(&option, &context)?, saved.price(100.0)?] {
                assert!(
                    (price - expected).abs() <= expected * 0.001,
                    "{kind:?} {price} != {expected}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn scheduled_knock_in_uses_matching_rollback_steps_for_parity() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(30)?;
    let calendar = TradingCalendar::all_days();
    let mut terms = BarrierOptionTerms::new(
        OptionType::Call,
        130.0,
        start,
        end,
        90.0,
        BarrierType::DownAndIn,
    );
    terms.observation_schedule = Some(fixture_schedule(
        (1..=30)
            .map(|day| start.add_days(day))
            .collect::<Result<_>>()?,
        Some(&calendar),
    ));
    terms.calendar = Some(calendar);
    let option = BarrierOption::new(terms)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.03, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::default();
    let saved = engine.solve(&option, &context, 99.0..=101.0)?;
    // The matching European call is worth about 3.86e-6. The knock-in
    // additionally requires a large downward move before that rally.
    for price in [engine.price(&option, &context)?, saved.price(100.0)?] {
        assert!((0.0..1e-12).contains(&price), "{price}");
    }
    Ok(())
}

#[test]
fn scheduled_barrier_rejects_drift_that_overwhelms_grid_diffusion() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let mut terms = BarrierOptionTerms::new(
        OptionType::Put,
        100.0,
        start,
        end,
        102.0,
        BarrierType::UpAndIn,
    );
    terms.rebate = 2.0;
    terms.calendar = Some(TradingCalendar::all_days());
    terms.observation_schedule = Some(fixture_schedule(
        vec![start.add_days(30)?, start.add_days(100)?, end],
        terms.calendar.as_ref(),
    ));
    let option = BarrierOption::new(terms)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.001)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::default();
    assert!(matches!(
        engine.price(&option, &context),
        Err(Error::ComputationFailure(_))
    ));
    assert!(matches!(
        engine.solve(&option, &context, 99.9..=100.1),
        Err(Error::ComputationFailure(_))
    ));
    Ok(())
}

#[test]
fn nearby_grid_sizes_resolve_narrow_up_and_out_payoff() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        start.add_days(30)?,
        100.15,
        BarrierType::UpAndOut,
    ))?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.03, 0.01, 0.005)?,
        99.9,
        start,
    )?;
    let expected = AnalyticBarrierEngine.price(&option, &context)?;
    for asset_step_count in [799, 800] {
        let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
            asset_step_count,
            ..Default::default()
        })?;
        let saved = engine.solve(&option, &context, 99.89..=99.91)?;
        for actual in [engine.price(&option, &context)?, saved.price(99.9)?] {
            assert!(
                (actual - expected).abs() < 0.005 * expected,
                "asset steps={asset_step_count}: {actual} != {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn short_continuous_barrier_resolves_diffusion_and_strike() -> Result<()> {
    let start = Date::new(2025, 1, 6)?.start_of_day();
    let end = start.add_days(1)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.05)?,
        99.5,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::default();
    for rebate in [0.0, 3.0] {
        let mut terms = BarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            99.0,
            BarrierType::DownAndOut,
        );
        terms.rebate = rebate;
        let option = BarrierOption::new(terms)?;
        let expected = AnalyticBarrierEngine.price(&option, &context)?;
        let saved = engine.solve(&option, &context, 99.4..=99.6)?;
        for actual in [engine.price(&option, &context)?, saved.price(99.5)?] {
            assert!(
                (actual - expected).abs() < 0.001 * expected,
                "rebate={rebate}: {actual} != {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn continuous_barrier_resolves_low_volatility_near_the_edge() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        95.0,
        start,
        end,
        99.9,
        BarrierType::DownAndOut,
    ))?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, 0.01)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::default();
    let expected = AnalyticBarrierEngine.price(&option, &context)?;
    let saved = engine.solve(&option, &context, 99.95..=100.05)?;
    for actual in [engine.price(&option, &context)?, saved.price(100.0)?] {
        assert!(
            (actual - expected).abs() < 0.005 * expected,
            "{actual} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn constant_local_volatility_resolves_continuous_barriers() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let bsm = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, 0.01)?,
        100.0,
        start,
    )?;
    let local = PricingContext::new(
        LocalVolatilityParameters::new(
            0.05,
            0.0,
            LocalVolatilitySurface::new(
                vec![start, end],
                vec![80.0, 120.0],
                vec![vec![0.01; 2]; 2],
            )?,
        )?,
        100.0,
        start,
    )?;
    let vanilla = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        95.0,
        start,
        end,
        99.9,
        BarrierType::DownAndOut,
    ))?;
    let touch = TouchOption::cash(
        TouchOptionTerms::new(start, end, 99.9, BarrierType::DownAndOut),
        1.0,
    )?;
    let vanilla_engine = FiniteDifferenceBarrierEngine::default();
    let touch_engine = FiniteDifferenceBinaryBarrierEngine::default();
    let range = 99.95..=100.05;
    for (actual, saved, expected) in [
        (
            vanilla_engine.price(&vanilla, &local)?,
            vanilla_engine
                .solve(&vanilla, &local, range.clone())?
                .price(100.0)?,
            AnalyticBarrierEngine.price(&vanilla, &bsm)?,
        ),
        (
            touch_engine.price(&touch, &local)?,
            touch_engine.solve(&touch, &local, range)?.price(100.0)?,
            AnalyticBinaryBarrierEngine.price(&touch, &bsm)?,
        ),
    ] {
        assert!(
            (actual - expected).abs() < 0.005 * expected,
            "{actual} != {expected}"
        );
        assert!(
            (saved - expected).abs() < 0.005 * expected,
            "{saved} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn earlier_knock_out_preserves_rebate_greeks_at_later_barrier() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let first = start.add_days(365)?;
    let expiry = start.add_days(730)?;
    let risk = RateTermStructure::new(start, vec![first, expiry], vec![0.9375, 0.96875])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, 0.0, 0.0)?,
        77.5,
        start,
    )?;
    let mut terms = BarrierOptionTerms::new(
        OptionType::Call,
        75.0,
        start,
        expiry,
        80.0,
        BarrierType::UpAndOut,
    );
    terms.observation_schedule = Some(fixture_schedule(
        vec![first, expiry],
        terms.calendar.as_ref(),
    ));
    terms.rebate = 10.0;
    let option = BarrierOption::new(terms)?;
    let engine = FiniteDifferenceBarrierEngine::default();
    let request = GreeksRequest::new([Greek::Delta, Greek::Rho]);
    for (strike, observation_times) in [
        (75.0, Some(vec![first, expiry])),
        (80.0, Some(vec![first, expiry])),
        (80.0, None),
    ] {
        let contract = option.replace(BarrierOptionChanges {
            strike: Some(strike),
            observation_schedule: Some(
                observation_times.map(|times| fixture_schedule(times, None)),
            ),
            ..Default::default()
        })?;
        let result = engine.price_with_greeks(&contract, &context, request)?;
        assert!((result.price() - 9.6875).abs() < 1e-12);
        assert!(result.require(Greek::Delta)?.abs() < 1e-12);
        assert!((result.require(Greek::Rho)? + 19.375).abs() < 2e-7);
        let saved = engine.solve(&contract, &context, 77.0..=78.0)?;
        let saved = saved.price_with_greeks(77.5, request, None)?;
        assert!(saved.require(Greek::Delta)?.abs() < 1e-12);
    }
    let last_only = option.replace(BarrierOptionChanges {
        observation_schedule: Some(Some(fixture_schedule(vec![expiry], None))),
        ..Default::default()
    })?;
    let result = engine.price_with_greeks(&last_only, &context, request)?;
    assert_eq!(result.status(Greek::Delta), GreekStatus::Undefined);
    Ok(())
}

fn terms(kind: BarrierType, direction: OptionType) -> BarrierOptionTerms {
    BarrierOptionTerms::new(
        direction,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
        if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
            120.13
        } else {
            79.87
        },
        kind,
    )
}
fn market(spot: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        spot,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

#[test]
fn continuous_exact_edges_match_analytic_for_all_payoffs_and_rebates() {
    let engine = FiniteDifferenceBarrierEngine::default();
    for kind in [
        BarrierType::UpAndIn,
        BarrierType::UpAndOut,
        BarrierType::DownAndIn,
        BarrierType::DownAndOut,
    ] {
        let up = matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut);
        for direction in [OptionType::Call, OptionType::Put] {
            for rebate in [0.0, 2.0] {
                let mut t = terms(kind, direction);
                t.rebate = rebate;
                for level in [t.barrier_level, if up { 120.0 } else { 80.0 }] {
                    let option = BarrierOption::new(BarrierOptionTerms {
                        barrier_level: level,
                        ..t.clone()
                    })
                    .unwrap();
                    let sign = if up { -1.0 } else { 1.0 };
                    for spot in [100.0, level + sign * 0.01, level + sign * 1e-6, level] {
                        let context = market(spot);
                        let expected = AnalyticBarrierEngine.price(&option, &context).unwrap();
                        let actual = engine.price(&option, &context).unwrap();
                        assert!(
                            (actual - expected).abs() < 1e-9 + 0.005 * expected.abs(),
                            "{kind:?} {direction:?} {rebate} {spot}: {actual} != {expected}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn scheduled_events_match_independent_two_fixing_integrals_and_time_convergence() {
    for up in [false, true] {
        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
            let mut t = terms(
                if up {
                    BarrierType::UpAndOut
                } else {
                    BarrierType::DownAndOut
                },
                if up {
                    OptionType::Call
                } else {
                    OptionType::Put
                },
            );
            t.barrier_level = if up { 110.125 } else { 90.125 };
            t.observation_schedule = Some(fixture_schedule(
                vec![
                    Date::new(2025, 6, 30).unwrap().start_of_day(),
                    t.expiry_time,
                ],
                t.calendar.as_ref(),
            ));
            t.rebate = 2.0;
            t.rebate_timing = timing;
            let option = BarrierOption::new(t).unwrap();
            // Conditional analytic payoffs integrated over the first fixing's normal density.
            let expected = match (up, timing) {
                (true, RebateTiming::AtHit) => [
                    1.455_415_832_497_453_8,
                    0.040_123_419_859_492_415,
                    -0.001_857_583_751_530_000_4,
                ],
                (true, RebateTiming::AtExpiry) => [
                    1.445_061_204_657_554_4,
                    0.039_211_235_365_161_91,
                    -0.001_889_546_085_465_098_7,
                ],
                (false, RebateTiming::AtHit) => [
                    1.375_695_064_464_372_4,
                    -0.043_561_039_438_402_28,
                    -0.000_799_252_307_714_937,
                ],
                (false, RebateTiming::AtExpiry) => [
                    1.367_279_339_807_246_3,
                    -0.042_746_898_470_831_24,
                    -0.000_853_236_609_543_728,
                ],
            };
            let mut refinements = Vec::new();
            for steps in [16, 64, 256, 2000] {
                let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
                    asset_step_count: 800,
                    time_step_count: steps,
                    asset_upper_boundary: Some(400.0),
                    ..Default::default()
                })
                .unwrap();
                let result = engine
                    .price_with_greeks(
                        &option,
                        &market(100.25),
                        GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                    )
                    .unwrap();
                let actual = [
                    result.price(),
                    result.require(Greek::Delta).unwrap(),
                    result.require(Greek::Gamma).unwrap(),
                ];
                for i in 0..3 {
                    let error = (actual[i] - expected[i]).abs();
                    if steps == 2000 {
                        assert!(error < [0.0008, 0.00003, 0.000_003][i]);
                    }
                }
                refinements.push(actual);
                assert_eq!(
                    engine.price(&option, &market(100.25)).unwrap(),
                    result.price()
                );
            }
            let fine = refinements[3];
            let mut previous = [f64::INFINITY; 3];
            for actual in &refinements[..3] {
                for i in 0..3 {
                    let error = (actual[i] - fine[i]).abs();
                    assert!(error < previous[i]);
                    previous[i] = error;
                }
            }
            for i in 0..3 {
                assert!(previous[i] < [2e-6, 5e-7, 3e-8][i]);
            }
        }
    }
}

#[test]
fn current_history_expiry_and_resolved_values_precede_grid_validation() {
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(1.0),
        ..Default::default()
    })
    .unwrap();
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    t.rebate = 3.0;
    t.rebate_timing = RebateTiming::AtHit;
    let option = BarrierOption::new(t.clone()).unwrap();
    assert_eq!(
        engine.price(&option, &market(t.barrier_level)).unwrap(),
        3.0
    );
    let later = market(100.0)
        .replace(PricingContextChanges {
            valuation_time: Some(Date::new(2025, 1, 2).unwrap().start_of_day()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &later).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let paid = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(engine.price(&paid, &later).unwrap(), 0.0);
    assert!(matches!(
        engine.price(&paid, &market(100.0)).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        implied_volatility(
            &engine,
            &paid,
            &later,
            0.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let at_expiry = later
        .replace(PricingContextChanges {
            valuation_time: Some(t.expiry_time),
            ..Default::default()
        })
        .unwrap();
    let untouched = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let result = engine
        .price_with_greeks(&untouched, &at_expiry, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.price(), 0.0);
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        assert_eq!(result.get(greek), None);
    }
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
    }
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    assert!(matches!(
        engine
            .price(&BarrierOption::new(t).unwrap(), &market(100.0))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn native_and_mixed_greeks_match_scalar_stencils_and_solver_preserves_inputs() {
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })
    .unwrap();
    let mut t = terms(BarrierType::DownAndOut, OptionType::Call);
    t.touch_state = Some(BarrierTouchState::Untouched);
    let option = BarrierOption::new(t).unwrap();
    let context = market(100.0);
    let result = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let scalar = numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::all(),
        NumericalShiftSettings {
            spot_shift: Some(0.1),
            ..Default::default()
        },
    )
    .unwrap();
    for greek in Greek::ALL {
        let actual = result.require(greek).unwrap();
        let expected = scalar.require(greek).unwrap();
        assert!(
            (actual - expected).abs() < 0.002 * expected.abs() + 1e-6,
            "{greek:?}: {actual} != {expected}"
        );
    }
    let collapsed = kiyosi::numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Speed]),
        NumericalShiftSettings {
            spot_shift: Some(1e-300),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(collapsed.get(Greek::Delta).is_none() && collapsed.get(Greek::Gamma).is_none());
    assert!(collapsed.get(Greek::Speed).is_none());
    let sigma = implied_volatility(
        &engine,
        &option,
        &context,
        result.price(),
        ImpliedVolatilitySettings::new(0.15, 0.25),
    )
    .unwrap();
    assert!((sigma - 0.2).abs() < 1e-7);
    assert_eq!(engine.price(&option, &context).unwrap(), result.price());
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
}

#[test]
fn explicit_stability_uses_the_continuous_domain_and_settings_validate_eagerly() {
    let option = BarrierOption::new(terms(BarrierType::UpAndOut, OptionType::Call)).unwrap();
    let context = market(100.0)
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.1)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    for (steps, stable) in [(800, true), (50, false), (1, false)] {
        let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
            asset_step_count: 200,
            time_step_count: steps,
            scheme: FiniteDifferenceScheme::ExplicitEuler,
            ..Default::default()
        })
        .unwrap();
        let result = engine.price(&option, &context);
        if stable {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result.unwrap_err(), Error::InvalidInput(_)));
        }
    }
    for settings in [
        FiniteDifferenceSettings {
            asset_step_count: 2,
            ..Default::default()
        },
        FiniteDifferenceSettings {
            time_step_count: 0,
            ..Default::default()
        },
        FiniteDifferenceSettings {
            asset_upper_boundary: Some(f64::NAN),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            FiniteDifferenceBarrierEngine::new(settings).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
}

#[test]
fn node_curves_align_with_observations_and_preserve_rebate_discounts() {
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    let first = Date::new(2025, 4, 2).unwrap().start_of_day();
    t.observation_schedule = Some(fixture_schedule(
        vec![first, t.expiry_time],
        t.calendar.as_ref(),
    ));
    t.rebate = 7.0;
    let curve = RateTermStructure::new(
        t.effective_time,
        vec![first, t.expiry_time],
        vec![(-0.08_f64 * 91.0 / 365.0).exp(), (-0.01_f64).exp()],
    )
    .unwrap();
    let context = market(150.0)
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(curve.clone(), curve, 1e-12)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        time_step_count: 800,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })
    .unwrap();
    for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
        t.rebate_timing = timing;
        let option = BarrierOption::new(t.clone()).unwrap();
        let expected = 7.0
            * if timing == RebateTiming::AtHit {
                (-0.08_f64 * 91.0 / 365.0).exp()
            } else {
                (-0.01_f64).exp()
            };
        assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-5);
    }
    let short = RateTermStructure::new(t.effective_time, vec![first], vec![0.99]).unwrap();
    let uncovered = context
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(short, 0.0, 0.2)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine
            .price(&BarrierOption::new(t).unwrap(), &uncovered)
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn scheduled_damping_restarts_equal_implicit_half_steps_without_new_fixings() {
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    t.expiry_time = Date::new(2025, 12, 27).unwrap().start_of_day();
    t.observation_schedule = Some(fixture_schedule(
        vec![
            Date::new(2025, 4, 1).unwrap().start_of_day(),
            Date::new(2025, 6, 30).unwrap().start_of_day(),
            Date::new(2025, 9, 28).unwrap().start_of_day(),
            t.expiry_time,
        ],
        Some(&TradingCalendar::all_days()),
    ));
    t.barrier_level = 110.125;
    t.rebate = 2.0;
    let context = market(100.25);
    for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
        t.rebate_timing = timing;
        let option = BarrierOption::new(BarrierOptionTerms {
            calendar: Some(TradingCalendar::all_days()),
            ..t.clone()
        })
        .unwrap();
        let results: Vec<_> = [
            (FiniteDifferenceScheme::Rannacher, 4),
            (FiniteDifferenceScheme::ImplicitEuler, 8),
        ]
        .into_iter()
        .map(|(scheme, steps)| {
            FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
                asset_step_count: 200,
                time_step_count: steps,
                scheme,
                asset_upper_boundary: Some(400.0),
            })
            .unwrap()
            .price_with_greeks(
                &option,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
            )
            .unwrap()
        })
        .collect();
        assert!((results[0].price() - results[1].price()).abs() < 1e-12);
        for greek in [Greek::Delta, Greek::Gamma] {
            assert!(
                (results[0].require(greek).unwrap() - results[1].require(greek).unwrap()).abs()
                    < 1e-12
            );
        }
    }
}

#[test]
fn scheduled_explicit_stability_preserves_the_uniform_grid_boundary() {
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    let option = BarrierOption::new(t).unwrap();
    let settings = FiniteDifferenceSettings {
        asset_step_count: 200,
        time_step_count: 100,
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        asset_upper_boundary: Some(400.0),
    };
    let engine = FiniteDifferenceBarrierEngine::new(settings).unwrap();
    assert!(matches!(
        engine.price(&option, &market(100.0)).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let stable = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        time_step_count: 800,
        ..settings
    })
    .unwrap();
    assert!(stable.price(&option, &market(100.0)).unwrap() > 0.0);
}

#[test]
fn scheduled_barrier_work_limit_counts_damping_half_steps() -> Result<()> {
    let mut terms = terms(BarrierType::UpAndOut, OptionType::Call);
    let start = terms.effective_time;
    terms.expiry_time = start.add_days(2000)?;
    terms.calendar = Some(TradingCalendar::all_days());
    terms.observation_schedule = Some(fixture_schedule(
        (1..=2000)
            .map(|day| start.add_days(day))
            .collect::<Result<_>>()?,
        terms.calendar.as_ref(),
    ));
    let option = BarrierOption::new(terms)?;
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_step_count: 300_000,
        time_step_count: 1,
        ..Default::default()
    })?;
    assert!(matches!(
        engine.price(&option, &market(100.0)),
        Err(Error::InvalidInput(message)) if message.contains("rollback")
    ));
    Ok(())
}

#[test]
fn scheduled_barrier_market_tangents_match_scalar_bumps() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.09)?,
        100.25,
        start,
    )?;
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let greeks = [Greek::Vega, Greek::Rho, Greek::DividendRho];
    let request = GreeksRequest::new(greeks);
    for (barrier, rebate_timing) in [
        (BarrierType::DownAndOut, RebateTiming::AtHit),
        (BarrierType::DownAndOut, RebateTiming::AtExpiry),
        (BarrierType::DownAndIn, RebateTiming::AtExpiry),
    ] {
        let mut terms = BarrierOptionTerms::new(OptionType::Put, 100.0, start, end, 80.0, barrier);
        terms.rebate = 2.0;
        terms.rebate_timing = rebate_timing;
        terms.observation_schedule = Some(fixture_schedule(
            vec![start.add_days(100)?, start.add_days(201)?, end],
            terms.calendar.as_ref(),
        ));
        let option = BarrierOption::new(terms)?;
        let result = engine.price_with_greeks(&option, &context, request)?;
        let expected = engine.price_with_greeks_with_settings(
            &option,
            &context,
            request,
            NumericalShiftSettings {
                volatility_shift: Some(0.0001),
                rate_shift: 0.000_101,
                ..Default::default()
            },
        )?;
        assert_eq!(result.price().to_bits(), expected.price().to_bits());
        for greek in greeks {
            let actual = result.require(greek)?;
            let reference = expected.require(greek)?;
            assert!(
                (actual - reference).abs() < 0.0002,
                "{greek:?}: {actual} != {reference}"
            );
        }
    }
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?,
        100.25,
        start,
    )?;
    let mut terms = BarrierOptionTerms::new(
        OptionType::Put,
        100.0,
        start,
        end,
        80.0,
        BarrierType::DownAndOut,
    );
    terms.rebate = 2.0;
    terms.rebate_timing = RebateTiming::AtHit;
    terms.observation_schedule = Some(fixture_schedule(
        vec![start.add_days(100)?, start.add_days(201)?, end],
        terms.calendar.as_ref(),
    ));
    let option = BarrierOption::new(terms)?;
    let reference = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 5000,
        ..Default::default()
    })?
    .price_with_greeks(&option, &context, request)?;
    let actual = engine.price_with_greeks(&option, &context, request)?;
    for greek in greeks {
        assert!((actual.require(greek)? - reference.require(greek)?).abs() < 0.003);
    }
    Ok(())
}

#[test]
fn expiry_fixing_volatility_greeks_match_the_truncated_call() -> Result<()> {
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    t.barrier_level = 120.0;
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
        100.0,
        t.effective_time,
    )?;
    let option = BarrierOption::new(t)?;
    // Differentiate C(100) - C(120) - 20 * cash_digital(120) at 20% volatility.
    let request = GreeksRequest::new([Greek::Vega, Greek::Volga]);
    for asset_step_count in [800, 1600] {
        let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
            asset_step_count,
            ..Default::default()
        })?;
        let vega =
            engine.price_with_greeks(&option, &context, GreeksRequest::new([Greek::Vega]))?;
        for result in [
            engine.price_with_greeks(&option, &context, request)?,
            numerical_greeks(&engine, &option, &context, request, Default::default())?,
        ] {
            let combined = result.require(Greek::Vega)?;
            let volga = result.require(Greek::Volga)?;
            assert!(
                (volga - 62.849_425).abs() < 0.02,
                "{asset_step_count}: {volga}"
            );
            assert!(
                (combined + 10.838_264).abs() < 0.002,
                "{asset_step_count}: {combined}"
            );
            assert!((combined - vega.require(Greek::Vega)?).abs() < 1e-5);
        }
    }
    Ok(())
}

#[test]
fn scheduled_barrier_spline_resolves_the_payoff_peak() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(360)?;
    let calendar = TradingCalendar::all_days();
    let option = BarrierOption::new(BarrierOptionTerms {
        calendar: Some(calendar.clone()),
        observation_schedule: Some(fixture_schedule(vec![end], Some(&calendar))),
        ..BarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            120.0,
            BarrierType::UpAndOut,
        )
    })?;
    let lower = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let upper = EuropeanOption::new(OptionType::Call, 120.0, start, end)?;
    let cash = DigitalOption::cash_or_nothing(OptionType::Call, 120.0, 20.0, start, end)?;
    let engine = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    for spot in [111.94, 111.97, 112.01] {
        let context = market(spot);
        let actual = engine.price_with_greeks(&option, &context, request)?;
        let first = AnalyticEuropeanEngine.price_with_greeks(&lower, &context, request)?;
        let second = AnalyticEuropeanEngine.price_with_greeks(&upper, &context, request)?;
        let digital = AnalyticDigitalEngine.price_with_greeks(&cash, &context, request)?;
        let expected = first.price() - second.price() - digital.price();
        assert!((actual.price() - expected).abs() < 0.001, "{spot}");
        for (greek, tolerance) in [(Greek::Delta, 5e-5), (Greek::Gamma, 1e-5)] {
            let expected =
                first.require(greek)? - second.require(greek)? - digital.require(greek)?;
            assert!(
                (actual.require(greek)? - expected).abs() < tolerance,
                "{spot} {greek:?}"
            );
        }
        let high = engine.price(&option, &market(spot + 0.01))?;
        let low = engine.price(&option, &market(spot - 0.01))?;
        assert!(
            (actual.require(Greek::Delta)? - (high - low) / 0.02).abs() < 1e-7,
            "{spot}"
        );
        assert!(
            (actual.require(Greek::Gamma)? - (high - 2.0 * actual.price() + low) / 0.0001).abs()
                < 1e-6,
            "{spot}"
        );
    }
    Ok(())
}
