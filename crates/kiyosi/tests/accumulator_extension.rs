#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use kiyosi::engines::{FiniteDifferenceSettings, MonteCarloSettings, QuadratureSettings};
use kiyosi::*;
use schedule_fixture::schedule as fixture_schedule;

fn day(date: u32) -> Timestamp {
    Date::new(2025, 1, date).unwrap().start_of_day()
}

fn terms(direction: OptionType, dates: Option<Vec<Timestamp>>) -> AccumulatorTerms {
    AccumulatorTerms {
        knock_out_settled: Some(false),
        option_type: direction,
        accumulated_quantity: Some(3.0),
        knock_out_observation_schedule: dates.map(|times| fixture_schedule(times, None)),
        ..AccumulatorTerms::new(
            100.0,
            if direction == OptionType::Call {
                110.0
            } else {
                90.0
            },
            1.0,
            2.0,
            day(1),
            day(6),
            (day(6)).time_of_day(),
        )
    }
}

fn market(spot: f64, at: Timestamp, volatility: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, volatility).unwrap(),
        spot,
        at,
    )
    .unwrap()
}

fn engines() -> [Box<dyn PricingEngine<Accumulator>>; 3] {
    let [quadrature, finite_difference] = deterministic_engines();
    [
        quadrature,
        finite_difference,
        Box::new(monte_carlo_engine()),
    ]
}

fn deterministic_engines() -> [Box<dyn PricingEngine<Accumulator>>; 2] {
    [
        Box::new(QuadratureAccumulatorEngine::default()),
        Box::new(
            FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
                asset_step_count: 1600,
                time_step_count: 400,
                asset_upper_boundary: Some(440.0),
                ..Default::default()
            })
            .unwrap(),
        ),
    ]
}

fn monte_carlo_engine() -> MonteCarloAccumulatorEngine {
    MonteCarloAccumulatorEngine::new(MonteCarloSettings {
        path_count: 32768,
        seed: Some(42),
        max_active_workers: 1,
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn settled_accumulator_time_shifts_respect_the_first_knock_out() -> Result<()> {
    let clock = TimeOfDay::new(15, 0, 0, 0)?;
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_settled: Some(true),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, day(1), day(6), clock)
    })?;
    let valuation = day(1).date().at_time(TimeOfDay::new(16, 0, 0, 0)?);
    let context = market(100.0, valuation, 0.2);
    let request = GreeksRequest::new([Greek::Theta, Greek::Delta]);
    for engine in engines() {
        let result = engine.price_with_greeks(&option, &context, request)?;
        assert_eq!(result.require(Greek::Theta)?, 0.0);
        let explicit = engine.price_with_greeks_with_settings(
            &option,
            &context,
            request,
            NumericalShiftSettings {
                time_shift: Some(std::time::Duration::from_secs(3600)),
                ..Default::default()
            },
        )?;
        assert_eq!(
            explicit.status(Greek::Theta),
            GreekStatus::StencilUnavailable
        );
        assert_eq!(explicit.require(Greek::Delta)?, 0.0);
    }
    Ok(())
}

