#[path = "support/barrier_risk.rs"]
mod barrier_risk;
use barrier_risk::market;
#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::engines::{FiniteDifferenceScheme, FiniteDifferenceSettings};
use kiyosi::*;

fn terms(kind: DoubleBarrierType, direction: OptionType) -> DoubleBarrierOptionTerms {
    DoubleBarrierOptionTerms::new(
        direction,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
        79.87,
        120.13,
        kind,
    )
}

#[test]
fn default_scheme_preserves_narrow_double_barrier_prices() {
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    t.lower_barrier = 99.5;
    t.upper_barrier = 100.5;
    t.strike = 90.0;
    let option = DoubleBarrierOption::new(t).unwrap();
    let settings = FiniteDifferenceSettings {
        asset_step_count: 80,
        time_step_count: 400,
        ..Default::default()
    };
    for scheme in [
        FiniteDifferenceScheme::Rannacher,
        FiniteDifferenceScheme::ImplicitEuler,
    ] {
        let price = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
            scheme,
            ..settings
        })
        .unwrap()
        .price(&option, &market(100.0))
        .unwrap();
        assert!((0.0..1e-8).contains(&price), "{scheme:?}: {price}");
    }
}

#[test]
fn continuous_prices_match_analytic_at_both_edges_with_all_rebates() {
    let engine = FiniteDifferenceDoubleBarrierEngine::default();
    for kind in [DoubleBarrierType::KnockIn, DoubleBarrierType::KnockOut] {
        for direction in [OptionType::Call, OptionType::Put] {
            for rebate in [0.0, 2.0] {
                for timing in [RebateTiming::AtExpiry, RebateTiming::AtHit] {
                    if kind == DoubleBarrierType::KnockIn && timing == RebateTiming::AtHit {
                        continue;
                    }
                    let mut t = terms(kind, direction);
                    t.rebate = rebate;
                    t.rebate_timing = timing;
                    let option = DoubleBarrierOption::new(t).unwrap();
                    for spot in [100.0, 79.88, 120.12] {
                        let context = market(spot);
                        let expected = AnalyticDoubleBarrierEngine
                            .price(&option, &context)
                            .unwrap();
                        let actual = engine.price(&option, &context).unwrap();
                        assert!(
                            (actual - expected).abs() < 1e-8 + 0.001 * expected.abs(),
                            "{kind:?} {direction:?} {timing:?} {spot}: {actual} != {expected}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn current_history_expiry_and_resolved_values_precede_grid_validation() -> Result<()> {
    let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(1.0),
        ..Default::default()
    })?;
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    t.rebate = 3.0;
    t.rebate_timing = RebateTiming::AtHit;
    let option = DoubleBarrierOption::new(t.clone())?;
    let with_state = |state| {
        option.replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(state)),
            ..Default::default()
        })
    };
    barrier_risk::assert_history_before_grid(
        &engine,
        &option,
        t.upper_barrier,
        &with_state(BarrierTouchState::Touched)?,
        &with_state(BarrierTouchState::Untouched)?,
    )?;
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    assert!(matches!(
        engine.price(&DoubleBarrierOption::new(t)?, &market(100.0)),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn native_and_mixed_greeks_match_scalar_stencils_and_solver_preserves_inputs() -> Result<()> {
    let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    t.touch_state = Some(BarrierTouchState::Untouched);
    let option = DoubleBarrierOption::new(t)?;
    barrier_risk::assert_greeks_and_solver(&engine, &option, &market(100.0))
}

#[test]
fn node_curves_align_with_observations_and_preserve_rebate_discounts() -> Result<()> {
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    let first = Date::new(2025, 4, 2)?.start_of_day();
    t.observation_schedule = Some(fixture_schedule(
        vec![first, t.expiry_time],
        t.calendar.as_ref(),
    ));
    t.rebate = 7.0;
    t.rebate_timing = RebateTiming::AtHit;
    let at_hit = DoubleBarrierOption::new(t.clone())?;
    t.rebate_timing = RebateTiming::AtExpiry;
    let at_expiry = DoubleBarrierOption::new(t)?;
    let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
        time_step_count: 800,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    barrier_risk::assert_rebate_discounts(&engine, first, &at_hit, &at_expiry)
}

#[test]
fn scheduled_explicit_stability_preserves_the_uniform_grid_boundary() -> Result<()> {
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    barrier_risk::assert_explicit_stability(
        FiniteDifferenceDoubleBarrierEngine::new,
        &DoubleBarrierOption::new(t)?,
    )
}

#[test]
fn one_two_and_early_fixings_match_independent_lognormal_integrals() {
    let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
        asset_step_count: 800,
        time_step_count: 2000,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })
    .unwrap();
    for direction in [OptionType::Call, OptionType::Put] {
        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
            // Independent truncated lognormal moments and conditional Simpson integration.
            let expected = match (direction, timing) {
                (OptionType::Call, RebateTiming::AtHit) => [
                    3.500_902_014_735_285,
                    3.271_334_905_944_365,
                    6.639_938_084_779_594,
                ],
                (OptionType::Call, RebateTiming::AtExpiry) => [
                    3.500_902_014_735_285,
                    3.265_169_529_935_187_5,
                    6.633_772_708_770_416,
                ],
                (OptionType::Put, RebateTiming::AtHit) => [
                    3.751_317_593_848_792_6,
                    3.625_403_547_056_135_4,
                    5.417_319_947_449_319,
                ],
                (OptionType::Put, RebateTiming::AtExpiry) => [
                    3.751_317_593_848_792_6,
                    3.619_238_171_046_958,
                    5.411_154_571_440_141,
                ],
            };
            let mut t = terms(DoubleBarrierType::KnockOut, direction);
            t.lower_barrier = 80.125;
            t.upper_barrier = 120.125;
            t.rebate = 2.0;
            t.rebate_timing = timing;

            let first = Date::new(2025, 6, 30).unwrap().start_of_day();
            for (index, dates) in [vec![t.expiry_time], vec![first, t.expiry_time], vec![first]]
                .into_iter()
                .enumerate()
            {
                t.observation_schedule = Some(fixture_schedule(dates, t.calendar.as_ref()));
                let option = DoubleBarrierOption::new(t.clone()).unwrap();
                let actual = engine.price(&option, &market(100.25)).unwrap();
                assert!(
                    (actual - expected[index]).abs() < 0.002,
                    "{direction:?} {timing:?} {index}: {actual} != {}",
                    expected[index]
                );
            }
        }
    }
}

#[test]
fn narrow_interim_event_cells_remain_positive_and_converge() {
    let mut worst = [0.0_f64; 3];
    for (lower, upper, expected) in [
        (80.05, 80.0501, 4.679_426_692_850_714e-6),
        (80.24995, 80.25005, 4.911_862_839_657_502_5e-6),
        (80.74995, 80.75005, 5.530_362_272_706_519_5e-6),
    ] {
        let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
        t.strike = 80.0;
        t.lower_barrier = lower;
        t.upper_barrier = upper;
        t.observation_schedule = Some(fixture_schedule(
            vec![Date::new(2025, 6, 30).unwrap().start_of_day()],
            t.calendar.as_ref(),
        ));
        let option = DoubleBarrierOption::new(t).unwrap();
        for scheme in [
            FiniteDifferenceScheme::CrankNicolson,
            FiniteDifferenceScheme::Rannacher,
            FiniteDifferenceScheme::ImplicitEuler,
        ] {
            for (index, count) in [800, 1600, 3200].into_iter().enumerate() {
                let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
                    asset_step_count: count,
                    time_step_count: 2000,
                    scheme,
                    asset_upper_boundary: Some(400.0),
                })
                .unwrap();
                let actual = engine.price(&option, &market(100.25)).unwrap();
                assert!(actual > 0.0);
                let relative = (actual - expected).abs() / expected;
                assert!(relative < 0.02, "{lower} {scheme:?} {count}: {relative}");
                worst[index] = worst[index].max(relative);
            }
        }
    }
    assert!(worst[2] < worst[0] && worst[2] < 0.01);
}

