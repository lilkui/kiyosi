#[path = "support/autocallable.rs"]
mod autocallable_support;

use kiyosi::engines::{
    FiniteDifferenceEngine, FiniteDifferenceScheme, FiniteDifferenceSettings, QuadratureSettings,
};
use kiyosi::instruments::{
    AutocallableNote, AutocallableTerms, SnowballPreset, SnowballPresetTerms,
};
use kiyosi::*;

fn date(month: u32, day: u32) -> Timestamp {
    Date::new(2025, month, day).unwrap().start_of_day()
}
fn market(spot: f64, valuation: impl Into<Timestamp>) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        spot,
        valuation.into(),
    )
    .unwrap()
}

#[test]
fn saved_snowball_does_not_replay_the_closed_prefix_at_each_fixing_level() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let start = date(1, 4);
    let end = start.add_days(2)?.add_micros(12 * 3_600_000_000)?;
    let counts = Arc::new(AtomicUsize::new(0));
    let calendar = TradingCalendar::new(
        {
            let counts = Arc::clone(&counts);
            move |_| {
                counts.fetch_add(1, Ordering::Relaxed);
                true
            }
        },
        365,
    )?;
    let times = (1..=500)
        .map(|seconds| start.add_micros(seconds * 1_000_000))
        .collect::<Result<Vec<_>>>()?;
    let levels: Vec<_> = (0..500).map(|i| 110.0 - f64::from(i) * 0.04).collect();
    let note = SnowballOption::new(SnowballTerms::new(
        0.08,
        100.0,
        50.0,
        100.0,
        40.0,
        start,
        end,
        SnowballObservation::from_columns(&times, &levels, &[0.05; 500])?,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: TimeOfDay::new(0, 0, 0, 0)?,
        },
        calendar,
    ))?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.04,
        0.04,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    counts.store(0, Ordering::Relaxed);
    let saved = engine.solve(&note, &context, 89.0..=111.0)?;
    let calendar_queries = counts.load(Ordering::Relaxed);
    assert!(
        calendar_queries < 100,
        "{calendar_queries} calendar queries"
    );
    assert!((saved.price(100.0)? - engine.price(&note, &context)?).abs() < 1e-12);
    Ok(())
}

#[test]
fn scalar_fixed_snowball_consults_the_future_calendar_once() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let calendar_calls = Arc::clone(&calls);
    let calendar = TradingCalendar::new(
        move |_| {
            calendar_calls.fetch_add(1, Ordering::Relaxed);
            true
        },
        365,
    )?;
    let start = date(1, 2);
    let expiry = start.add_days(2)?;
    let mut terms = SnowballTerms::new(
        0.0,
        100.0,
        80.0,
        100.0,
        100.0,
        start,
        expiry,
        vec![SnowballObservation::new(expiry, 110.0, 0.0)?],
        KnockInObservation::EveryTradingDay {
            observation_clock_time: TimeOfDay::new(0, 0, 0, 0)?,
        },
        calendar,
    );
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);
    let note = SnowballOption::new(terms)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
        100.0,
        start.add_micros(1)?,
    )?;
    calls.store(0, Ordering::Relaxed);
    let price = FiniteDifferenceAutocallableEngine::default().price(&note, &context)?;
    assert!((price - 1.0).abs() <= f64::EPSILON);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn terminal_binary_matches_independent_cash_and_digital_portfolio() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.1, start, end)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    for (sigma, spot) in [
        (0.2, 100.0),
        (0.0001, 97.0),
        (0.001, 97.0),
        (0.001, 97.1),
        (0.005, 97.0),
    ] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.04, 0.01, sigma)?,
            spot,
            start,
        )?;
        let expected = (-0.04_f64).exp() + AnalyticDigitalEngine.price(&digital, &context)?;
        let saved = engine.solve(&note, &context, 96.0..=101.0)?;
        for value in [engine.price(&note, &context)?, saved.price(spot)?] {
            assert!(
                (value - expected).abs() < 1e-5,
                "{sigma} {spot}: {value} != {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn low_volatility_autocall_vega_and_implied_volatility_follow_the_digital_coupon() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.1, start, end)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Vega]);
    for sigma in [0.001, 0.0049] {
        let market = PricingContext::new(
            BlackScholesMertonParameters::new(0.03, 0.0, sigma)?,
            97.0,
            start,
        )?;
        let reference = AnalyticDigitalEngine.price_with_greeks(&digital, &market, request)?;
        let actual = engine.price_with_greeks(&note, &market, request)?;
        let vega = actual.require(Greek::Vega)?;
        assert!(
            (vega - reference.require(Greek::Vega)?).abs() < 1e-3,
            "{sigma}: {vega}"
        );
        let recovered = implied_volatility(
            &engine,
            &note,
            &market,
            (-0.03_f64).exp() + reference.price(),
            ImpliedVolatilitySettings::new(1e-5, 0.01),
        )?;
        assert!((recovered - sigma).abs() < 1e-6, "{recovered}");
    }
    Ok(())
}

#[test]
fn past_knock_out_levels_do_not_size_the_grid() -> Result<()> {
    let start = date(1, 1);
    let valuation = start.add_days(30)?;
    let end = valuation.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.03, 0.0, 0.2)?,
        100.0,
        valuation,
    )?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.4, start, end)?;
    let term = start.years_until(end);
    let expected = (1.0 + 0.1 * term) * (-0.03_f64).exp()
        + term * AnalyticDigitalEngine.price(&digital, &context)?;
    for past_level in [100.0, 10_000_000.0] {
        let mut terms = BinarySnowballTerms::new(
            0.1,
            start,
            end,
            SnowballObservation::from_columns(&[start, end], &[past_level, 100.0], &[0.5; 2])?,
            TradingCalendar::all_days(),
        );
        terms.barrier_state = Some(AutocallableBarrierState::NoEvent);
        let note = BinarySnowballOption::new(terms)?;
        for asset_upper_boundary in [None, Some(400.0)] {
            let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
                asset_upper_boundary,
                ..Default::default()
            })?;
            let price = engine.price(&note, &context)?;
            assert!((price - expected).abs() < 1e-5, "{price} != {expected}");
        }
    }
    Ok(())
}

