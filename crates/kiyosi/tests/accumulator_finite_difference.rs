#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use kiyosi::engines::{
    FiniteDifferenceEngine, FiniteDifferenceScheme, FiniteDifferenceSettings, QuadratureSettings,
};
use kiyosi::*;
use schedule_fixture::schedule as fixture_schedule;

fn day(month: u32, date: u32) -> Timestamp {
    Date::new(2025, month, date).unwrap().start_of_day()
}
fn option(end: Timestamp) -> Accumulator {
    Accumulator::new(AccumulatorTerms {
        knock_out_settled: Some(false),
        accumulated_quantity: Some(3.0),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, day(1, 1), end, (end).time_of_day())
    })
    .unwrap()
}
fn market(spot: f64, at: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        spot,
        at,
    )
    .unwrap()
}

#[test]
fn disabled_knock_out_level_does_not_change_accumulator_grids() -> Result<()> {
    let start = day(1, 1);
    let context = market(100.0, start);
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_step_count: 400,
        ..Default::default()
    })?;
    let option = Accumulator::new(AccumulatorTerms {
        option_type: OptionType::Put,
        knock_out_observation_schedule: Some(fixture_schedule(vec![], None)),
        ..AccumulatorTerms::new(
            100.0,
            80.0,
            1.0,
            2.0,
            start,
            day(2, 1),
            TimeOfDay::new(15, 0, 0, 0)?,
        )
    })?;
    let expected = QuadratureAccumulatorEngine::default().price(&option, &context)?;
    let prices = |contract: &Accumulator| -> Result<_> {
        Ok([
            engine.price(contract, &context)?,
            FiniteDifferenceAccumulatorEngine::default()
                .solve(contract, &context, 99.0..=101.0)?
                .price(100.0)?,
        ])
    };
    let baseline = prices(&option)?;
    for price in baseline {
        assert!((price - expected).abs() < 0.01, "{price} vs {expected}");
    }
    for level in [1e-7, 1e8] {
        let changed = option.replace(AccumulatorChanges {
            knock_out_level: Some(level),
            ..Default::default()
        })?;
        assert_eq!(
            prices(&changed)?.map(f64::to_bits),
            baseline.map(f64::to_bits)
        );
    }
    Ok(())
}

#[test]
fn drift_dominated_grid_resolves_the_accumulator_knock_out_fixing() -> Result<()> {
    let start = day(1, 1);
    let expiry = start.add_days(30)?;
    let option = Accumulator::new(AccumulatorTerms {
        calendar: Some(TradingCalendar::all_days()),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, start, expiry, start.time_of_day())
    })?;
    let rate = 0.11;
    let dividend = -0.03;
    let spot = 109.8;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, 1e-6)?,
        spot,
        start,
    )?;
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let saved = engine.solve(&option, &context, 109.77..=109.81)?;
    for (spot, fixing_day) in [(109.78, 6.0), (spot, 5.0)] {
        let time = fixing_day / 365.0;
        let expected =
            fixing_day * (spot * ((rate - dividend) * time).exp() - 100.0) * (-rate * time).exp();
        let at_spot = context.replace(PricingContextChanges {
            spot_price: Some(spot),
            ..Default::default()
        })?;
        for price in [engine.price(&option, &at_spot)?, saved.price(spot)?] {
            assert!(
                (price - expected).abs() < 1e-5,
                "{spot}: {price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn accumulator_calendar_queries_scale_with_observations() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let start = day(1, 6);
    let end = start.add_days(365)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let calendar = TradingCalendar::new(
        move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        },
        365,
    )?;
    let option = Accumulator::new(AccumulatorTerms {
        calendar: Some(calendar),
        ..AccumulatorTerms::new(100.0, 120.0, 1.0, 2.0, start, end, start.time_of_day())
    })?;
    FiniteDifferenceAccumulatorEngine::default().price(&option, &market(100.0, start))?;
    let count = calls.load(Ordering::Relaxed);
    assert!(count <= 2 * 366 + 8, "made {count} calendar queries");
    Ok(())
}

#[test]
fn deterministic_knock_out_excludes_unreachable_purchases_from_accumulator_delta() -> Result<()> {
    let valuation = day(1, 1).date().at_time(TimeOfDay::new(12, 0, 0, 0)?);
    let first = day(1, 2);
    let expiry = day(1, 3);
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let request = GreeksRequest::new([Greek::Delta]);
    for (direction, barrier, factor, delta) in [
        (OptionType::Call, 100.01, 0.9998, 1.0),
        (OptionType::Put, 99.99, 1.0002, -1.0),
        (OptionType::Call, 99.99, 1.0, 1.0),
    ] {
        let option = Accumulator::new(AccumulatorTerms {
            option_type: direction,
            accumulated_quantity: Some(1.0),
            knock_out_settled: Some(false),
            ..AccumulatorTerms::new(
                100.0,
                barrier,
                1.0,
                2.0,
                day(1, 1),
                expiry,
                first.time_of_day(),
            )
        })?;
        // The forward hits the barrier at the first fixing and equals the strike at expiry.
        let curve = RateTermStructure::new(valuation, vec![first, expiry], vec![factor, 1.0])?;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(curve, 0.0, 0.0)?,
            100.0,
            valuation,
        )?;
        let saved = engine.solve(&option, &context, 99.0..=101.0)?;
        for result in [
            engine.price_with_greeks_with_settings(
                &option,
                &context,
                request,
                NumericalShiftSettings {
                    spot_shift: Some(0.001),
                    ..Default::default()
                },
            )?,
            saved.price_with_greeks(100.0, request, Some(0.001))?,
        ] {
            assert!((result.require(Greek::Delta)? - delta).abs() < 1e-9);
        }
    }
    Ok(())
}