#[test]
fn current_accumulator_knock_out_preserves_settlement_greeks() -> Result<()> {
    let valuation = day(2);
    let option = Accumulator::new(AccumulatorTerms {
        strike: 120.0,
        accumulated_quantity: Some(2.0),
        calendar: Some(TradingCalendar::all_days()),
        ..terms(OptionType::Call, Some(vec![valuation]))
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        120.0,
        valuation,
    )?;
    for engine in engines() {
        let result = engine.price_with_greeks(
            &option,
            &context,
            GreeksRequest::new([Greek::Delta, Greek::Gamma]),
        )?;
        assert!(result.price().abs() < 1e-12);
        assert!((result.require(Greek::Delta)? - 2.0).abs() < 1e-12);
        assert!(result.require(Greek::Gamma)?.abs() < 1e-12);
    }
    Ok(())
}

fn terminal_reference(option: &Accumulator, context: &PricingContext) -> f64 {
    let digital = |direction, level| {
        let cash = DigitalOption::cash_or_nothing(
            direction,
            level,
            option.strike(),
            option.effective_time(),
            option.expiry_time(),
        )
        .unwrap();
        let asset = DigitalOption::asset_or_nothing(
            direction,
            level,
            option.effective_time(),
            option.expiry_time(),
        )
        .unwrap();
        AnalyticDigitalEngine.price(&asset, context).unwrap()
            - AnalyticDigitalEngine.price(&cash, context).unwrap()
    };
    let model = context.model_parameters().as_bsm().unwrap();
    let expiry = option.expiry_time();
    let forward = context.spot_price()
        * model
            .dividend_curve()
            .factor(context.valuation_time(), expiry)
            .unwrap()
        - option.strike()
            * model
                .risk_free_curve()
                .factor(context.valuation_time(), expiry)
                .unwrap();
    let observed = option
        .knock_out_observation_schedule()
        .map(ObservationSchedule::times)
        .is_none_or(|dates| dates.contains(&option.expiry_time()));
    let accelerated = if option.option_type() == OptionType::Call {
        OptionType::Put
    } else {
        OptionType::Call
    };
    let sign = if option.option_type() == OptionType::Call {
        1.0
    } else {
        -1.0
    };
    let purchase = if observed {
        let barrier = digital(accelerated, option.knock_out_level());
        let conventional_order = if option.option_type() == OptionType::Call {
            option.knock_out_level() > option.strike()
        } else {
            option.knock_out_level() < option.strike()
        };
        if conventional_order {
            barrier + (option.acceleration_factor() - 1.0) * digital(accelerated, option.strike())
        } else {
            option.acceleration_factor() * barrier
        }
    } else {
        forward + (option.acceleration_factor() - 1.0) * digital(accelerated, option.strike())
    };
    sign * (option.accumulated_quantity().unwrap() * forward + option.daily_quantity() * purchase)
}

#[test]
fn fixed_purchases_before_terminal_knockout_match_analytic_settlement() -> Result<()> {
    let option = Accumulator::new(AccumulatorTerms {
        calendar: Some(TradingCalendar::all_days()),
        acceleration_factor: 1.0,
        ..terms(OptionType::Call, Some(vec![day(6)]))
    })?;
    let context = market(108.0, day(2), 0.20);
    let before_expiry = option.replace(AccumulatorChanges {
        accumulated_quantity: Some(Some(7.0)),
        ..Default::default()
    })?;
    // January 2 through 5 contribute four purchases before the January 6 test.
    let expected = terminal_reference(&before_expiry, &context);
    let numerical_tolerance = 0.01;
    for engine in deterministic_engines() {
        let actual = engine.price(&option, &context)?;
        assert!(
            (actual - expected).abs() <= numerical_tolerance,
            "{actual} != {expected}"
        );
    }
    let engine = monte_carlo_engine();
    let actual = engine.price(&option, &context)?;
    let estimate = engine.price_with_statistics(&option, &context)?;
    assert_eq!(estimate.price(), actual);
    let standard_error = estimate
        .standard_error()
        .expect("seeded stochastic settlement has a sampling error estimate");
    assert!(
        (actual - expected).abs() <= numerical_tolerance + 4.0 * standard_error,
        "Monte Carlo price {actual} vs {expected} with standard error {standard_error}"
    );
    Ok(())
}

#[test]
fn terminal_events_respect_direction_schedule_and_inclusive_knock_out() {
    for (direction, spot, monitored, expected) in [
        (OptionType::Call, 90.0, true, -50.0),
        (OptionType::Call, 100.0, true, 0.0),
        (OptionType::Call, 109.0, true, 36.0),
        (OptionType::Call, 110.0, true, 30.0),
        (OptionType::Call, 111.0, true, 33.0),
        (OptionType::Call, 110.0, false, 40.0),
        (OptionType::Put, 110.0, true, -50.0),
        (OptionType::Put, 100.0, true, 0.0),
        (OptionType::Put, 91.0, true, 36.0),
        (OptionType::Put, 90.0, true, 30.0),
        (OptionType::Put, 89.0, true, 33.0),
        (OptionType::Put, 90.0, false, 40.0),
    ] {
        let dates = Some(if monitored { vec![day(6)] } else { Vec::new() });
        let option = Accumulator::new(terms(direction, dates)).unwrap();
        let context = market(spot, day(6), 0.2);
        for engine in engines() {
            assert_eq!(engine.price(&option, &context).unwrap(), expected);
            let result = engine
                .price_with_greeks_with_settings(
                    &option,
                    &context,
                    GreeksRequest::all(),
                    Default::default(),
                )
                .unwrap();
            assert_eq!(result.price(), expected);
            assert_eq!(result.get(Greek::Theta), None);
            assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
            let barrier = if direction == OptionType::Call {
                110.0
            } else {
                90.0
            };
            if (spot - 100.0).abs() <= 0.01 || (monitored && (spot - barrier).abs() <= 0.01) {
                assert_eq!(result.get(Greek::Delta), None);
            } else {
                assert!(
                    (result.require(Greek::Delta).unwrap() - expected / (spot - 100.0)).abs()
                        < 1e-10
                );
            }
        }
    }
    for direction in [OptionType::Call, OptionType::Put] {
        let mut t = terms(direction, Some(Vec::new()));
        t.effective_time = day(3);
        t.daily_quantity = 0.25;
        t.acceleration_factor = 0.5;
        t.accumulated_quantity = Some(0.5);

        let option = Accumulator::new(t).unwrap();
        let spot = if direction == OptionType::Call {
            90.0
        } else {
            110.0
        };
        for engine in engines() {
            assert_eq!(
                engine.price(&option, &market(spot, day(6), 0.2)).unwrap(),
                -6.25
            );
        }
    }
}

#[test]
fn sparse_dates_preserve_daily_accumulation_and_stop_only_on_selected_dates() {
    let at = Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap();
    for (direction, spot) in [(OptionType::Call, 120.0), (OptionType::Put, 80.0)] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 1e-8).unwrap(),
            spot,
            at,
        )
        .unwrap();
        for (dates, expected) in [
            (None, 60.0),
            (Some(vec![day(3)]), 80.0),
            (Some(vec![day(6)]), 100.0),
            (Some(Vec::new()), 120.0),
        ] {
            let option = Accumulator::new(terms(direction, dates)).unwrap();
            for engine in engines() {
                let actual = engine.price(&option, &context).unwrap();
                assert!(
                    (actual - expected).abs() < 2e-7,
                    "{direction:?}: {actual} != {expected}"
                );
            }
        }
    }
}

#[test]
fn quadrature_tails_discount_to_the_next_knock_out_or_expiry() {
    let valuation = Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap();
    let engine = QuadratureAccumulatorEngine::default();
    for (direction, spot, dates, quantity, settlement_date) in [
        (OptionType::Call, 120.0, vec![day(3)], 4.0, day(3)),
        (OptionType::Put, 80.0, vec![day(3)], 4.0, day(3)),
        (OptionType::Call, 120.0, Vec::new(), 6.0, day(6)),
        (OptionType::Put, 80.0, Vec::new(), 6.0, day(6)),
        (OptionType::Call, 80.0, Vec::new(), 9.0, day(6)),
        (OptionType::Put, 120.0, Vec::new(), 9.0, day(6)),
    ] {
        let option = Accumulator::new(terms(direction, Some(dates))).unwrap();
        let context = market(spot, valuation, 1e-8);
        let time = (f64::from(settlement_date.date().day()) - 1.5) / 365.0;
        let sign = if direction == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        let expected =
            sign * quantity * (spot * (-0.01 * time).exp() - 100.0 * (-0.04 * time).exp());
        let actual = engine.price(&option, &context).unwrap();
        assert!(
            (actual - expected).abs() < 1e-7,
            "{direction:?}, spot {spot}, settlement {settlement_date:?}: {actual} != {expected}"
        );
    }
}