#[test]
fn monitoring_modes_and_all_variants_agree_with_quadrature() {
    fn check<T: AutocallableTerms>(note: &AutocallableNote<T>, context: &PricingContext) {
        let reference = QuadratureAutocallableEngine::new(QuadratureSettings {
            asset_step_count: 1024,
            ..Default::default()
        })
        .unwrap()
        .price(note, context)
        .unwrap();
        let fd = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            asset_step_count: 800,
            time_step_count: 2000,
            asset_upper_boundary: Some(400.0),
            ..Default::default()
        })
        .unwrap();
        let actual = fd.price(note, context).unwrap();
        assert!((actual - reference).abs() < 1e-4, "{actual} != {reference}");
    }

    let start = date(1, 1);
    let end = date(4, 1);
    let observations = SnowballObservation::from_columns(
        &[date(2, 3), date(3, 3), end],
        &[110.0, 108.0, 105.0],
        &[0.08; 3],
    )
    .unwrap();
    let context = market(100.0, start);
    for mode in [
        KnockInObservation::AtExpiry,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: kiyosi::TimeOfDay::new(0, 0, 0, 0).unwrap(),
        },
    ] {
        let (snow, ternary, phoenix) = autocallable_support::multi_event_terms(mode);

        check(&SnowballOption::new(snow).unwrap(), &context);
        check(&TernarySnowballOption::new(ternary).unwrap(), &context);
        check(&PhoenixOption::new(phoenix).unwrap(), &context);
    }
    check(
        &BinarySnowballOption::new(BinarySnowballTerms::new(
            0.06,
            start,
            end,
            observations,
            TradingCalendar::weekdays(),
        ))
        .unwrap(),
        &context,
    );
}