#[test]
fn weekend_accumulator_knock_out_precedes_stochastic_pricing() -> Result<()> {
    let start = Date::new(2026, 11, 14)?.start_of_day();
    let knock_out = start.date().at_time(TimeOfDay::new(15, 0, 0, 0)?);
    let expiry = start
        .add_days(2)?
        .date()
        .at_time(TimeOfDay::new(12, 0, 0, 0)?);
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(fixture_schedule(
            vec![knock_out],
            Some(&TradingCalendar::all_days()),
        )),
        ..AccumulatorTerms::new(
            100.0,
            105.0,
            1.0,
            1.0,
            start,
            expiry,
            TimeOfDay::new(10, 0, 0, 0)?,
        )
    })?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 105.0, start)?;
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let saved = engine.solve(&option, &context, 104.0..=106.0)?;
    for (spot, expected, tolerance) in [
        (104.99, 14.97, 1e-6),
        (105.0, 5.0, 1e-12),
        (105.01, 5.01, 1e-12),
    ] {
        let market = context.replace(PricingContextChanges {
            spot_price: Some(spot),
            ..Default::default()
        })?;
        assert!(
            (engine.price(&option, &market)? - expected).abs() < tolerance,
            "scalar spot {spot}"
        );
        assert!(
            (saved.price(spot)? - expected).abs() < tolerance,
            "saved spot {spot}"
        );
    }
    let greeks = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    for result in [
        engine.price_with_greeks(&option, &context, greeks)?,
        saved.price_with_greeks(105.0, greeks, None)?,
    ] {
        assert_eq!(result.status(Greek::Delta), GreekStatus::Undefined);
        assert_eq!(result.status(Greek::Gamma), GreekStatus::Undefined);
    }
    let settled = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(1.0),
        ..Default::default()
    })?
    .solve(&option, &context, 105.0..=106.0)?;
    assert_eq!(settled.price_many(&[105.0, 106.0])?, vec![5.0, 6.0]);
    Ok(())
}

#[test]
fn accumulator_work_limit_counts_both_rollback_layers() -> Result<()> {
    let start = day(1, 1);
    let end = start.add_days(365)?;
    let option = Accumulator::new(AccumulatorTerms::new(
        100.0,
        120.0,
        1.0,
        2.0,
        start,
        end,
        start.time_of_day(),
    ))?;
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_step_count: 16_000,
        time_step_count: 50_000,
        // Explicit Euler also fails stability checks quickly if the work guard is missing.
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        ..Default::default()
    })?;
    assert!(matches!(
        engine.price(&option, &market(100.0, start)),
        Err(Error::InvalidInput(message)) if message.contains("rollback")
    ));
    Ok(())
}