#[test]
fn quadrature_tails_exclude_closed_dates_and_purchases_at_knock_out() {
    let valuation = Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap();
    let expiry = day(4);
    let calendar = TradingCalendar::custom(
        TradingCalendar::weekdays(),
        vec![day(2).date()],
        vec![],
        None,
    )
    .unwrap();
    let engine = QuadratureAccumulatorEngine::default();
    for (direction, spot, sign, purchase) in [
        (OptionType::Call, 120.0, 1.0, 1.0),
        (OptionType::Call, 80.0, 1.0, 2.0),
        (OptionType::Put, 80.0, -1.0, 1.0),
        (OptionType::Put, 120.0, -1.0, 2.0),
    ] {
        for knocks_out in [false, true] {
            let option = Accumulator::new(AccumulatorTerms {
                expiry_time: expiry,
                calendar: Some(calendar.clone()),
                ..terms(
                    direction,
                    Some(if knocks_out { vec![day(3)] } else { vec![] }),
                )
            })
            .unwrap();
            let context = market(spot, valuation, 1e-8);
            let terminates = knocks_out
                && match direction {
                    OptionType::Call => spot >= 110.0,
                    OptionType::Put => spot <= 90.0,
                };
            let time = valuation.years_until(if terminates { day(3) } else { expiry });
            let quantity = 3.0 + if terminates { 0.0 } else { purchase };
            let expected =
                sign * quantity * (spot * (-0.01 * time).exp() - 100.0 * (-0.04 * time).exp());
            let actual = engine.price(&option, &context).unwrap();
            assert!(
                (actual - expected).abs() < 1e-7,
                "{direction:?}, spot {spot}, knock-out {knocks_out}: {actual} != {expected}"
            );
        }
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "Exact comparisons select fixed test cases and payoff boundaries."
)]
fn sparse_knock_out_grid_covers_drift_back_inside_the_barrier() {
    let expiry = Date::new(2025, 2, 3).unwrap().start_of_day();
    let time: f64 = 32.5 / 365.0;
    let engine = QuadratureAccumulatorEngine::default();
    for (direction, spot, barrier, rate, dividend, sign) in [
        (OptionType::Call, 110.05, 110.0, 0.04, 0.06, 1.0),
        (OptionType::Put, 89.95, 90.0, 0.06, 0.04, -1.0),
    ] {
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_settled: Some(false),
            option_type: direction,
            accumulated_quantity: Some(3.0),
            knock_out_observation_schedule: Some(fixture_schedule(vec![day(15)], None)),
            ..AccumulatorTerms::new(
                100.0,
                barrier,
                1.0,
                1.0,
                day(1),
                expiry,
                (expiry).time_of_day(),
            )
        })
        .unwrap();
        let alive = if direction == OptionType::Call {
            OptionType::Put
        } else {
            OptionType::Call
        };
        let asset = DigitalOption::asset_or_nothing(alive, barrier, day(1), day(15)).unwrap();
        let cash = DigitalOption::cash_or_nothing(alive, barrier, 100.0, day(1), day(15)).unwrap();
        let observation: f64 = 13.5 / 365.0;
        let remaining = time - observation;
        for sigma in [1e-8, 0.0008] {
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(rate, dividend, sigma).unwrap(),
                spot,
                Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
            )
            .unwrap();
            let alive_asset = AnalyticDigitalEngine.price(&asset, &context).unwrap();
            let alive_cash = AnalyticDigitalEngine.price(&cash, &context).unwrap();
            let forward =
                spot * (-dividend * observation).exp() - 100.0 * (-rate * observation).exp();
            // Twelve units settle at knock-out; otherwise all 26 settle at expiry.
            let expected = sign
                * (12.0 * (forward - alive_asset + alive_cash)
                    + 26.0
                        * (alive_asset * (-dividend * remaining).exp()
                            - alive_cash * (-rate * remaining).exp()));
            if sigma == 1e-8 {
                let limit =
                    sign * 26.0 * (spot * (-dividend * time).exp() - 100.0 * (-rate * time).exp());
                assert!((expected - limit).abs() < 1e-9);
            }
            let actual = engine.price(&option, &context).unwrap();
            assert!(
                (actual - expected).abs() < 0.002,
                "{direction:?}, sigma {sigma}: {actual} != {expected}"
            );
        }
    }
}