#[test]
fn greeks_and_solvers_preserve_inputs_and_unidentifiable_errors() {
    let end = date(4, 1);
    let mut terms = PhoenixTerms::new(
        0.08,
        100.0,
        80.0,
        100.0,
        60.0,
        date(1, 1),
        end,
        [date(2, 3), end]
            .iter()
            .zip([110.0, 105.0].iter())
            .map(|(&time, &level)| kiyosi::KnockOutObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        [date(2, 3), end]
            .iter()
            .zip([90.0; 2].iter())
            .map(|(&time, &level)| kiyosi::CouponObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        kiyosi::KnockInObservation::EveryTradingDay {
            observation_clock_time: (end).time_of_day(),
        },
        TradingCalendar::weekdays(),
    );
    terms.knock_in_observation = KnockInObservation::AtExpiry;
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);

    let note = PhoenixOption::new(terms).unwrap();
    let original = note.clone();
    let context = market(103.0, date(1, 1));
    let engine = FiniteDifferenceAutocallableEngine::default();
    let result = kiyosi::numerical_greeks(
        &engine,
        &note,
        &context,
        GreeksRequest::all(),
        NumericalShiftSettings {
            spot_shift: Some(0.25),
            ..Default::default()
        },
    )
    .unwrap();
    for greek in Greek::ALL {
        assert!(result.get(greek).is_some(), "{greek:?}");
    }
    let sigma = implied_volatility(
        &engine,
        &note,
        &context,
        result.price(),
        ImpliedVolatilitySettings::new(0.1, 0.3),
    )
    .unwrap();
    assert!((sigma - 0.2).abs() < 1e-6, "{sigma}");
    for coupon in [-0.05, 0.18] {
        let target = note
            .replace(PhoenixOptionChanges {
                coupon_per_period: Some(coupon),
                ..Default::default()
            })
            .unwrap();
        let quote = engine.price(&target, &context).unwrap();
        let solved = implied_phoenix_coupon(
            &engine,
            &note,
            &context,
            quote,
            ImpliedCouponSettings {
                lower_bound: -0.1,
                upper_bound: 0.3,
                price_tolerance: 1e-11,
                ..Default::default()
            },
        )
        .unwrap();
        let rate = solved;
        assert!((rate - coupon).abs() < 1e-8);
        assert!(
            (engine
                .price(
                    &note
                        .replace(PhoenixOptionChanges {
                            coupon_per_period: Some(solved),
                            ..Default::default()
                        })
                        .unwrap(),
                    &context
                )
                .unwrap()
                - quote)
                .abs()
                < 1e-11
        );
    }
    let settled = note
        .replace(PhoenixOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::KnockedOut)),
            ..Default::default()
        })
        .unwrap();
    let later = market(100.0, date(3, 3));
    assert_eq!(engine.price(&settled, &later).unwrap(), 0.0);
    assert!(matches!(
        implied_volatility(
            &engine,
            &settled,
            &later,
            0.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        implied_phoenix_coupon(&engine, &settled, &later, 0.0, Default::default()).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert_eq!(note, original);
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
}

#[test]
fn defaults_validation_history_and_node_curves_are_preserved() {
    let defaults = FiniteDifferenceAutocallableEngine::default().settings();
    assert_eq!(
        (defaults.asset_step_count, defaults.time_step_count),
        (800, 400)
    );
    assert_eq!(
        FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings::default())
            .unwrap()
            .settings(),
        defaults
    );
    assert!(matches!(
        FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            time_step_count: 0,
            ..Default::default()
        })
        .unwrap_err(),
        Error::InvalidInput(_)
    ));
    let start = date(1, 1);
    let end = date(4, 1);
    let note = SnowballOption::new(SnowballTerms::new(
        0.06,
        100.0,
        80.0,
        100.0,
        60.0,
        start,
        end,
        SnowballObservation::from_columns(&[date(2, 3), end], &[110.0; 2], &[0.08; 2]).unwrap(),
        kiyosi::KnockInObservation::EveryTradingDay {
            observation_clock_time: (end).time_of_day(),
        },
        TradingCalendar::weekdays(),
    ))
    .unwrap();
    let engine = FiniteDifferenceAutocallableEngine::default();
    assert!(matches!(
        engine.price(&note, &market(100.0, date(1, 2))).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let known = note
        .replace(SnowballOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
            ..Default::default()
        })
        .unwrap();
    let impossible = note
        .replace(SnowballOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::KnockedOut)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine
            .price(&impossible, &market(100.0, start))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    let clipped = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(110.0),
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        clipped.price(&known, &market(100.0, start)).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let unstable = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        time_step_count: 1,
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        unstable.price(&known, &market(100.0, start)).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let ctx = market(100.0, start);
    let curve = RateTermStructure::new(
        start,
        vec![date(2, 3), end],
        vec![
            (-0.04_f64 * 33.0 / 365.0).exp(),
            (-0.04_f64 * 90.0 / 365.0).exp(),
        ],
    )
    .unwrap();
    let curved = ctx
        .replace(PricingContextChanges {
            model_parameters: Some(
                ctx.model_parameters()
                    .as_bsm()
                    .unwrap()
                    .replace(BlackScholesMertonParameterChanges {
                        risk_free_rate: Some(curve.into()),
                        ..Default::default()
                    })
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    assert!(
        (engine.price(&known, &curved).unwrap() - engine.price(&known, &ctx).unwrap()).abs()
            < 1e-12
    );
    let short = RateTermStructure::new(start, vec![date(2, 3)], vec![0.99]).unwrap();
    let short_ctx = ctx
        .replace(PricingContextChanges {
            model_parameters: Some(
                ctx.model_parameters()
                    .as_bsm()
                    .unwrap()
                    .replace(BlackScholesMertonParameterChanges {
                        risk_free_rate: Some(short.into()),
                        ..Default::default()
                    })
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&known, &short_ctx).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(note.barrier_state(), None);
}

#[test]
fn current_threshold_greeks_and_fixed_node_curve_identifiability() {
    let start = date(1, 1);
    let end = date(4, 1);
    let mut terms = PhoenixTerms::new(
        0.08,
        100.0,
        80.0,
        100.0,
        60.0,
        start,
        end,
        [date(2, 3), end]
            .iter()
            .zip([110.0; 2].iter())
            .map(|(&time, &level)| kiyosi::KnockOutObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        [date(2, 3), end]
            .iter()
            .zip([90.0; 2].iter())
            .map(|(&time, &level)| kiyosi::CouponObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        kiyosi::KnockInObservation::EveryTradingDay {
            observation_clock_time: (end).time_of_day(),
        },
        TradingCalendar::weekdays(),
    );
    terms.knock_in_observation = KnockInObservation::AtExpiry;
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);

    let engine = FiniteDifferenceAutocallableEngine::default();
    let note = PhoenixOption::new(terms).unwrap();
    let result = engine
        .price_with_greeks(&note, &market(90.0, date(2, 3)), GreeksRequest::all())
        .unwrap();
    for greek in [Greek::Delta, Greek::Gamma, Greek::Speed, Greek::Theta] {
        assert!(result.get(greek).is_none(), "{greek:?}");
    }
    assert!(result.get(Greek::Vega).is_some());
    assert!(result.get(Greek::Rho).is_some());
    let curve = RateTermStructure::new(start, vec![end], vec![0.99]).unwrap();
    let model = BlackScholesMertonParameters::new(curve, 0.01, 0.2).unwrap();
    let ctx = PricingContext::new(model, 100.0, start).unwrap();
    let fixed = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.0,
        start,
        end,
        SnowballObservation::from_columns(&[end], &[110.0], &[0.0]).unwrap(),
        TradingCalendar::weekdays(),
    ))
    .unwrap();
    let result = engine
        .price_with_greeks(&fixed, &ctx, GreeksRequest::all())
        .unwrap();
    assert!((result.price() - 0.99).abs() < 1e-14);
    assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
    assert!(matches!(
        implied_volatility(
            &engine,
            &fixed,
            &ctx,
            result.price(),
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
}

#[test]
fn binary_domains_use_actual_levels_in_small_price_units() {
    let start = date(1, 1);
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let mut reference: Option<f64> = None;
    for level in [100.0, 1e-6, 1e-9] {
        let note = BinarySnowballOption::new(BinarySnowballTerms::new(
            0.0,
            start,
            end,
            SnowballObservation::from_columns(&[end], &[level], &[0.1]).unwrap(),
            TradingCalendar::weekdays(),
        ))
        .unwrap();
        let ctx = market(level, start);
        let price = FiniteDifferenceAutocallableEngine::default()
            .price(&note, &ctx)
            .unwrap();
        let expected = QuadratureAutocallableEngine::default()
            .price(&note, &ctx)
            .unwrap();
        assert!(
            (price - expected).abs() < 1e-5,
            "level={level}: {price} != {expected}"
        );
        if let Some(value) = reference {
            assert!((price - value).abs() < 1e-10);
        }
        reference = Some(price);
        let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            time_step_count: 2000,
            asset_upper_boundary: Some(4.0 * level),
            ..Default::default()
        })
        .unwrap();
        assert!((engine.price(&note, &ctx).unwrap() - expected).abs() < 1e-5);
    }
}

#[test]
fn native_spot_greeks_do_not_require_a_feasible_scalar_bump() {
    let start = date(1, 1);
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let ctx = market(100.0, start);
    let engine = FiniteDifferenceAutocallableEngine::default();
    for coupon in [0.0, 0.1] {
        let note = BinarySnowballOption::new(BinarySnowballTerms::new(
            0.0,
            start,
            end,
            SnowballObservation::from_columns(&[end], &[100.0], &[coupon]).unwrap(),
            TradingCalendar::weekdays(),
        ))
        .unwrap();
        let request = GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Speed]);
        let reference = engine.price_with_greeks(&note, &ctx, request).unwrap();
        for shift in [200.0, 1e-300] {
            let actual = kiyosi::numerical_greeks(
                &engine,
                &note,
                &ctx,
                request,
                NumericalShiftSettings {
                    spot_shift: Some(shift),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(reference.get(Greek::Delta).is_some());
            assert!(actual.get(Greek::Delta).is_none());
            assert!(reference.get(Greek::Gamma).is_some());
            assert!(actual.get(Greek::Gamma).is_none());
            assert!(actual.get(Greek::Speed).is_none());
        }
    }
}

#[test]
fn explicit_uniform_log_grid_checks_stencil_stability() {
    let start = date(1, 1);
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let note = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.0,
        start,
        end,
        SnowballObservation::from_columns(&[date(2, 3), end], &[100.0; 2], &[0.1; 2]).unwrap(),
        TradingCalendar::weekdays(),
    ))
    .unwrap();
    let ctx = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.3).unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let settings = FiniteDifferenceSettings {
        asset_step_count: 40,
        time_step_count: 10,
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        asset_upper_boundary: Some(400.0),
    };
    let engine = FiniteDifferenceAutocallableEngine::new(settings).unwrap();
    assert!(matches!(
        engine.price(&note, &ctx).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let stable = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        asset_step_count: 11,
        ..settings
    })
    .unwrap();
    assert!(stable.price(&note, &ctx).unwrap() > 0.0);
}

#[test]
fn flat_bsm_market_tangents_match_autocallable_price_bumps() -> Result<()> {
    let context = market(100.0, date(1, 1));
    let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        asset_step_count: 800,
        time_step_count: 1200,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let measures = [Greek::Rho, Greek::DividendRho, Greek::Vega];
    let request = GreeksRequest::new(measures);
    let modes = [
        KnockInObservation::AtExpiry,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: date(1, 1).time_of_day(),
        },
    ];
    for mode in modes {
        let (terms, _, _) = autocallable_support::multi_event_terms(mode);
        let note = SnowballOption::new(terms)?;
        let actual = engine.price_with_greeks(&note, &context, request)?;
        let bumped = engine.price_with_greeks_with_settings(
            &note,
            &context,
            request,
            NumericalShiftSettings {
                rate_shift: 0.0002,
                volatility_shift: Some(0.0002),
                ..Default::default()
            },
        )?;
        assert_eq!(actual.price(), engine.price(&note, &context)?);
        for greek in measures {
            let actual = actual.require(greek)?;
            let expected = bumped.require(greek)?;
            assert!(
                (actual - expected).abs() < 0.0002,
                "{greek:?}: {actual} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn nearby_autocall_levels_preserve_price_delta_and_gamma() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    let context = market(100.0, start);
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let value = |barrier| {
        let note = BinarySnowballOption::new(BinarySnowballTerms::new(
            0.02,
            start,
            end,
            SnowballObservation::from_columns(&[date(7, 1), end], &[100.0, barrier], &[0.08; 2])?,
            TradingCalendar::weekdays(),
        ))?;
        engine.price_with_greeks(&note, &context, request)
    };

    let reference = value(100.0)?;
    for barrier in [next_up(100.0), 100.0 + 1e-12, 100.0 + 1e-8, 100.0 + 1e-4] {
        let actual = value(barrier)?;
        assert!(actual.price() <= 1.08 * (-0.04_f64).exp());
        assert!(
            (actual.price() - reference.price()).abs() < 1e-7,
            "{barrier}"
        );
        for greek in [Greek::Delta, Greek::Gamma] {
            assert!(
                (actual.require(greek)? - reference.require(greek)?).abs() < 1e-7,
                "{barrier} {greek:?}"
            );
        }
    }
    Ok(())
}

// Price levels in these tests are positive and finite.
fn next_up(value: f64) -> f64 {
    f64::from_bits(value.to_bits() + 1)
}

fn terminal_binary(start: Timestamp, end: Timestamp, barrier: f64) -> Result<BinarySnowballOption> {
    BinarySnowballOption::new(BinarySnowballTerms::new(
        0.0,
        start,
        end,
        vec![SnowballObservation::new(end, barrier, 0.1)?],
        TradingCalendar::weekdays(),
    ))
}

#[test]
fn near_expiry_binary_greeks_match_the_digital_coupon() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.1, start, end)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);

    for volatility in [0.01, 0.2] {
        let model = BlackScholesMertonParameters::new(0.04, 0.01, volatility)?;
        for seconds in [1, 60, 600, 3600] {
            let valuation = end.add_micros(-seconds * 1_000_000)?;
            let time = valuation.years_until(end);
            for spot in [100.0, 100.0 + 50.0 * volatility * time.sqrt()] {
                let context = PricingContext::new(model.clone(), spot, valuation)?;
                let actual = engine.price_with_greeks(&note, &context, request)?;
                let expected =
                    AnalyticDigitalEngine.price_with_greeks(&digital, &context, request)?;
                let price = (-0.04 * time).exp() + expected.price();
                assert!(
                    (actual.price() - price).abs() < 1e-5,
                    "{seconds} {volatility} {spot}"
                );
                for (greek, absolute) in [(Greek::Delta, 1e-6), (Greek::Gamma, 1e-7)] {
                    let reference = expected.require(greek)?;
                    assert!(
                        (actual.require(greek)? - reference).abs()
                            < absolute + 0.005 * reference.abs(),
                        "{seconds} {volatility} {spot} {greek:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn coarse_binary_grids_preserve_flat_payoff_bounds_and_greeks() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let model = BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?;
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);

    for seconds in [1, 3600] {
        let context =
            PricingContext::new(model.clone(), 350.0, end.add_micros(-seconds * 1_000_000)?)?;
        for asset_step_count in [3, 4, 5, 10, 20, 40] {
            let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
                asset_step_count,
                time_step_count: 2000,
                ..Default::default()
            })?;
            let result = engine.price_with_greeks(&note, &context, request)?;
            assert!((1.0 - 1e-10..=1.1 + 1e-10).contains(&result.price()));
            assert!((result.price() - 1.1).abs() < 1e-6);
            assert_eq!(engine.price(&note, &context)?, result.price());
            for greek in [Greek::Delta, Greek::Gamma] {
                assert!(
                    result.require(greek)?.abs() < 1e-8,
                    "{seconds} {asset_step_count} {greek:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn binary_coupon_resolves_space_time_domain_and_barrier_placement() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.01, 0.2)?,
        100.0,
        start,
    )?;
    let error = |asset_step_count, time_step_count, upper, barrier| -> Result<f64> {
        let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            asset_step_count,
            time_step_count,
            asset_upper_boundary: Some(upper),
            ..Default::default()
        })?;
        let note = terminal_binary(start, end, barrier)?;
        let digital = DigitalOption::cash_or_nothing(OptionType::Call, barrier, 0.1, start, end)?;
        let expected = (-0.05_f64).exp() + AnalyticDigitalEngine.price(&digital, &context)?;
        Ok((engine.price(&note, &context)? - expected).abs())
    };

    let coarse = error(200, 2000, 400.0, 100.0)?;
    for assets in [400, 800, 1600] {
        assert!(
            error(assets, 2000, 400.0, 100.0)? < coarse + 1e-7,
            "{assets}"
        );
    }
    for times in [100, 400, 1600, 2000] {
        assert!(error(1600, times, 400.0, 100.0)? < 1e-5, "{times}");
    }
    for upper in [500.0, 700.0, 900.0] {
        assert!(error(1600, 2000, upper, 100.0)? < 1e-5, "{upper}");
    }
    for barrier in [99.75, 99.875, 100.0, 100.125, 100.25] {
        assert!(error(800, 2000, 400.0, barrier)? < 1e-5, "{barrier}");
    }
    Ok(())
}

#[test]
fn current_phoenix_projection_preserves_exact_event_thresholds() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let mut terms = PhoenixTerms::new(
        0.08,
        100.0,
        80.0,
        100.0,
        60.0,
        start,
        end,
        vec![KnockOutObservation::new(end, 100.0)?],
        vec![CouponObservation::new(end, 100.0)?],
        KnockInObservation::EveryTradingDay {
            observation_clock_time: end.time_of_day(),
        },
        TradingCalendar::weekdays(),
    );
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);
    let note = PhoenixOption::new(terms)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);

    let below_knock_in = f64::from_bits(80.0_f64.to_bits() - 1);
    for (spot, expected) in [
        (100.0, 1.08),
        (f64::from_bits(100.0_f64.to_bits() - 1), 1.0),
        (80.0, 1.0),
        (below_knock_in, below_knock_in / 100.0),
        (next_up(100.0), 1.08),
    ] {
        let result = engine.price_with_greeks(&note, &market(spot, end), request)?;
        assert_eq!(result.price(), expected, "{spot}");
        assert_eq!(result.get(Greek::Delta), None);
        assert_eq!(result.get(Greek::Gamma), None);
    }
    Ok(())
}

#[test]
fn autocallable_restarts_preserve_cash_carry_in_every_scheme() -> Result<()> {
    let start = Date::new(2024, 1, 1)?.start_of_day();
    let end = date(1, 1);
    let carry = |payment| {
        let time = start.years_until(payment);
        (0.04 * time).exp_m1() / time
    };
    let observations = [(4, 1), (7, 1), (10, 1)]
        .into_iter()
        .map(|(month, day)| Date::new(2024, month, day).map(Date::start_of_day))
        .chain([Ok(end)])
        .map(|time| time.and_then(|time| SnowballObservation::new(time, 110.0, carry(time))))
        .collect::<Result<_>>()?;
    let mut terms = TernarySnowballTerms::new(
        carry(end),
        carry(end),
        75.0,
        start,
        end,
        observations,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: end.time_of_day(),
        },
        TradingCalendar::weekdays(),
    );
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);
    let note = TernarySnowballOption::new(terms)?;
    let context = market(100.25, start);
    for scheme in [
        FiniteDifferenceScheme::CrankNicolson,
        FiniteDifferenceScheme::Rannacher,
        FiniteDifferenceScheme::ImplicitEuler,
        FiniteDifferenceScheme::ExplicitEuler,
    ] {
        let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            asset_step_count: 80,
            time_step_count: 2000,
            asset_upper_boundary: Some(400.0),
            scheme,
        })?;
        let result = engine.price_with_greeks(
            &note,
            &context,
            GreeksRequest::new([Greek::Delta, Greek::Gamma]),
        )?;
        assert!((result.price() - 1.0).abs() < 1e-5, "{scheme:?}");
        assert!(result.require(Greek::Delta)?.abs() < 1e-6, "{scheme:?}");
        assert!(result.require(Greek::Gamma)?.abs() < 1e-7, "{scheme:?}");
        assert_eq!(engine.price(&note, &context)?, result.price());
    }
    Ok(())
}