fn terminal_reference(option: &Accumulator, context: &PricingContext) -> f64 {
    let below = |level| {
        let cash = DigitalOption::cash_or_nothing(
            OptionType::Put,
            level,
            option.strike(),
            option.effective_time(),
            option.expiry_time(),
        )
        .unwrap();
        let asset = DigitalOption::asset_or_nothing(
            OptionType::Put,
            level,
            option.effective_time(),
            option.expiry_time(),
        )
        .unwrap();
        AnalyticDigitalEngine.price(&asset, context).unwrap()
            - AnalyticDigitalEngine.price(&cash, context).unwrap()
    };
    let model = context.model_parameters().as_bsm().unwrap();
    let end = option.expiry_time();
    let holding = option.accumulated_quantity().unwrap()
        * (context.spot_price()
            * model
                .dividend_curve()
                .factor(context.valuation_time(), end)
                .unwrap()
            - option.strike()
                * model
                    .risk_free_curve()
                    .factor(context.valuation_time(), end)
                    .unwrap());
    holding
        + option.daily_quantity()
            * if option.knock_out_level() > option.strike() {
                below(option.knock_out_level())
                    + (option.acceleration_factor() - 1.0) * below(option.strike())
            } else {
                option.acceleration_factor() * below(option.knock_out_level())
            }
}

#[test]
fn terminal_event_converges_to_independent_digital_portfolio() {
    let valuation = Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap();
    let spot = 100.25;
    let context = market(spot, valuation);
    let base = option(day(1, 6));
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    for knock_out in [99.7, 100.0, 100.3, 109.75, 110.0, 110.25] {
        let option = base
            .replace(AccumulatorChanges {
                knock_out_level: Some(knock_out),
                ..Default::default()
            })
            .unwrap();
        let expected = terminal_reference(&option, &context);
        let bump: f64 = 0.01;
        let low = terminal_reference(&option, &market(spot - bump, valuation));
        let high = terminal_reference(&option, &market(spot + bump, valuation));
        let delta = (high - low) / (2.0 * bump);
        let gamma = (high - 2.0 * expected + low) / bump.powi(2);
        for scheme in [
            FiniteDifferenceScheme::ExplicitEuler,
            FiniteDifferenceScheme::ImplicitEuler,
            FiniteDifferenceScheme::CrankNicolson,
            FiniteDifferenceScheme::Rannacher,
        ] {
            let [coarse, fine] = [200, 1600].map(|asset_step_count| {
                FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
                    asset_step_count,
                    time_step_count: 2000,
                    asset_upper_boundary: Some(440.0),
                    scheme,
                })
                .unwrap()
                .price_with_greeks(&option, &context, request)
                .unwrap()
            });
            let coarse_error = (coarse.price() - expected).abs();
            let fine_error = (fine.price() - expected).abs();
            assert!(
                coarse_error < 0.01 && fine_error < 0.001 && fine_error < coarse_error,
                "{scheme:?} at {knock_out}: {coarse_error} -> {fine_error}"
            );
            assert!((fine.require(Greek::Delta).unwrap() - delta).abs() < 0.002);
            assert!((fine.require(Greek::Gamma).unwrap() - gamma).abs() < 0.002);
        }
    }
}