#[test]
fn explicit_daily_zero_payoffs_keep_known_statistics_and_skip_grid_validation() {
    let monte_carlo = MonteCarloAccumulatorEngine::new(MonteCarloSettings {
        path_count: 1,
        seed: Some(42),
        ..Default::default()
    })
    .unwrap();
    let clipped = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(50.0),
        ..Default::default()
    })
    .unwrap();
    let context = market(
        100.0,
        Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
        0.2,
    );
    for (direction, barrier) in [(OptionType::Call, 90.0), (OptionType::Put, 110.0)] {
        for dates in [
            None,
            Some(vec![day(1), day(2), day(3)]),
            Some(vec![day(2), day(3)]),
        ] {
            let option = Accumulator::new(AccumulatorTerms {
                knock_out_settled: Some(false),
                option_type: direction,
                knock_out_observation_schedule: dates.map(|times| fixture_schedule(times, None)),
                accumulated_quantity: Some(0.0),
                ..AccumulatorTerms::new(
                    100.0,
                    barrier,
                    1.0,
                    0.0,
                    day(1),
                    day(3),
                    (day(3)).time_of_day(),
                )
            })
            .unwrap();
            let result = monte_carlo
                .price_with_statistics(&option, &context)
                .unwrap();
            assert_eq!(result.price(), 0.0);
            assert_eq!(result.standard_error(), Some(0.0));
            assert_eq!(result.confidence_interval(), Some((0.0, 0.0)));
            assert_eq!(clipped.price(&option, &context).unwrap(), 0.0);
            let holding_context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.2).unwrap(),
                if direction == OptionType::Call {
                    85.0
                } else {
                    115.0
                },
                context.valuation_time(),
            )
            .unwrap();
            let holding = option
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(Some(3.0)),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(clipped.price(&holding, &holding_context).unwrap(), -45.0);
            assert_eq!(
                monte_carlo
                    .price_with_statistics(&holding, &holding_context)
                    .unwrap()
                    .standard_error(),
                Some(0.0)
            );
        }
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_settled: Some(false),
            option_type: direction,
            knock_out_observation_schedule: Some(fixture_schedule(vec![day(3)], None)),
            accumulated_quantity: Some(0.0),
            ..AccumulatorTerms::new(
                100.0,
                barrier,
                1.0,
                0.0,
                day(1),
                day(3),
                (day(3)).time_of_day(),
            )
        })
        .unwrap();
        let spot = if direction == OptionType::Call {
            120.0
        } else {
            80.0
        };
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 1e-8).unwrap(),
            spot,
            context.valuation_time(),
        )
        .unwrap();
        let holidays = TradingCalendar::custom(
            TradingCalendar::weekdays(),
            vec![day(2).date()],
            vec![],
            None,
        )
        .unwrap();
        let holiday_option = option
            .replace(AccumulatorChanges {
                calendar: Some(holidays),
                accumulated_quantity: Some(option.accumulated_quantity()),
                knock_out_settled: Some(option.knock_out_settled()),
                ..Default::default()
            })
            .unwrap();
        let result = monte_carlo
            .price_with_statistics(&holiday_option, &context)
            .unwrap();
        assert_eq!(result.standard_error(), Some(0.0));
        assert_eq!(clipped.price(&holiday_option, &context).unwrap(), 0.0);
        let engine = QuadratureAccumulatorEngine::default();
        assert!((engine.price(&option, &context).unwrap() - 20.0).abs() < 1e-7);
        let at_current_event = context
            .replace(PricingContextChanges {
                valuation_time: Some(day(2)),
                ..Default::default()
            })
            .unwrap();
        assert!((engine.price(&option, &at_current_event).unwrap() - 20.0).abs() < 1e-7);
    }
}

#[test]
fn zero_multiplier_preserves_expiry_greeks_when_knock_out_precludes_every_purchase() -> Result<()> {
    let expiry = day(6);
    for (direction, barrier, delta) in [
        (OptionType::Call, 90.0, 3.0),
        (OptionType::Put, 110.0, -3.0),
    ] {
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_level: barrier,
            acceleration_factor: 0.0,
            ..terms(direction, Some(vec![expiry]))
        })?;
        for engine in engines() {
            for spot in [barrier, option.strike()] {
                let result = engine.price_with_greeks(
                    &option,
                    &market(spot, expiry, 0.2),
                    GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                )?;
                assert!((result.price() - delta * (spot - option.strike())).abs() < 1e-12);
                assert!((result.require(Greek::Delta)? - delta).abs() < 1e-12);
                assert!(result.require(Greek::Gamma)?.abs() < 1e-12);
            }
            let valuation = expiry.add_days(-1)?;
            let projected = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
                barrier,
                valuation,
            )?;
            let result = engine.price_with_greeks(
                &option,
                &projected,
                GreeksRequest::new([Greek::Delta, Greek::Rho]),
            )?;
            let rho = delta * option.strike() * valuation.years_until(expiry);
            assert!((result.require(Greek::Delta)? - delta).abs() < 1e-9);
            assert!((result.require(Greek::Rho)? - rho).abs() < 1e-8);
        }
    }
    Ok(())
}

#[test]
fn zero_multiplier_with_inverted_barrier_still_accrues_on_non_knock_out_dates() {
    let at = Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap();
    for (direction, barrier, spot) in [
        (OptionType::Call, 95.0, 120.0),
        (OptionType::Put, 105.0, 80.0),
    ] {
        let mut t = terms(direction, Some(Vec::new()));
        t.knock_out_level = barrier;
        t.acceleration_factor = 0.0;
        t.accumulated_quantity = Some(0.0);

        let option = Accumulator::new(t).unwrap();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 1e-8).unwrap(),
            spot,
            at,
        )
        .unwrap();
        for engine in engines() {
            let actual = engine.price(&option, &context).unwrap();
            assert!((actual - 60.0).abs() < 2e-7, "{direction:?}: {actual}");
        }
    }
}

#[test]
fn explicit_daily_dates_preserve_default_prices_for_both_directions() {
    let context = market(
        100.25,
        Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
        0.4,
    );
    for direction in [OptionType::Call, OptionType::Put] {
        let default = Accumulator::new(terms(direction, None)).unwrap();
        let explicit =
            Accumulator::new(terms(direction, Some(vec![day(1), day(2), day(3), day(6)]))).unwrap();
        assert_eq!(default.option_type(), direction);
        assert_eq!(
            default
                .knock_out_observation_schedule()
                .map(ObservationSchedule::times),
            None
        );
        for engine in engines() {
            assert_eq!(
                engine.price(&default, &context).unwrap(),
                engine.price(&explicit, &context).unwrap()
            );
        }
    }
}