#[test]
fn standard_snowball_gamma_is_smooth_between_observation_levels() -> Result<()> {
    let start = date(1, 2).add_micros(15 * 3_600_000_000)?;
    let end = start.add_days(368)?;
    let calendar = TradingCalendar::sse();
    let clock = start.time_of_day();
    let schedule = ObservationSchedule::monthly(start, end, 1, &calendar, clock)?;
    let mut terms = SnowballPresetTerms::new(
        0.12,
        100.0,
        80.0,
        103.0,
        start,
        end,
        schedule.times().to_vec(),
        Some(clock),
    );
    terms.calendar = calendar.clone();
    let note = terms.expand(SnowballPreset::Standard)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.02,
        0.0,
        0.2,
        VarianceTimeConvention::Business(calendar),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let request = GreeksRequest::new([Greek::Gamma]);
    for (steps, upper) in [(800, 145.0), (1600, 200.0)] {
        let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
            asset_step_count: steps,
            time_step_count: 3200,
            ..Default::default()
        })?;
        let solution = engine.solve(&note, &context, 55.0..=upper)?;
        let at_barrier = solution.price_with_greeks(80.0, request, None)?;
        assert_eq!(at_barrier.status(Greek::Gamma), GreekStatus::Undefined);
        let gamma = |spot| {
            solution
                .price_with_greeks(spot, request, None)?
                .require(Greek::Gamma)
        };
        // Independent four-point Gauss-Legendre integration on log-spot panels
        // of width <= 0.004 split at 80, 100 and 103, differentiating the first
        // transition density. The reference second differences are below 2e-8.
        for (spot, expected, tolerance) in [
            (88.83, -0.000_529_507_5, 1e-6),
            (89.44, -0.000_541_315_2, 1e-6),
            (90.05, -0.000_551_343_4, 1e-6),
            (101.45, -0.000_478_352_5, 2e-7),
            (101.49, -0.000_477_138_8, 2e-7),
            (101.52, -0.000_476_223_4, 2e-7),
        ] {
            let actual = gamma(spot)?;
            assert!(
                (actual - expected).abs() < tolerance,
                "{steps} steps at {spot}: {actual} vs {expected}"
            );
            let change = gamma(spot - 0.05)? - 2.0 * actual + gamma(spot + 0.05)?;
            assert!(change.abs() < 2e-7, "{steps} steps at {spot}: {change}");
        }
    }
    Ok(())
}