#[test]
fn trading_midnight_is_observed_once_and_intraday_uses_caller_history() {
    let option = option(day(1, 6));
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_step_count: 3200,
        asset_upper_boundary: Some(440.0),
        ..Default::default()
    })
    .unwrap();
    for (spot, quantity) in [(90.0, 5.0), (100.0, 4.0), (109.0, 4.0)] {
        let context = market(spot, day(1, 3));
        let expected = terminal_reference(
            &option
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(Some(quantity)),
                    ..Default::default()
                })
                .unwrap(),
            &context,
        );
        assert!((engine.price(&option, &context).unwrap() - expected).abs() < 0.001);
    }
    for at in [
        Timestamp::new(day(1, 3).date(), 0, 0, 0, 1).unwrap(),
        Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
        day(1, 4),
    ] {
        let context = market(90.0, at);
        assert!(
            (engine.price(&option, &context).unwrap() - terminal_reference(&option, &context))
                .abs()
                < 0.001
        );
    }
    let calendar = TradingCalendar::custom(
        TradingCalendar::weekdays(),
        vec![day(1, 3).date()],
        vec![],
        None,
    )
    .unwrap();
    let context = market(90.0, day(1, 3));
    let option = option
        .replace(AccumulatorChanges {
            calendar: Some(calendar),
            accumulated_quantity: Some(option.accumulated_quantity()),
            knock_out_settled: Some(option.knock_out_settled()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        (engine.price(&option, &context).unwrap() - terminal_reference(&option, &context)).abs()
            < 0.001
    );
}

#[test]
fn settlement_thresholds_history_replacement_and_expiry_greeks_are_exact() {
    let option = option(day(1, 6));
    let engine = FiniteDifferenceAccumulatorEngine::default();
    for (spot, quantity) in [
        (90.0, 5.0),
        (100.0, 4.0),
        (109.0, 4.0),
        (110.0, 3.0),
        (111.0, 3.0),
        (f64::from_bits(100_f64.to_bits() - 1), 5.0),
        (f64::from_bits(110_f64.to_bits() - 1), 4.0),
    ] {
        let result = engine
            .price_with_greeks(&option, &market(spot, day(1, 6)), GreeksRequest::all())
            .unwrap();
        assert_eq!(result.price(), quantity * (spot - 100.0));
        assert_eq!(result.get(Greek::Theta), None);
        assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
        if (spot - 100.0).abs() <= 0.01 || (spot - 110.0).abs() <= 0.01 {
            assert_eq!(result.get(Greek::Delta), None);
        } else {
            assert!((result.require(Greek::Delta).unwrap() - quantity).abs() < 1e-10);
        }
    }
    assert_eq!(
        engine.price(&option, &market(110.0, day(1, 2))).unwrap(),
        30.0
    );
    for value in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            option
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(Some(value)),
                    ..Default::default()
                })
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    assert_eq!(option.accumulated_quantity().unwrap(), 3.0);
    assert_eq!(
        option
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(0.25)),
                ..Default::default()
            })
            .unwrap()
            .accumulated_quantity()
            .unwrap(),
        0.25
    );
}