#[test]
fn continuous_grid_refinement_and_schemes_preserve_contracts() {
    let mut t = terms(DoubleBarrierType::KnockOut, OptionType::Call);
    t.lower_barrier = 80.0;
    t.upper_barrier = 120.0;
    let option = DoubleBarrierOption::new(t).unwrap();
    for spot in [80.125, 100.0, 119.875] {
        let context = market(spot);
        let expected = AnalyticDoubleBarrierEngine
            .price(&option, &context)
            .unwrap();
        let mut errors = Vec::new();
        for count in [80, 160, 320] {
            let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
                asset_step_count: count,
                time_step_count: count,
                ..Default::default()
            })
            .unwrap();
            errors.push((engine.price(&option, &context).unwrap() - expected).abs());
        }
        assert!(errors[2] < errors[0] && errors[2] < 0.001);
    }
    for (scheme, count) in [
        (FiniteDifferenceScheme::ImplicitEuler, 320),
        (FiniteDifferenceScheme::ExplicitEuler, 40),
    ] {
        let engine = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
            asset_step_count: count,
            time_step_count: 2000,
            scheme,
            ..Default::default()
        })
        .unwrap();
        assert!(
            (engine.price(&option, &market(100.0)).unwrap() - 1.083_881_459_258_316_6).abs() < 0.01
        );
    }
    let unstable = FiniteDifferenceDoubleBarrierEngine::new(FiniteDifferenceSettings {
        asset_step_count: 400,
        time_step_count: 1,
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        unstable.price(&option, &market(100.0)).unwrap_err(),
        Error::InvalidInput(_)
    ));
    for spot in [80.0, 120.0] {
        let result = FiniteDifferenceDoubleBarrierEngine::default()
            .price_with_greeks(&option, &market(spot), GreeksRequest::all())
            .unwrap();
        assert_eq!(result.get(Greek::Delta), None);
        assert_eq!(result.get(Greek::Gamma), None);
    }
}