#[test]
fn snowball_spot_greeks_resolve_off_grid_price_maximum() -> Result<()> {
    let start = date(10, 23);
    let end = start.add_days(365)?;
    let calendar = TradingCalendar::sse();
    let clock = start.time_of_day();
    let mut times = ObservationSchedule::monthly(start, end, 1, &calendar, clock)?
        .times()
        .to_vec();
    if times.last() != Some(&end) {
        times.push(end);
    }
    let observations = times
        .into_iter()
        .map(|time| SnowballObservation::new(time, 103.0, 0.2))
        .collect::<Result<_>>()?;
    let mut terms = SnowballTerms::new(
        0.2,
        100.0,
        80.0,
        100.0,
        0.0,
        start,
        end,
        observations,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: clock,
        },
        calendar,
    );
    terms.barrier_state = Some(AutocallableBarrierState::NoEvent);
    let note = SnowballOption::new(terms)?;
    let model = BlackScholesMertonParameters::new(0.02, 0.0, 0.2)?;
    let context = |spot| PricingContext::new(model.clone(), spot, start);
    let engine = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        asset_step_count: 1600,
        time_step_count: 1600,
        asset_upper_boundary: Some(300.0),
        ..Default::default()
    })?;
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let bump: f64 = 0.005;
    // Dealer-normalized gamma references from an independent quadrature solve.
    for (spot, expected, tolerance) in [
        (82.0, 2.616_333_62, 0.03),
        (107.49, 0.938_132_53, 0.01),
        (107.50, 0.938_132_53, 0.01),
        (107.51, 0.938_132_53, 0.01),
    ] {
        let actual = engine.price_with_greeks(&note, &context(spot)?, request)?;
        let high = engine.price(&note, &context(spot + bump)?)?;
        let low = engine.price(&note, &context(spot - bump)?)?;
        let delta = (high - low) / (2.0 * bump);
        let gamma = (high - 2.0 * actual.price() + low) / bump.powi(2);
        assert!(
            (actual.require(Greek::Delta)? - delta).abs() < 1e-7,
            "{spot}"
        );
        assert!(
            (actual.require(Greek::Gamma)? - gamma).abs() < 2e-7,
            "{spot}"
        );
        assert!(
            (-10_000.0 * actual.require(Greek::Gamma)? - expected).abs() < tolerance,
            "{spot}"
        );
    }
    Ok(())
}