#[test]
fn validation_order_domains_and_failures_preserve_engine_and_inputs() {
    let option = option(day(1, 6));
    let engine = FiniteDifferenceAccumulatorEngine::default();
    assert_eq!(engine.settings(), FiniteDifferenceSettings::default());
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
            FiniteDifferenceAccumulatorEngine::new(settings).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for at in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        Timestamp::new(day(1, 6).date(), 0, 0, 0, 1).unwrap(),
    ] {
        assert!(matches!(
            engine.price(&option, &market(100.0, at)).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let clipped = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(110.0),
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        clipped
            .price(&option, &market(100.0, day(1, 2)))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(
        clipped.price(&option, &market(110.0, day(1, 2))).unwrap(),
        30.0
    );
    let explicit = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        scheme: FiniteDifferenceScheme::ExplicitEuler,
        time_step_count: 1,
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        explicit
            .price(&option, &market(100.0, day(1, 2)))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        engine
            .price(
                &option
                    .replace(AccumulatorChanges {
                        accumulated_quantity: Some(Some(f64::MAX)),
                        ..Default::default()
                    })
                    .unwrap(),
                &market(111.0, day(1, 6))
            )
            .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    assert_eq!(
        engine.price(&option, &market(110.0, day(1, 6))).unwrap(),
        30.0
    );
}

#[test]
fn daily_layers_converge_to_quadrature_and_quantity_is_affine() {
    let option = option(day(4, 1));
    let context = market(
        100.25,
        Timestamp::new(day(1, 1).date(), 12, 0, 0, 0).unwrap(),
    );
    let reference_engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        ..Default::default()
    })
    .unwrap();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    // At most two units are purchased on each of the 64 remaining weekdays.
    let exposure = option.strike() * (3.0 + 64.0 * 2.0);
    let engine = |asset_step_count, time_step_count, scheme| {
        FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
            asset_step_count,
            time_step_count,
            asset_upper_boundary: Some(440.0),
            scheme,
        })
        .unwrap()
    };
    for knock_out in [109.75, 110.0, 110.25] {
        let option = option
            .replace(AccumulatorChanges {
                knock_out_level: Some(knock_out),
                ..Default::default()
            })
            .unwrap();
        let reference = reference_engine
            .price_with_greeks(&option, &context, request)
            .unwrap();
        for scheme in [
            FiniteDifferenceScheme::ExplicitEuler,
            FiniteDifferenceScheme::ImplicitEuler,
        ] {
            let price = engine(400, 2000, scheme).price(&option, &context).unwrap();
            assert!((price - reference.price()).abs() / exposure < 1e-4);
        }
        let [coarse, fine] = [800, 3200].map(|nodes| {
            engine(nodes, 2000, FiniteDifferenceScheme::Rannacher)
                .price_with_greeks(&option, &context, request)
                .unwrap()
        });
        let coarse_error = (coarse.price() - reference.price()).abs() / exposure;
        let fine_error = (fine.price() - reference.price()).abs() / exposure;
        assert!(
            coarse_error < 2e-5 && fine_error < 1e-6 && fine_error < coarse_error,
            "knock-out {knock_out}: {coarse_error} -> {fine_error}"
        );
        for greek in [Greek::Delta, Greek::Gamma] {
            let expected = reference.require(greek).unwrap();
            let coarse_error = (coarse.require(greek).unwrap() - expected).abs();
            let fine_error = (fine.require(greek).unwrap() - expected).abs();
            assert!(
                fine_error < 0.01 && fine_error < coarse_error,
                "knock-out {knock_out}, {greek:?}: {coarse_error} -> {fine_error}"
            );
        }
        let short = engine(1600, 200, FiniteDifferenceScheme::Rannacher)
            .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Gamma]))
            .unwrap();
        assert!(
            (short.require(Greek::Gamma).unwrap() - reference.require(Greek::Gamma).unwrap()).abs()
                < 0.15
        );
    }
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let prices = [0.0, 3.0, 6.0].map(|q| {
        engine
            .price(
                &option
                    .replace(AccumulatorChanges {
                        accumulated_quantity: Some(Some(q)),
                        ..Default::default()
                    })
                    .unwrap(),
                &context,
            )
            .unwrap()
    });
    assert!((prices[2] - 2.0 * prices[1] + prices[0]).abs() < 1e-10);
    std::thread::scope(|scope| {
        let task = scope.spawn(|| engine.price(&option, &context).unwrap());
        assert_eq!(task.join().unwrap(), prices[1]);
    });
}