#[test]
fn explicit_knock_out_schedule_round_trips_without_freezing_daily_rule() -> Result<()> {
    let start = day(3);
    let end = day(4);
    let later = day(6);
    let calendar = TradingCalendar::all_days();
    let daily = Accumulator::new(AccumulatorTerms {
        calendar: Some(calendar.clone()),
        ..AccumulatorTerms::new(100.0, 120.0, 1.0, 2.0, start, end, start.time_of_day())
    })?;
    let extended = daily.replace(AccumulatorChanges {
        expiry_time: Some(later),
        knock_out_observation_schedule: Some(daily.knock_out_observation_schedule().cloned()),
        ..Default::default()
    })?;
    assert!(extended.knock_out_observation_schedule().is_none());
    assert_eq!(
        extended.accumulation_schedule()?.times(),
        &[start, end, day(5), later]
    );

    let weekdays = daily.replace(AccumulatorChanges {
        calendar: Some(TradingCalendar::weekdays()),
        ..Default::default()
    })?;
    let schedule = daily.accumulation_schedule()?;
    let explicit = weekdays.replace(AccumulatorChanges {
        expiry_time: Some(later),
        knock_out_observation_schedule: Some(Some(schedule.clone())),
        ..Default::default()
    })?;
    let borrowed = explicit.knock_out_observation_schedule().unwrap();
    assert_eq!(explicit.calendar(), &calendar);
    assert_eq!(borrowed.times(), &[start, end]);
    assert!(std::ptr::eq(borrowed.times(), schedule.times()));
    assert!(matches!(
        explicit.replace(AccumulatorChanges {
            expiry_time: Some(start),
            ..Default::default()
        }),
        Err(Error::InvalidInput(_))
    ));

    let disabled = explicit.replace(AccumulatorChanges {
        knock_out_observation_schedule: Some(Some(fixture_schedule(vec![], Some(&calendar)))),
        ..Default::default()
    })?;
    assert!(
        disabled
            .knock_out_observation_schedule()
            .unwrap()
            .is_empty()
    );
    let restored = disabled.replace(AccumulatorChanges {
        knock_out_observation_schedule: Some(None),
        ..Default::default()
    })?;
    assert_eq!(restored, extended);
    Ok(())
}

#[test]
fn date_validation_and_history_replacement_preserve_owned_terms() {
    for dates in [
        vec![Date::new(2024, 12, 31).unwrap().start_of_day()],
        vec![day(7)],
    ] {
        assert!(matches!(
            Accumulator::new(terms(OptionType::Put, Some(dates))),
            Err(Error::InvalidInput(_))
        ));
    }
    let mut dates = vec![day(2), day(6)];
    let option = Accumulator::new(terms(OptionType::Put, Some(dates.clone()))).unwrap();
    dates.clear();
    let updated = option
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(0.25)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(updated.option_type(), OptionType::Put);
    assert_eq!(
        updated
            .knock_out_observation_schedule()
            .map(ObservationSchedule::times),
        Some([day(2), day(6)].as_slice())
    );
    assert_eq!(updated.accumulated_quantity().unwrap(), 0.25);
    assert_eq!(option.accumulated_quantity().unwrap(), 3.0);
    for invalid in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            updated.replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(invalid)),
                ..Default::default()
            }),
            Err(Error::InvalidInput(_))
        ));
        assert_eq!(updated.accumulated_quantity().unwrap(), 0.25);
    }
    let mut weekend_terms = terms(OptionType::Put, None);
    weekend_terms.knock_out_observation_schedule = Some(fixture_schedule(
        vec![day(4)],
        Some(&TradingCalendar::all_days()),
    ));
    weekend_terms.calendar = Some(TradingCalendar::weekdays());
    assert!(matches!(
        Accumulator::new(weekend_terms.clone()),
        Err(Error::InvalidInput(_))
    ));
    weekend_terms.calendar = None;
    let weekend = Accumulator::new(weekend_terms).unwrap();
    let context = market(
        100.25,
        Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
        0.2,
    );
    for engine in engines() {
        assert!(engine.price(&weekend, &context).unwrap().is_finite());
        assert!(engine.price(&option, &context).unwrap().is_finite());
    }
}

#[test]
fn midnight_purchases_use_strict_strike_comparisons_and_intraday_history_once() {
    let below = f64::from_bits(100_f64.to_bits() - 1);
    let above = f64::from_bits(100_f64.to_bits() + 1);
    for (direction, spot, quantity) in [
        (OptionType::Call, below, 5.0),
        (OptionType::Call, 100.0, 4.0),
        (OptionType::Call, above, 4.0),
        (OptionType::Call, 120.0, 4.0),
        (OptionType::Put, below, 4.0),
        (OptionType::Put, 100.0, 4.0),
        (OptionType::Put, above, 5.0),
        (OptionType::Put, 80.0, 4.0),
    ] {
        let option = Accumulator::new(terms(direction, Some(Vec::new()))).unwrap();
        let at_event = market(spot, day(3), 0.4);
        let after_event = market(
            spot,
            Timestamp::new(day(3).date(), 0, 0, 0, 1).unwrap(),
            0.4,
        );
        let history = option
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(quantity)),
                ..Default::default()
            })
            .unwrap();
        for engine in engines() {
            let at_price = engine.price(&option, &at_event).unwrap();
            let after_price = engine.price(&history, &after_event).unwrap();
            assert!(
                (at_price - after_price).abs() < 1e-7,
                "{direction:?}, spot {spot}: {at_price} != {after_price}"
            );
        }
        let intraday = market(
            spot,
            Timestamp::new(day(3).date(), 12, 0, 0, 0).unwrap(),
            0.4,
        );
        let expected = terminal_reference(&history, &intraday);
        let actual = QuadratureAccumulatorEngine::default()
            .price(&history, &intraday)
            .unwrap();
        assert!((actual - expected).abs() < 1e-9);
    }
}