#[test]
fn terminal_binary_recovers_coupon_when_one_day_diffusion_is_narrow() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.1, start, end)?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    for (sigma, spot) in [(1e-5, 99.99995), (1e-4, 100.0005)] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, sigma)?,
            spot,
            end.add_days(-1)?,
        )?;
        let expected = 1.0 + AnalyticDigitalEngine.price(&digital, &context)?;
        let saved = engine.solve(&note, &context, 95.0..=105.0)?;
        for price in [engine.price(&note, &context)?, saved.price(spot)?] {
            assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
        }
        let quote = implied_snowball_coupon(
            &engine,
            &note,
            &context,
            expected,
            CouponQuoteConvention::PreserveMaturityCoupon,
            Default::default(),
        )?;
        assert!(
            (quote.first_observation_coupon - 0.1).abs() < 1e-7,
            "{quote:?}"
        );
    }
    Ok(())
}

#[test]
fn narrow_terminal_binary_retains_the_quoted_forward_gap() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let note = terminal_binary(start, end, 100.0)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 0.1, start, end)?;
    let rate = RateTermStructure::new(start, vec![end], vec![0.99])?;
    let market = PricingContext::new(
        BlackScholesMertonParameters::new(rate, 0.0, 1e-17)?,
        99.0,
        start,
    )?;
    let engine = FiniteDifferenceAutocallableEngine::default();
    let expected = 0.99 + AnalyticDigitalEngine.price(&digital, &market)?;
    let solution = engine.solve(&note, &market, 98.0..=100.0)?;
    for actual in [engine.price(&note, &market)?, solution.price(99.0)?] {
        assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
    }
    Ok(())
}