#[test]
fn spline_and_mixed_greeks_match_independent_public_repricing() {
    let option = option(day(2, 3));
    let context = market(
        100.25,
        Timestamp::new(day(1, 4).date(), 12, 0, 0, 0).unwrap(),
    );
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(440.0),
        ..Default::default()
    })
    .unwrap();
    let result = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.price(), engine.price(&option, &context).unwrap());
    let scalar = numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::new([
            Greek::Delta,
            Greek::Gamma,
            Greek::Vega,
            Greek::Rho,
            Greek::Theta,
        ]),
        NumericalShiftSettings {
            spot_shift: Some(0.002),
            ..Default::default()
        },
    )
    .unwrap();
    for greek in [
        Greek::Delta,
        Greek::Gamma,
        Greek::Vega,
        Greek::Rho,
        Greek::Theta,
    ] {
        assert!(
            (result.require(greek).unwrap() - scalar.require(greek).unwrap()).abs() < 1e-6,
            "{greek:?}: native={:?} scalar={:?}",
            result.get(greek),
            scalar.get(greek)
        );
    }
    for greek in Greek::ALL {
        let single = engine
            .price_with_greeks(&option, &context, GreeksRequest::new([greek]))
            .unwrap();
        assert_eq!(single.get(greek), result.get(greek));
    }
    for (greek, dependency, bump, scale) in [
        (Greek::Speed, Greek::Gamma, 0.01, 1.0),
        (Greek::Vanna, Greek::Delta, 0.0001, 1.0),
        (Greek::Zomma, Greek::Gamma, 0.0001, 1.0),
    ] {
        let center = if greek == Greek::Speed {
            context.spot_price()
        } else {
            0.2
        };
        let bump = center + bump - center;
        let values = [1.0, -1.0].map(|sign| {
            let shifted = if greek == Greek::Speed {
                context
                    .replace(PricingContextChanges {
                        spot_price: Some(center + sign * bump),
                        ..Default::default()
                    })
                    .unwrap()
            } else {
                context
                    .replace(PricingContextChanges {
                        model_parameters: Some(
                            context
                                .model_parameters()
                                .as_bsm()
                                .unwrap()
                                .replace(BlackScholesMertonParameterChanges {
                                    volatility: Some(center + sign * bump),
                                    ..Default::default()
                                })
                                .unwrap()
                                .into(),
                        ),
                        ..Default::default()
                    })
                    .unwrap()
            };
            engine
                .price_with_greeks(&option, &shifted, GreeksRequest::new([dependency]))
                .unwrap()
                .require(dependency)
                .unwrap()
        });
        assert!(
            (result.require(greek).unwrap() - (values[0] - values[1]) / (2.0 * bump * scale)).abs()
                < 1e-10,
            "{greek:?}"
        );
    }
    let boundary = engine
        .price_with_greeks(&option, &market(100.0, day(1, 2)), GreeksRequest::all())
        .unwrap();
    for greek in [
        Greek::Delta,
        Greek::Gamma,
        Greek::Speed,
        Greek::Vanna,
        Greek::Zomma,
        Greek::Theta,
        Greek::Charm,
        Greek::Color,
    ] {
        assert!(boundary.get(greek).is_none(), "{greek:?}");
    }
    assert!(boundary.get(Greek::Vega).is_some() && boundary.get(Greek::Rho).is_some());
}

#[test]
fn deterministic_fixed_holdings_skip_inactive_daily_observations() -> Result<()> {
    let start = day(1, 6);
    let valuation = day(1, 7);
    let expiry = day(1, 10);
    let clock = TimeOfDay::new(12, 0, 0, 0)?;
    let inactive_fixing = day(1, 8).date().at_time(clock);
    let risk = RateTermStructure::new(valuation, vec![inactive_fixing, expiry], vec![1e-300, 1.0])?;
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(ObservationSchedule::new(
            vec![],
            start,
            expiry,
            &TradingCalendar::weekdays(),
        )?),
        accumulated_quantity: Some(10.0),
        ..AccumulatorTerms::new(50.0, 1e30, 0.0, 1.0, start, expiry, clock)
    })?;
    let spot = 1e20;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, 0.0, 0.0)?,
        spot,
        valuation,
    )?;
    let price = FiniteDifferenceAccumulatorEngine::default().price(&option, &context)?;
    assert!((price / (10.0 * (spot - 50.0)) - 1.0).abs() < 1e-14);
    Ok(())
}