#[test]
fn terminal_digital_portfolio_covers_directions_barrier_orderings_and_empty_dates() {
    let engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 4,
        integration_standard_deviations: 0.1,
    })
    .unwrap();
    let context = market(
        100.25,
        Timestamp::new(day(3).date(), 12, 0, 0, 0).unwrap(),
        0.6,
    );
    for direction in [OptionType::Call, OptionType::Put] {
        for barrier in [95.0, 100.0, 105.0] {
            for multiplier in [0.0, 0.5, 2.0] {
                for monitored in [false, true] {
                    let mut t = terms(
                        direction,
                        Some(if monitored { vec![day(6)] } else { Vec::new() }),
                    );
                    t.knock_out_level = barrier;
                    t.acceleration_factor = multiplier;
                    let option = Accumulator::new(t).unwrap();
                    let expected = terminal_reference(&option, &context);
                    let actual = engine.price(&option, &context).unwrap();
                    assert!(
                        (actual - expected).abs() < 1e-9,
                        "{direction:?}, barrier {barrier}, multiplier {multiplier}, monitored {monitored}: {actual} != {expected}"
                    );
                }
            }
        }
    }
}

#[test]
fn finite_difference_converges_and_monte_carlo_matches_terminal_portfolio() {
    let context = market(
        100.25,
        Timestamp::new(day(3).date(), 12, 0, 0, 0).unwrap(),
        0.4,
    );
    let monte_carlo = MonteCarloAccumulatorEngine::new(MonteCarloSettings {
        path_count: 32768,
        seed: Some(42),
        max_active_workers: 1,
        ..Default::default()
    })
    .unwrap();
    for direction in [OptionType::Call, OptionType::Put] {
        for monitored in [false, true] {
            let option = Accumulator::new(terms(
                direction,
                Some(if monitored { vec![day(6)] } else { Vec::new() }),
            ))
            .unwrap();
            let expected = terminal_reference(&option, &context);
            let mut errors = Vec::new();
            for nodes in [400, 1600] {
                let engine = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
                    asset_step_count: nodes,
                    time_step_count: 2000,
                    asset_upper_boundary: Some(440.0),
                    ..Default::default()
                })
                .unwrap();
                errors.push((engine.price(&option, &context).unwrap() - expected).abs());
            }
            assert!(
                errors[1] < 0.001,
                "{direction:?}, monitored {monitored}: {errors:?}"
            );
            assert!(
                errors[1] < errors[0],
                "{direction:?}, monitored {monitored}: {errors:?}"
            );
            let estimate = monte_carlo
                .price_with_statistics(&option, &context)
                .unwrap();
            assert!(
                (estimate.price() - expected).abs()
                    < 4.0 * estimate.standard_error().unwrap() + 0.02
            );
        }
    }
}

#[test]
fn sparse_multi_day_prices_agree_with_sampling_and_grid_refinement() {
    let context = market(
        100.25,
        Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
        0.6,
    );
    let monte_carlo = MonteCarloAccumulatorEngine::new(MonteCarloSettings {
        path_count: 65536,
        seed: Some(42),
        max_active_workers: 1,
        ..Default::default()
    })
    .unwrap();
    for direction in [OptionType::Call, OptionType::Put] {
        for dates in [vec![day(3)], vec![day(2), day(6)], Vec::new()] {
            let option = Accumulator::new(terms(direction, Some(dates))).unwrap();
            let reference = QuadratureAccumulatorEngine::new(QuadratureSettings {
                asset_step_count: 1024,
                ..Default::default()
            })
            .unwrap()
            .price(&option, &context)
            .unwrap();
            let coarse = QuadratureAccumulatorEngine::new(QuadratureSettings {
                asset_step_count: 512,
                ..Default::default()
            })
            .unwrap()
            .price(&option, &context)
            .unwrap();
            assert!(
                (coarse - reference).abs() < 0.002,
                "{direction:?}: {coarse} != {reference}"
            );
            let finite_difference =
                FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
                    asset_step_count: 1600,
                    time_step_count: 2000,
                    asset_upper_boundary: Some(440.0),
                    ..Default::default()
                })
                .unwrap()
                .price(&option, &context)
                .unwrap();
            assert!(
                (finite_difference - reference).abs() < 0.01,
                "{direction:?}: {finite_difference} != {reference}"
            );
            let estimate = monte_carlo
                .price_with_statistics(&option, &context)
                .unwrap();
            assert!(
                (estimate.price() - reference).abs()
                    < 4.0 * estimate.standard_error().unwrap() + 0.02
            );
        }
    }
}

#[test]
fn scheduled_decumulator_supports_greeks_and_identifiable_volatility() {
    let option = Accumulator::new(terms(OptionType::Put, Some(vec![day(6)]))).unwrap();
    let original = option.clone();
    let context = market(
        100.25,
        Timestamp::new(day(3).date(), 12, 0, 0, 0).unwrap(),
        0.4,
    );
    let h = 0.01_f64;
    let shifted = |spot| {
        context
            .replace(PricingContextChanges {
                spot_price: Some(spot),
                ..Default::default()
            })
            .unwrap()
    };
    let up = terminal_reference(&option, &shifted(context.spot_price() + h));
    let down = terminal_reference(&option, &shifted(context.spot_price() - h));
    let expected_delta = (up - down) / (2.0 * h);
    let expected_gamma = (up - 2.0 * terminal_reference(&option, &context) + down) / h.powi(2);
    for (index, engine) in engines().into_iter().enumerate() {
        let result = engine
            .price_with_greeks_with_settings(
                &option,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega]),
                Default::default(),
            )
            .unwrap();
        assert_eq!(result.price(), engine.price(&option, &context).unwrap());
        for greek in [Greek::Delta, Greek::Gamma, Greek::Vega] {
            assert!(result.get(greek).is_some(), "missing {greek:?}");
        }
        if index < 2 {
            let tolerance = if index == 0 { 1e-6 } else { 0.002 };
            assert!((result.require(Greek::Delta).unwrap() - expected_delta).abs() < tolerance);
            assert!((result.require(Greek::Gamma).unwrap() - expected_gamma).abs() < tolerance);
        }
        let volatility = implied_volatility(
            engine.as_ref(),
            &option,
            &context,
            result.price(),
            ImpliedVolatilitySettings::new(0.2, 0.6),
        )
        .unwrap();
        assert!((volatility - 0.4).abs() < 1e-6, "{volatility}");
        assert_eq!(option, original);
    }
    for daily in [0.0, 1.0] {
        let mut t = terms(OptionType::Put, Some(Vec::new()));
        t.daily_quantity = daily;
        t.acceleration_factor = 1.0;
        let linear = Accumulator::new(t).unwrap();
        for engine in engines() {
            let quote = engine.price(&linear, &context).unwrap();
            assert!(matches!(
                implied_volatility(
                    engine.as_ref(),
                    &linear,
                    &context,
                    quote,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                ),
                Err(Error::UnsupportedOperation(_))
            ));
        }
    }
}

#[test]
fn adjacent_barrier_levels_preserve_forward_prices_and_greeks() {
    let engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 128,
        ..Default::default()
    })
    .unwrap();
    let time: f64 = 4.5 / 365.0;
    let levels = [
        f64::from_bits(100_f64.to_bits() - 1),
        100.0,
        f64::from_bits(100_f64.to_bits() + 1),
        100.0 + 1e-11,
        100.0 + 1e-8,
    ];
    for direction in [OptionType::Call, OptionType::Put] {
        let sign = if direction == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        let expected = sign * 6.0 * (100.001 * (-0.06 * time).exp() - 100.0 * (-0.04 * time).exp());
        let delta = sign * 6.0 * (-0.06 * time).exp();
        for sigma in [1e-8, 0.0001, 0.2] {
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.04, 0.06, sigma).unwrap(),
                100.001,
                Timestamp::new(day(1).date(), 12, 0, 0, 0).unwrap(),
            )
            .unwrap();
            for barrier in levels {
                let option = Accumulator::new(AccumulatorTerms {
                    option_type: direction,
                    acceleration_factor: 1.0,
                    knock_out_level: barrier,
                    ..terms(direction, Some(Vec::new()))
                })
                .unwrap();
                let result = engine
                    .price_with_greeks(
                        &option,
                        &context,
                        GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                    )
                    .unwrap();
                assert!(
                    (result.price() - expected).abs() < 1e-8,
                    "{direction:?}, sigma {sigma}, level {barrier:?}: {} != {expected}",
                    result.price()
                );
                assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-7);
                assert!(result.require(Greek::Gamma).unwrap().abs() < 1e-6);
            }
        }
    }
}

#[test]
fn current_greek_discontinuities_follow_the_knock_out_schedule() {
    for (direction, barrier) in [(OptionType::Call, 110.0), (OptionType::Put, 90.0)] {
        for monitored in [false, true] {
            let option = Accumulator::new(terms(
                direction,
                Some(if monitored { vec![day(3)] } else { Vec::new() }),
            ))
            .unwrap();
            let context = market(barrier, day(3), 0.4);
            for engine in engines() {
                let result = engine
                    .price_with_greeks_with_settings(
                        &option,
                        &context,
                        GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega]),
                        Default::default(),
                    )
                    .unwrap();
                assert_eq!(result.get(Greek::Delta).is_some(), !monitored);
                assert_eq!(result.get(Greek::Gamma).is_some(), !monitored);
                assert!(result.get(Greek::Vega).is_some());
            }
        }
        let option = Accumulator::new(terms(direction, Some(Vec::new()))).unwrap();
        for engine in engines() {
            let result = engine
                .price_with_greeks_with_settings(
                    &option,
                    &market(100.0, day(3), 0.4),
                    GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                    Default::default(),
                )
                .unwrap();
            assert!(result.get(Greek::Delta).is_none());
            assert!(result.get(Greek::Gamma).is_none());
        }
    }
}

#[test]
fn equal_settlement_factors_leave_fixed_holdings_without_implied_volatility() -> Result<()> {
    let start = day(1);
    let noon = start.date().at_time(TimeOfDay::new(12, 0, 0, 0)?);
    let expiry = start.date().at_time(TimeOfDay::new(18, 0, 0, 0)?);
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(fixture_schedule(vec![noon], None)),
        ..AccumulatorTerms::new(100.0, 100.2, 1.0, 1.0, start, expiry, start.time_of_day())
    })?;
    let risk = RateTermStructure::new(start, vec![noon, expiry], vec![0.9999, 0.9999])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceAccumulatorEngine::default();
    // The one unit bought at inception settles at the same discount on either date.
    let quote = 100.0 - 100.0 * 0.9999;
    assert!((engine.price(&option, &context)? - quote).abs() < 1e-9);
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &context,
            quote,
            ImpliedVolatilitySettings::new(0.1, 0.4)
        ),
        Err(Error::UnsupportedOperation(_))
    ));
    Ok(())
}