#[test]
fn node_curves_price_fixed_holdings_and_only_future_cashflows_require_coverage() {
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let risk = RateTermStructure::new(day(1, 1), vec![day(7, 1), end], vec![0.97, 0.94]).unwrap();
    let dividend =
        RateTermStructure::new(day(1, 1), vec![day(7, 1), end], vec![0.99, 0.98]).unwrap();
    let model = BlackScholesMertonParameters::new(risk, dividend, 0.2).unwrap();
    let context = PricingContext::new(model, 100.0, day(1, 1)).unwrap();
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_settled: Some(false),
        daily_quantity: 0.0,
        accumulated_quantity: Some(2.0),
        ..AccumulatorTerms::new(
            100.0,
            399.0,
            0.0,
            1.0,
            Date::new(2024, 12, 31).unwrap().start_of_day(),
            end,
            (end).time_of_day(),
        )
    })
    .unwrap();
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        time_step_count: 800,
        ..Default::default()
    })
    .unwrap();
    assert!((engine.price(&option, &context).unwrap() - 8.0).abs() < 0.002);
    let short = RateTermStructure::new(day(1, 1), vec![day(2, 3)], vec![0.99]).unwrap();
    let context = context
        .replace(PricingContextChanges {
            model_parameters: Some(
                context
                    .model_parameters()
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
        engine.price(&option, &context).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(
        engine
            .price(
                &option,
                &context
                    .replace(PricingContextChanges {
                        spot_price: Some(399.0),
                        ..Default::default()
                    })
                    .unwrap()
            )
            .unwrap(),
        598.0
    );
}

#[test]
fn speed_propagates_nonfinite_shifted_prices_without_changing_inputs() {
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_settled: Some(false),
        accumulated_quantity: Some(f64::MAX),
        ..AccumulatorTerms::new(
            100.0,
            110.0,
            0.0,
            2.0,
            day(1, 1),
            day(1, 6),
            (day(1, 6)).time_of_day(),
        )
    })
    .unwrap();
    let context = market(
        100.0,
        Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
    );
    let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(440.0),
        ..Default::default()
    })
    .unwrap();
    let quote = engine.price(&option, &context).unwrap();
    for spot in [98.0, 102.0] {
        let shifted = context
            .replace(PricingContextChanges {
                spot_price: Some(spot),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&option, &shifted).unwrap_err(),
            Error::ComputationFailure(_)
        ));
    }
    assert!(matches!(
        kiyosi::numerical_greeks(
            &engine,
            &option,
            &context,
            GreeksRequest::new([Greek::Speed]),
            NumericalShiftSettings {
                spot_shift: Some(2.0),
                ..Default::default()
            }
        )
        .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    assert_eq!(engine.price(&option, &context).unwrap(), quote);
    assert_eq!(option.accumulated_quantity().unwrap(), f64::MAX);
    assert_eq!(context.spot_price(), 100.0);
}

#[test]
fn implied_volatility_recovers_quotes_and_preserves_solver_failures_and_identifiability() {
    let option = option(day(1, 6));
    let context = market(
        100.25,
        Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
    );
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let quote = engine.price(&option, &context).unwrap();
    let controls = ImpliedVolatilitySettings::new(0.15, 0.25);
    assert!(
        (implied_volatility(&engine, &option, &context, quote, controls).unwrap() - 0.2).abs()
            < 1e-6
    );
    assert!(matches!(
        implied_volatility(&engine, &option, &context, 1e10, controls).unwrap_err(),
        Error::RootNotBracketed(_)
    ));
    assert!(matches!(
        implied_volatility(&engine, &option, &context, f64::NAN, controls).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &context,
            quote,
            ImpliedVolatilitySettings {
                max_iterations: 1,
                price_tolerance: 1e-30,
                parameter_tolerance: 1e-30,
                ..controls
            }
        )
        .unwrap_err(),
        Error::NonConvergence(_)
    ));
    for context in [market(110.0, day(1, 2)), market(90.0, day(1, 6))] {
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &context,
                engine.price(&option, &context).unwrap(),
                controls
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    for quantity in [0.0, 3.0] {
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_settled: Some(false),
            daily_quantity: 0.0,
            accumulated_quantity: Some(quantity),
            ..AccumulatorTerms::new(
                100.0,
                110.0,
                0.0,
                2.0,
                day(1, 1),
                day(1, 6),
                (day(1, 6)).time_of_day(),
            )
        })
        .unwrap();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.2).unwrap(),
            90.0,
            day(1, 2),
        )
        .unwrap();
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &context,
                engine.price(&option, &context).unwrap(),
                controls
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    assert_eq!(engine.price(&option, &context).unwrap(), quote);
}