#[test]
fn knock_out_after_the_last_fixed_purchase_leaves_volatility_unidentified_at_zero_rates()
-> Result<()> {
    let start = day(6);
    let expiry = start.add_days(7)?.add_micros(1)?;
    let calendar = TradingCalendar::all_days();
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(fixture_schedule(vec![expiry], Some(&calendar))),
        calendar: Some(calendar.clone()),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 1.0, start, expiry, start.time_of_day())
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
        105.0,
        start,
    )?;
    let quote = 8.0 * (105.0 - 100.0);
    let controls = ImpliedVolatilitySettings::new(0.1, 0.4);
    let quadrature = QuadratureAccumulatorEngine::default();
    let fd = FiniteDifferenceAccumulatorEngine::default();
    let mc = monte_carlo_engine();
    let later_expiry = option.replace(AccumulatorChanges {
        expiry_time: Some(expiry.add_micros(3_600_000_000)?),
        ..Default::default()
    })?;
    for note in [&option, &later_expiry] {
        for engine in [&quadrature as &dyn PricingEngine<Accumulator>, &fd, &mc] {
            assert!(matches!(
                implied_volatility(engine, note, &context, quote, controls),
                Err(Error::UnsupportedOperation(_))
            ));
        }
    }
    for engine in [&quadrature as &dyn PricingEngine<Accumulator>, &fd] {
        assert!((engine.price(&option, &context)? - quote).abs() < 1e-10);
    }

    let expiry = start.add_days(7)?;
    let with_purchase = option.replace(AccumulatorChanges {
        expiry_time: Some(expiry),
        knock_out_observation_schedule: Some(Some(fixture_schedule(vec![expiry], Some(&calendar)))),
        ..Default::default()
    })?;
    let price = quadrature.price(&with_purchase, &context)?;
    assert!(price < quote);
    assert!(
        (implied_volatility(&quadrature, &with_purchase, &context, price, controls)? - 0.2).abs()
            < 1e-7
    );
    Ok(())
}

#[test]
fn accumulator_greek_method_distinguishes_direct_fixings_from_grid_pricing() -> Result<()> {
    let option = Accumulator::new(terms(OptionType::Call, Some(vec![])))?;
    let context = market(101.0, day(2), 0.2);
    let fd = FiniteDifferenceAccumulatorEngine::default();
    assert_eq!(fd.greek_method(&option, &context)?, GreekMethod::Numerical);
    let grid = FiniteDifferenceAccumulatorEngine::new(FiniteDifferenceSettings {
        asset_step_count: 1600,
        ..Default::default()
    })?;
    assert_eq!(grid.greek_method(&option, &context)?, GreekMethod::Mixed);
    let monitored = Accumulator::new(terms(OptionType::Call, Some(vec![day(3)])))?;
    assert_eq!(fd.greek_method(&monitored, &context)?, GreekMethod::Mixed);
    assert_eq!(
        fd.greek_method(&option, &market(101.0, day(6), 0.2))?,
        GreekMethod::Terminal
    );
    Ok(())
}

#[test]
fn unmonitored_daily_accumulator_matches_the_conditional_digital_portfolio() -> Result<()> {
    let start = day(1);
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.25)?,
        100.0,
        start,
    )?;
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(fixture_schedule(
            vec![],
            Some(&TradingCalendar::all_days()),
        )),
        calendar: Some(TradingCalendar::all_days()),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, start, end, start.time_of_day())
    })?;
    let mut expected = 366.0 * 100.0 * ((-0.01_f64).exp() - (-0.04_f64).exp());
    for day in 1..=365 {
        let fixing = start.add_days(day)?;
        let asset = DigitalOption::asset_or_nothing(OptionType::Put, 100.0, start, fixing)?;
        let cash = DigitalOption::cash_or_nothing(OptionType::Put, 100.0, 100.0, start, fixing)?;
        let remaining = fixing.years_until(end);
        expected += (-0.01 * remaining).exp() * AnalyticDigitalEngine.price(&asset, &context)?
            - (-0.04 * remaining).exp() * AnalyticDigitalEngine.price(&cash, &context)?;
    }
    let fd = FiniteDifferenceAccumulatorEngine::default();
    let direct = fd.price(&option, &context)?;
    assert!((direct - expected).abs() < 1e-10);
    let with_greeks = fd.price_with_greeks(&option, &context, GreeksRequest::new([Greek::Vega]))?;
    assert_eq!(with_greeks.price().to_bits(), direct.to_bits());
    assert!(with_greeks.require(Greek::Vega)?.is_finite());
    for steps in [4, 1024] {
        let engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
            asset_step_count: steps,
            ..Default::default()
        })?;
        let actual = engine.price(&option, &context)?;
        assert!(
            (actual - expected).abs() < 1e-10,
            "price {actual}, reference {expected}"
        );
    }
    Ok(())
}

#[test]
fn unmonitored_accumulator_combines_quantity_and_discount_before_exponentiating() -> Result<()> {
    let start = day(1);
    let end = start.add_days(365)?;
    let daily = 1e307_f64;
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(fixture_schedule(
            vec![],
            Some(&TradingCalendar::all_days()),
        )),
        calendar: Some(TradingCalendar::all_days()),
        ..AccumulatorTerms::new(90.0, 110.0, daily, 1.0, start, end, start.time_of_day())
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(1000.0, 1000.0, 0.25)?,
        100.0,
        start,
    )?;
    let reference = 366.0 * 10.0 * (daily.ln() - 1000.0).exp();
    let actual = QuadratureAccumulatorEngine::default().price(&option, &context)?;
    assert!((actual / reference - 1.0).abs() < 1e-10);
    Ok(())
}
