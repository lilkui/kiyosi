#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use kiyosi::engines::QuadratureSettings;
use kiyosi::*;
use schedule_fixture::schedule as fixture_schedule;

fn day(month: u32, date: u32) -> Timestamp {
    Date::new(2025, month, date).unwrap().start_of_day()
}
fn terms(end: Timestamp) -> AccumulatorTerms {
    AccumulatorTerms {
        knock_out_settled: Some(false),
        accumulated_quantity: Some(0.0),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, day(1, 1), end, (end).time_of_day())
    }
}

#[test]
fn deterministic_accumulator_rate_bumps_preserve_the_last_purchase() -> Result<()> {
    let start = day(1, 1);
    let expiry = start.add_days(2)?;
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_observation_schedule: Some(ObservationSchedule::new(
            vec![expiry],
            start,
            expiry,
            &TradingCalendar::weekdays(),
        )?),
        ..AccumulatorTerms::new(90.0, 100.0, 1.0, 2.0, start, expiry, start.time_of_day())
    })?;
    let spot = 100.000_04;
    let context = market(spot, start, 0.0, 0.0, 0.0);
    let request = GreeksRequest::new([Greek::Rho, Greek::DividendRho]);
    let engine = QuadratureAccumulatorEngine::default();
    let crossed = engine.price_with_greeks(&option, &context, request)?;
    for greek in [Greek::Rho, Greek::DividendRho] {
        assert_eq!(crossed.status(greek), GreekStatus::StencilUnavailable);
    }
    let smooth = engine.price_with_greeks_with_settings(
        &option,
        &context,
        request,
        NumericalShiftSettings {
            rate_shift: 1e-5,
            ..Default::default()
        },
    )?;
    let years = start.years_until(expiry);
    assert!((smooth.require(Greek::Rho)? - 2.0 * 90.0 * years).abs() < 1e-8);
    assert!((smooth.require(Greek::DividendRho)? + 2.0 * spot * years).abs() < 1e-8);
    Ok(())
}

#[test]
fn deterministic_accumulator_time_bumps_preserve_the_last_purchase() -> Result<()> {
    let expiry = day(1, 7);
    let valuation = expiry.add_micros(-43_200_000_000)?;
    let start = valuation.add_micros(-10_800_000_000)?;
    let option = Accumulator::new(AccumulatorTerms::new(
        100.0,
        110.0,
        1.0,
        1.0,
        start,
        expiry,
        expiry.time_of_day(),
    ))?;
    let rate = 0.1;
    let discount = (-rate * valuation.years_until(expiry)).exp();
    let context = market(110.0 * discount - 0.0001, valuation, 0.0, rate, 0.0);
    let request = GreeksRequest::new([Greek::Theta]);
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    for engine in engines {
        let crossed = engine.price_with_greeks_with_settings(
            &option,
            &context,
            request,
            NumericalShiftSettings {
                time_shift: Some(std::time::Duration::from_secs(3600)),
                ..Default::default()
            },
        )?;
        assert_eq!(
            crossed.status(Greek::Theta),
            GreekStatus::StencilUnavailable
        );
        let smooth = engine.price_with_greeks(&option, &context, request)?;
        assert!((smooth.require(Greek::Theta)? + 100.0 * rate * discount).abs() < 1e-7);
    }
    Ok(())
}

#[test]
fn zero_quantity_fixings_preserve_accumulator_greeks() -> Result<()> {
    let start = day(1, 2);
    let valuation = day(1, 3);
    let expiry = day(1, 6);
    let mut terms =
        AccumulatorTerms::new(100.0, 120.0, 0.0, 2.0, start, expiry, start.time_of_day());
    terms.knock_out_observation_schedule = Some(fixture_schedule(vec![], None));
    let no_history = Accumulator::new(terms.clone())?;
    terms.accumulated_quantity = Some(3.0);
    let option = Accumulator::new(terms)?;
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    let theta = GreeksRequest::new([Greek::Theta]);
    let shifts = NumericalShiftSettings {
        time_shift: Some(std::time::Duration::from_secs(3600)),
        ..Default::default()
    };
    let rate = 0.05;
    let expected_theta = -300.0 * rate * (-rate * valuation.years_until(expiry)).exp();
    for engine in engines {
        for (at, volatility) in [
            (valuation, 0.2),
            (valuation.add_micros(-3_600_000_000)?, 0.0),
        ] {
            let spot = engine.price_with_greeks(
                &option,
                &market(100.0, at, volatility, 0.0, 0.0),
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
            )?;
            assert!((spot.require(Greek::Delta)? - 3.0).abs() < 1e-10);
            assert!(spot.require(Greek::Gamma)?.abs() < 1e-9);
        }
        let time = engine.price_with_greeks_with_settings(
            &option,
            &market(101.0, valuation, 0.0, rate, 0.0),
            theta,
            shifts,
        )?;
        assert!((time.require(Greek::Theta)? - expected_theta).abs() < 1e-7);
        let first_fixing = engine.price_with_greeks_with_settings(
            &no_history,
            &market(101.0, start, 0.0, rate, 0.0),
            theta,
            shifts,
        )?;
        assert_eq!(
            first_fixing.status(Greek::Theta),
            GreekStatus::StencilUnavailable
        );
    }
    Ok(())
}

#[test]
fn quadrature_resolves_drift_shifted_daily_knock_out() -> Result<()> {
    let start = day(1, 1);
    let end = start.add_days(7)?;
    let option = Accumulator::new(AccumulatorTerms {
        calendar: Some(TradingCalendar::all_days()),
        ..terms(end)
    })?;
    let spot = 109.85;
    let rate = 0.1;
    let context = market(spot, start, 1e-6, rate, 0.0);
    let knock_out = start.add_days(5)?;
    // The day-five barrier is over 45 standard deviations below the mean and
    // all earlier knock-outs are negligible. The five accrued units settle then.
    let expected = 5.0 * (spot - 100.0 * (-rate * start.years_until(knock_out)).exp());
    let actual = QuadratureAccumulatorEngine::default().price(&option, &context)?;
    assert!((actual - expected).abs() < 1e-7, "{actual} vs {expected}");
    Ok(())
}

#[test]
fn closed_day_expiry_keeps_accumulator_spot_greeks() -> Result<()> {
    let start = day(1, 3);
    let valuation = day(1, 4);
    let end = day(1, 5);
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_settled: Some(false),
        accumulated_quantity: Some(1.0),
        ..AccumulatorTerms::new(100.0, 120.0, 1.0, 1.0, start, end, start.time_of_day())
    })?;
    let context = market(120.0, valuation, 0.0, 0.03, 0.03);
    let discount = (-0.03 * valuation.years_until(end)).exp();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    for engine in engines {
        let result = engine.price_with_greeks(&option, &context, request)?;
        assert!((result.price() - 20.0 * discount).abs() < 1e-12);
        assert!((result.require(Greek::Delta)? - discount).abs() < 1e-10);
        assert!(result.require(Greek::Gamma)?.abs() < 1e-9);
    }
    Ok(())
}

#[test]
fn expiry_knock_out_without_a_purchase_preserves_accumulator_greeks() -> Result<()> {
    let start = day(1, 6);
    let close = TimeOfDay::new(15, 0, 0, 0)?;
    let expiry = day(1, 7).add_micros(57_600_000_000)?;
    let option = Accumulator::new(AccumulatorTerms {
        accumulated_quantity: Some(3.0),
        knock_out_observation_schedule: Some(fixture_schedule(vec![expiry], None)),
        ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, start, expiry, close)
    })?;
    let valuation = expiry.add_micros(-1_800_000_000)?;
    let years = valuation.years_until(expiry);
    let rate = 0.125;
    let discount = (-rate * years).exp();
    let spot = 110.0 * discount - 1e-6;
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    for engine in engines {
        let at_expiry = engine.price_with_greeks(
            &option,
            &market(110.0, expiry, 0.2, rate, 0.0),
            GreeksRequest::new([Greek::Delta, Greek::Gamma]),
        )?;
        assert!((at_expiry.price() - 30.0).abs() < 1e-12);
        assert!((at_expiry.require(Greek::Delta)? - 3.0).abs() < 1e-10);
        assert!(at_expiry.require(Greek::Gamma)?.abs() < 1e-9);

        let before_expiry = engine.price_with_greeks_with_settings(
            &option,
            &market(spot, valuation, 0.0, rate, 0.0),
            GreeksRequest::new([Greek::Delta, Greek::Rho, Greek::DividendRho]),
            NumericalShiftSettings {
                rate_shift: 0.015_625,
                ..Default::default()
            },
        )?;
        assert!((before_expiry.require(Greek::Delta)? - 3.0).abs() < 1e-10);
        assert!((before_expiry.require(Greek::Rho)? - 300.0 * years * discount).abs() < 1e-10);
        assert!((before_expiry.require(Greek::DividendRho)? + 3.0 * spot * years).abs() < 1e-10);
    }
    Ok(())
}

#[test]
fn early_knock_out_preserves_spot_greeks_when_settlement_timing_has_no_effect() -> Result<()> {
    let start = day(1, 6);
    let valuation = Timestamp::new(day(1, 7).date(), 10, 0, 0, 0)?;
    let expiry = Timestamp::new(valuation.date(), 12, 0, 0, 0)?;
    let option = Accumulator::new(AccumulatorTerms {
        accumulated_quantity: Some(3.0),
        knock_out_settled: Some(false),
        knock_out_observation_schedule: Some(fixture_schedule(vec![valuation], None)),
        ..AccumulatorTerms::new(
            90.0,
            100.0,
            3.0,
            1.0,
            start,
            expiry,
            TimeOfDay::new(15, 0, 0, 0)?,
        )
    })?;
    let empty = option.replace(AccumulatorChanges {
        accumulated_quantity: Some(Some(0.0)),
        ..Default::default()
    })?;
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    for engine in engines {
        for sigma in [0.0, 0.2] {
            let result = engine.price_with_greeks(
                &option,
                &market(100.0, valuation, sigma, 0.0, 0.0),
                request,
            )?;
            assert!((result.price() - 30.0).abs() < 1e-12);
            assert!((result.require(Greek::Delta)? - 3.0).abs() < 1e-10);
            assert!(result.require(Greek::Gamma)?.abs() < 1e-9);
        }
        let zero = engine.price_with_greeks(
            &empty,
            &market(100.0, valuation, 0.2, 0.05, 0.02),
            request,
        )?;
        assert_eq!(zero.price(), 0.0);
        assert_eq!(zero.require(Greek::Delta)?, 0.0);
        assert_eq!(zero.require(Greek::Gamma)?, 0.0);
        let discounted = engine.price_with_greeks(
            &option,
            &market(100.0, valuation, 0.0, 0.05, 0.0),
            request,
        )?;
        assert_eq!(discounted.status(Greek::Delta), GreekStatus::Undefined);
    }
    Ok(())
}

#[test]
fn outstanding_units_require_zero_curve_coverage() -> Result<()> {
    let start = day(1, 3);
    let valuation = start.add_micros(43_200_000_000)?;
    let end = day(1, 4);
    let mut terms = AccumulatorTerms::new(100.0, 130.0, 1.0, 2.0, start, end, start.time_of_day());
    terms.accumulated_quantity = Some(3.0);
    terms.knock_out_settled = Some(false);
    let option = Accumulator::new(terms)?;
    let engines: [&dyn PricingEngine<Accumulator>; 3] = [
        &FiniteDifferenceAccumulatorEngine::default(),
        &QuadratureAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ];
    for volatility in [0.0, 0.2] {
        for (risk_end, dividend_end) in [(valuation, end), (end, valuation), (end, end)] {
            let risk = RateTermStructure::bounded_flat(0.0, start, risk_end)?;
            let dividend = RateTermStructure::bounded_flat(0.0, start, dividend_end)?;
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(risk, dividend, volatility)?,
                105.0,
                valuation,
            )?;
            for engine in engines {
                let value = engine.price(&option, &context);
                if risk_end == end && dividend_end == end {
                    assert_eq!(value?, 15.0);
                } else {
                    assert!(matches!(value, Err(Error::InvalidInput(_))));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn termination_history_is_required_after_prior_knock_out_observations() -> Result<()> {
    let start = day(1, 6);
    let end = day(1, 10);
    let mut terms = AccumulatorTerms::new(100.0, 110.0, 1.0, 1.0, start, end, start.time_of_day());
    terms.accumulated_quantity = Some(2.0);

    let option = Accumulator::new(terms)?;
    assert_eq!(option.knock_out_settled(), None);
    let active = option.replace(AccumulatorChanges {
        knock_out_settled: Some(Some(false)),
        ..Default::default()
    })?;
    let settled = option.replace(AccumulatorChanges {
        knock_out_settled: Some(Some(true)),
        ..Default::default()
    })?;
    assert_eq!(
        active.replace(AccumulatorChanges {
            knock_out_settled: Some(None),
            ..Default::default()
        })?,
        option
    );
    assert_eq!(active.knock_out_settled(), Some(false));
    assert_eq!(settled.knock_out_settled(), Some(true));
    let context = market(105.0, day(1, 8), 0.0, 0.0, 0.0);
    for engine in [
        &QuadratureAccumulatorEngine::default() as &dyn PricingEngine<Accumulator>,
        &FiniteDifferenceAccumulatorEngine::default(),
        &MonteCarloAccumulatorEngine::default(),
    ] {
        assert!(matches!(
            engine.price(&option, &context),
            Err(Error::MissingHistory(_))
        ));
        assert_eq!(engine.price(&active, &context)?, 25.0);
        assert_eq!(engine.price(&settled, &context)?, 0.0);
        let initial = context.replace(PricingContextChanges {
            valuation_time: Some(start),
            ..Default::default()
        })?;
        assert!(
            engine
                .price(
                    &option.replace(AccumulatorChanges {
                        accumulated_quantity: Some(None),
                        ..Default::default()
                    })?,
                    &initial
                )
                .is_ok()
        );
        assert!(matches!(
            engine.price(&settled, &initial),
            Err(Error::InvalidInput(_))
        ));
        let no_knock_out = option.replace(AccumulatorChanges {
            knock_out_observation_schedule: Some(Some(fixture_schedule(vec![], None))),
            accumulated_quantity: Some(Some(2.0)),
            knock_out_settled: Some(None),
            ..Default::default()
        })?;
        assert_eq!(engine.price(&no_knock_out, &context)?, 25.0);
    }
    Ok(())
}
fn market(spot: f64, at: Timestamp, sigma: f64, rate: f64, dividend: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, sigma).unwrap(),
        spot,
        at,
    )
    .unwrap()
}

struct TerminalReference;
impl PricingEngine<Accumulator> for TerminalReference {
    fn price(&self, option: &Accumulator, context: &PricingContext) -> Result<f64> {
        let lower = |level| -> Result<f64> {
            let cash = DigitalOption::cash_or_nothing(
                OptionType::Put,
                level,
                option.strike(),
                option.effective_time(),
                option.expiry_time(),
            )?;
            let asset = DigitalOption::asset_or_nothing(
                OptionType::Put,
                level,
                option.effective_time(),
                option.expiry_time(),
            )?;
            Ok(AnalyticDigitalEngine.price(&asset, context)?
                - AnalyticDigitalEngine.price(&cash, context)?)
        };
        let model = context.model_parameters().as_bsm().unwrap();
        let fixed = option.accumulated_quantity().unwrap()
            * (context.spot_price()
                * model
                    .dividend_curve()
                    .factor(context.valuation_time(), option.expiry_time())?
                - option.strike()
                    * model
                        .risk_free_curve()
                        .factor(context.valuation_time(), option.expiry_time())?);
        let purchase = if option.knock_out_level() > option.strike() {
            lower(option.knock_out_level())?
                + (option.acceleration_factor() - 1.0) * lower(option.strike())?
        } else {
            option.acceleration_factor() * lower(option.knock_out_level())?
        };
        Ok(fixed + option.daily_quantity() * purchase)
    }
}

#[test]
fn single_observation_matches_terminal_digital_portfolio_without_grid_error() {
    let minimal = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 4,
        integration_standard_deviations: 0.1,
    })
    .unwrap();
    for knock_out in [90.0, 100.0, 110.0] {
        for acceleration in [0.0, 1.0, 2.0] {
            let option = Accumulator::new(AccumulatorTerms {
                knock_out_level: knock_out,
                acceleration_factor: acceleration,
                accumulated_quantity: Some(3.0),
                ..terms(day(1, 6))
            })
            .unwrap();
            for spot in [80.0, 100.0, 120.0] {
                let context = market(
                    spot,
                    Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
                    0.6,
                    -0.02,
                    0.03,
                );
                let value = QuadratureAccumulatorEngine::default()
                    .price(&option, &context)
                    .unwrap();
                let expected = TerminalReference.price(&option, &context).unwrap();
                assert!(
                    (value - expected).abs() < 1e-9,
                    "ko={knock_out} acceleration={acceleration} spot={spot}: {value} != {expected}"
                );
                assert_eq!(minimal.price(&option, &context).unwrap(), value);
            }
        }
    }
    let option = Accumulator::new(AccumulatorTerms {
        accumulated_quantity: Some(3.0),
        ..terms(day(1, 6))
    })
    .unwrap();
    let valuation = day(1, 6).add_micros(-1_000_000).unwrap();
    let context = market(100.0, valuation, 0.2, 0.04, 0.01);
    let value = QuadratureAccumulatorEngine::default()
        .price(&option, &context)
        .unwrap();
    let expected = TerminalReference.price(&option, &context).unwrap();
    assert!((value - expected).abs() < 1e-9);
}

#[test]
fn history_replacement_owns_validated_values_and_preserves_terms() {
    let option = Accumulator::new(terms(day(2, 3))).unwrap();
    assert_eq!(option.accumulated_quantity().unwrap(), 0.0);
    let seasoned = option
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(seasoned.accumulated_quantity().unwrap(), 3.0);
    assert_eq!(
        seasoned
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(0.0)),
                ..Default::default()
            })
            .unwrap(),
        option
    );
    for invalid in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            seasoned
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(Some(invalid)),
                    ..Default::default()
                })
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert_eq!(seasoned.accumulated_quantity().unwrap(), 3.0);
    }
    assert_eq!(option.strike(), 100.0);
    assert_eq!(option.knock_out_level(), 110.0);
    assert_eq!(option.daily_quantity(), 1.0);
    assert_eq!(option.acceleration_factor(), 2.0);
    assert_eq!(option.effective_time(), day(1, 1));
    assert_eq!(option.expiry_time(), day(2, 3));
}

#[test]
fn validation_categories_and_order_preserve_accepted_degenerate_terms() {
    for invalid in [-1.0, f64::NAN, f64::INFINITY] {
        for (field, name) in [
            "strike",
            "knock_out_level",
            "daily_quantity",
            "acceleration_factor",
            "accumulated_quantity",
        ]
        .into_iter()
        .enumerate()
        {
            let mut t = terms(day(1, 1));
            match field {
                0 => t.strike = invalid,
                1 => t.knock_out_level = invalid,
                2 => t.daily_quantity = invalid,
                3 => t.acceleration_factor = invalid,
                _ => t.accumulated_quantity = Some(invalid),
            }
            let error = Accumulator::new(t).unwrap_err();
            assert!(matches!(error, Error::InvalidInput(_)));
            assert!(error.to_string().contains(name), "{name}: {error}");
        }
    }
    let mut t = terms(day(1, 1));
    t.daily_quantity = 0.0;
    t.acceleration_factor = 0.0;
    assert!(Accumulator::new(t.clone()).is_ok());
    t.expiry_time = Date::new(2024, 12, 31).unwrap().start_of_day();
    assert!(matches!(
        Accumulator::new(t.clone()).unwrap_err(),
        Error::InvalidInput(_)
    ));
    t.strike = 0.0;
    assert!(matches!(
        Accumulator::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn settlement_and_current_purchase_preserve_exact_thresholds_and_timing() {
    let option = Accumulator::new(terms(day(1, 6)))
        .unwrap()
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    let engine = QuadratureAccumulatorEngine::default();
    for (spot, quantity) in [
        (90.0, 5.0),
        (100.0, 4.0),
        (109.0, 4.0),
        (110.0, 3.0),
        (111.0, 3.0),
        (f64::from_bits(100.0_f64.to_bits() - 1), 5.0),
        (f64::from_bits(100.0_f64.to_bits() + 1), 4.0),
        (f64::from_bits(110.0_f64.to_bits() - 1), 4.0),
        (f64::from_bits(110.0_f64.to_bits() + 1), 3.0),
    ] {
        let context = market(spot, day(1, 6), 0.2, 0.04, 0.01);
        assert_eq!(
            engine.price(&option, &context).unwrap(),
            quantity * (spot - 100.0)
        );
        let result = engine
            .price_with_greeks(&option, &context, GreeksRequest::all())
            .unwrap();
        assert_eq!(result.get(Greek::Theta), None);
        assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
        if (spot - 100.0).abs() <= 0.01 || (spot - 110.0).abs() <= 0.01 {
            assert_eq!(result.get(Greek::Delta), None);
        } else {
            assert!((result.require(Greek::Delta).unwrap() - quantity).abs() < 1e-10);
        }
    }
    for spot in [90.0, 100.0, 109.0] {
        let context = market(spot, day(1, 3), 0.2, 0.04, 0.01);
        let updated = option
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(if spot < 100.0 { 5.0 } else { 4.0 })),
                ..Default::default()
            })
            .unwrap();
        assert!(
            (engine.price(&option, &context).unwrap()
                - TerminalReference.price(&updated, &context).unwrap())
            .abs()
                < 1e-9
        );
    }
    assert_eq!(
        engine
            .price(&option, &market(110.0, day(1, 2), 0.2, 0.04, 0.01))
            .unwrap(),
        30.0
    );
    for at in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        Timestamp::new(day(1, 6).date(), 0, 0, 0, 1).unwrap(),
    ] {
        assert!(matches!(
            engine
                .price(&option, &market(100.0, at, 0.2, 0.04, 0.01))
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let huge = option
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(f64::MAX)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine
            .price(&huge, &market(111.0, day(1, 6), 0.2, 0.04, 0.01))
            .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    assert!(matches!(
        engine
            .price(
                &option,
                &market(
                    100.0,
                    Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
                    1e308,
                    0.04,
                    0.01
                )
            )
            .unwrap_err(),
        Error::ComputationFailure(_)
    ));
}

#[test]
fn two_observations_match_independent_conditional_terminal_portfolio() {
    let engine = QuadratureAccumulatorEngine::default();
    let fine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        integration_standard_deviations: 10.0,
    })
    .unwrap();
    for ko in [95.0, 100.0, 110.0] {
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_level: ko,
            accumulated_quantity: Some(3.0),
            ..terms(day(1, 3))
        })
        .unwrap();
        let context = market(
            100.25,
            Timestamp::new(day(1, 1).date(), 12, 0, 0, 0).unwrap(),
            0.6,
            -0.02,
            0.03,
        );
        let time: f64 = 0.5 / 365.0;
        let width = 0.6 * time.sqrt();
        let drift = (-0.02 - 0.03 - 0.5 * 0.6 * 0.6) * time;
        let z = |level: f64| ((level / 100.25).ln() - drift) / width;
        let mut breaks = vec![-12.0, z(100.0), z(ko), 12.0];
        breaks.retain(|v| (-12.0..=12.0).contains(v));
        breaks.sort_by(f64::total_cmp);
        breaks.dedup();
        let integrand = |z: f64, side: f64| {
            let spot = 100.25 * (drift + width * z).exp();
            let value = if side >= ko {
                3.0 * (spot - 100.0)
            } else {
                let quantity = 3.0 + if side < 100.0 { 2.0 } else { 1.0 };
                TerminalReference
                    .price(
                        &option
                            .replace(AccumulatorChanges {
                                accumulated_quantity: Some(Some(quantity)),
                                ..Default::default()
                            })
                            .unwrap(),
                        &market(spot, day(1, 2), 0.6, -0.02, 0.03),
                    )
                    .unwrap()
            };
            value * (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt()
        };
        let mut reference = 0.0;
        for edges in breaks.windows(2) {
            let step = (edges[1] - edges[0]) / 4096.0;
            let side = 100.25 * (drift + width * edges[0].midpoint(edges[1])).exp();
            let mut sum = integrand(edges[0], side) + integrand(edges[1], side);
            for i in 1..4096 {
                sum += if i % 2 == 0 { 2.0 } else { 4.0 }
                    * integrand(edges[0] + f64::from(i) * step, side);
            }
            reference += sum * step / 3.0;
        }
        reference *= (0.02 * time).exp();
        let value = engine.price(&option, &context).unwrap();
        let refined = fine.price(&option, &context).unwrap();
        assert!(
            (value - reference).abs() < 2e-5,
            "{ko}: {value} != {reference}"
        );
        assert!(
            (refined - reference).abs() < 2e-6,
            "{ko}: {refined} != {reference}"
        );
    }
}

#[test]
fn affine_history_zero_limits_and_tiny_volatility_tails() {
    let engine = QuadratureAccumulatorEngine::default();
    let option = Accumulator::new(terms(day(2, 3))).unwrap();
    let at = Timestamp::new(day(1, 1).date(), 12, 0, 0, 0).unwrap();
    let context = market(90.0, at, 0.2, 0.04, 0.01);
    let values = [0.0, 3.0, 6.0].map(|q| {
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
    assert!((values[2] - values[1] - (values[1] - values[0])).abs() < 1e-10);
    let inactive = Accumulator::new(AccumulatorTerms {
        daily_quantity: 0.0,
        ..terms(day(2, 3))
    })
    .unwrap();
    assert_eq!(engine.price(&inactive, &context).unwrap(), 0.0);
    let zero_carry = market(90.0, at, 0.2, 0.0, 0.0);
    assert_eq!(
        engine
            .price(
                &inactive
                    .replace(AccumulatorChanges {
                        accumulated_quantity: Some(Some(3.0)),
                        ..Default::default()
                    })
                    .unwrap(),
                &zero_carry
            )
            .unwrap(),
        -30.0
    );
    for (spot, expected) in [(90.0, -490.0), (120.0, 60.0)] {
        let tiny = market(spot, at, 1e-8, 0.0, 0.0);
        assert!(
            (engine
                .price(
                    &option
                        .replace(AccumulatorChanges {
                            accumulated_quantity: Some(Some(3.0)),
                            ..Default::default()
                        })
                        .unwrap(),
                    &tiny
                )
                .unwrap()
                - expected)
                .abs()
                < 1e-9
        );
    }
    std::thread::scope(|scope| {
        let other = scope.spawn(|| engine.price(&option, &context).unwrap());
        assert_eq!(
            engine.price(&option, &context).unwrap(),
            other.join().unwrap()
        );
    });
}

#[test]
fn discounted_low_tail_scales_with_daily_quantity() {
    let engine = QuadratureAccumulatorEngine::default();
    let context = market(
        90.0,
        Timestamp::new(day(1, 1).date(), 12, 0, 0, 0).unwrap(),
        0.2,
        0.05,
        0.05,
    );
    let option = Accumulator::new(AccumulatorTerms {
        daily_quantity: 10.0,
        acceleration_factor: 1.0,
        ..terms(day(1, 6))
    })
    .unwrap();
    let actual = engine.price(&option, &context).unwrap();
    // Three purchases settle at expiry. Knock-out is over nine standard deviations away.
    let reference = -300.0 * (-0.05_f64 * 4.5 / 365.0).exp();
    assert!((actual / reference - 1.0).abs() < 1e-12);
    let smaller = Accumulator::new(AccumulatorTerms {
        daily_quantity: 1.0,
        acceleration_factor: 1.0,
        ..terms(day(1, 6))
    })
    .unwrap();
    assert!((actual / engine.price(&smaller, &context).unwrap() - 10.0).abs() < 1e-12);
}

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "test counts are within exact f64 integer precision."
)]
fn spatial_and_domain_convergence_meet_accuracy_targets() {
    let engines = [
        QuadratureAccumulatorEngine::default(),
        QuadratureAccumulatorEngine::new(QuadratureSettings {
            asset_step_count: 1024,
            integration_standard_deviations: 8.0,
        })
        .unwrap(),
        QuadratureAccumulatorEngine::new(QuadratureSettings {
            asset_step_count: 1024,
            integration_standard_deviations: 10.0,
        })
        .unwrap(),
    ];
    let end = day(2, 3);
    let option = Accumulator::new(AccumulatorTerms {
        knock_out_level: 150.0,
        acceleration_factor: 1.0,
        accumulated_quantity: Some(3.0),
        calendar: Some(TradingCalendar::all_days()),
        ..terms(end)
    })
    .unwrap();
    let context = market(
        120.0,
        Timestamp::new(day(1, 1).date(), 12, 0, 0, 0).unwrap(),
        0.6,
        -0.02,
        0.01,
    );
    let observations = ObservationSchedule::fixed_interval(
        day(1, 2),
        end,
        1,
        option.calendar(),
        day(1, 2).time_of_day(),
    )
    .unwrap()
    .len();
    let exposure = 100.0 * (3.0 + observations as f64);
    let [base, fine, wide] = engines.map(|engine| engine.price(&option, &context).unwrap());
    assert!((base - fine).abs() / exposure <= 1e-6, "{base} != {fine}");
    assert!((fine - wide).abs() / exposure <= 1e-6, "{fine} != {wide}");
}

#[test]
fn refined_daily_accumulator_with_distant_knock_out_matches_unmonitored_limit() -> Result<()> {
    let start = day(1, 1);
    let engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 2048,
        ..Default::default()
    })?;
    for (barrier, days, sigma, rate, dividend) in [
        (180.0, 365, 0.04, 0.05, 0.02),
        (160.0, 90, 0.008, 0.01, 0.01),
    ] {
        let option = Accumulator::new(AccumulatorTerms {
            calendar: Some(TradingCalendar::all_days()),
            ..AccumulatorTerms::new(
                100.0,
                barrier,
                1.0,
                2.0,
                start,
                start.add_days(days)?,
                start.time_of_day(),
            )
        })?;
        let unmonitored = option.replace(AccumulatorChanges {
            knock_out_observation_schedule: Some(Some(fixture_schedule(
                vec![],
                Some(option.calendar()),
            ))),
            ..Default::default()
        })?;
        let context = market(100.0, start, sigma, rate, dividend);
        let value = engine.price(&option, &context)?;
        let limit = engine.price(&unmonitored, &context)?;
        // Both barriers are more than thirteen terminal deviations above the forward.
        assert!((value - limit).abs() < 1e-4, "{value} != {limit}");
    }
    Ok(())
}

struct Scalar(QuadratureAccumulatorEngine);
impl PricingEngine<Accumulator> for Scalar {
    fn price(&self, option: &Accumulator, context: &PricingContext) -> Result<f64> {
        self.0.price(option, context)
    }
}

#[test]
fn greeks_match_terminal_reference_and_cached_prices_match_scalar_repricing() {
    let option = Accumulator::new(terms(day(1, 6)))
        .unwrap()
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    let context = market(
        101.5,
        Timestamp::new(day(1, 4).date(), 12, 0, 0, 0).unwrap(),
        0.6,
        0.04,
        0.01,
    );
    let engine = QuadratureAccumulatorEngine::default();
    let shifts = NumericalShiftSettings {
        spot_shift: Some(0.2),
        volatility_shift: Some(0.001),
        rate_shift: 0.001,
        ..Default::default()
    };
    let actual =
        kiyosi::numerical_greeks(&engine, &option, &context, GreeksRequest::all(), shifts).unwrap();
    let reference = numerical_greeks(
        &TerminalReference,
        &option,
        &context,
        GreeksRequest::all(),
        shifts,
    )
    .unwrap();
    for greek in Greek::ALL {
        let expected = reference.require(greek).unwrap();
        assert!(
            (actual.require(greek).unwrap() - expected).abs() < 1e-7 + 1e-5 * expected.abs(),
            "{greek:?}"
        );
    }
    let option = Accumulator::new(terms(day(1, 20)))
        .unwrap()
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    let engine = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 128,
        ..Default::default()
    })
    .unwrap();
    for at in [
        Timestamp::new(day(1, 4).date(), 12, 0, 0, 0).unwrap(),
        Timestamp::new(day(1, 5).date(), 23, 59, 59, 0).unwrap(),
        day(1, 6),
    ] {
        for spot in [90.0, 100.0, 100.25, 109.9, 110.0] {
            let context = market(spot, at, 0.3, -0.02, 0.01);
            let actual =
                kiyosi::numerical_greeks(&engine, &option, &context, GreeksRequest::all(), shifts)
                    .unwrap();
            let scalar = numerical_greeks(
                &Scalar(engine),
                &option,
                &context,
                GreeksRequest::all(),
                shifts,
            )
            .unwrap();
            assert_eq!(actual, scalar);
        }
    }
}

#[test]
fn analytic_availability_and_implied_volatility_follow_shared_contract() {
    let engine = QuadratureAccumulatorEngine::default();
    let option = Accumulator::new(terms(day(2, 3)))
        .unwrap()
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    let boundary = market(100.0, day(1, 2), 0.2, 0.04, 0.01);
    let result = engine
        .price_with_greeks(&option, &boundary, GreeksRequest::all())
        .unwrap();
    for greek in [
        Greek::Delta,
        Greek::Gamma,
        Greek::Speed,
        Greek::Theta,
        Greek::Charm,
        Greek::Color,
        Greek::Vanna,
        Greek::Zomma,
    ] {
        assert!(result.get(greek).is_none());
    }
    assert!(result.get(Greek::Vega).is_some());
    assert!(result.get(Greek::Rho).is_some());
    let option = Accumulator::new(terms(day(1, 6)))
        .unwrap()
        .replace(AccumulatorChanges {
            accumulated_quantity: Some(Some(3.0)),
            ..Default::default()
        })
        .unwrap();
    let context = market(
        100.0,
        Timestamp::new(day(1, 3).date(), 12, 0, 0, 0).unwrap(),
        0.4,
        0.04,
        0.01,
    );
    let quote = engine.price(&option, &context).unwrap();
    let settings = ImpliedVolatilitySettings::new(0.2, 0.6);
    assert!(
        (implied_volatility(&engine, &option, &context, quote, settings).unwrap() - 0.4).abs()
            < 1e-6
    );
    assert_eq!(engine.price(&option, &context).unwrap(), quote);
    for (option, context) in [
        (option.clone(), market(110.0, day(1, 3), 0.2, 0.04, 0.01)),
        (option.clone(), market(100.0, day(1, 6), 0.2, 0.04, 0.01)),
        (
            Accumulator::new(AccumulatorTerms {
                daily_quantity: 0.0,
                ..terms(day(1, 6))
            })
            .unwrap()
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(3.0)),
                ..Default::default()
            })
            .unwrap(),
            market(90.0, day(1, 3), 0.2, 0.0, 0.0),
        ),
    ] {
        let quote = engine.price(&option, &context).unwrap();
        assert!(matches!(
            implied_volatility(&engine, &option, &context, quote, settings).unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    let curve =
        RateTermStructure::new(day(1, 1), vec![day(1, 6), day(2, 3)], vec![0.995, 0.99]).unwrap();
    let curved = boundary
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(curve, 0.01, 0.2)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine
            .price_with_greeks(&option, &curved, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));

    for settings in [
        QuadratureSettings {
            asset_step_count: 3,
            ..Default::default()
        },
        QuadratureSettings {
            integration_standard_deviations: 0.0,
            ..Default::default()
        },
        QuadratureSettings {
            integration_standard_deviations: f64::INFINITY,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            QuadratureAccumulatorEngine::new(settings).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
}

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "test counts are within exact f64 integer precision."
)]
fn greeks_converge_under_spatial_refinement_and_smaller_bumps() {
    let normal = QuadratureAccumulatorEngine::default();
    let refined = QuadratureAccumulatorEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        ..Default::default()
    })
    .unwrap();
    let at = Timestamp::new(day(1, 4).date(), 12, 0, 0, 0).unwrap();
    let end = day(2, 3);
    let option = Accumulator::new(AccumulatorTerms {
        accumulated_quantity: Some(3.0),
        ..terms(end)
    })
    .unwrap();
    let context = market(100.25, at, 0.2, 0.04, 0.01);
    let base = normal
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let fine = refined
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let smaller = kiyosi::numerical_greeks(
        &refined,
        &option,
        &context,
        GreeksRequest::all(),
        NumericalShiftSettings {
            spot_shift: Some(0.005),
            volatility_shift: Some(0.00005),
            rate_shift: 0.00005,
            ..Default::default()
        },
    )
    .unwrap();
    let observations = ObservationSchedule::fixed_interval(
        day(1, 5),
        end,
        1,
        option.calendar(),
        (day(1, 5)).time_of_day(),
    )
    .unwrap()
    .len();
    let exposure = 100.0 * (3.0 + observations as f64 * option.acceleration_factor());
    for (greek, order, absolute, relative) in [
        (Greek::Delta, 1, 1e-6, 0.005),
        (Greek::Gamma, 2, 1e-5, 0.01),
        (Greek::Vega, 0, 1e-8, 0.005),
        (Greek::Rho, 0, 1e-8, 0.005),
        (Greek::Theta, 0, 1e-8, 0.02),
        (Greek::Speed, 3, 1e-4, 0.05),
        (Greek::Vanna, 1, 1e-7, 0.05),
        (Greek::Charm, 1, 1e-7, 0.05),
        (Greek::Zomma, 2, 1e-6, 0.05),
        (Greek::Color, 2, 1e-6, 0.05),
    ] {
        let scale = 100.0_f64.powi(order) / exposure;
        let expected = fine.require(greek).unwrap() * scale;
        let limit = absolute + relative * expected.abs();
        for result in [&base, &smaller] {
            assert!(
                (result.require(greek).unwrap() * scale - expected).abs() <= limit,
                "{greek:?}"
            );
        }
    }
}

#[test]
fn unknown_history_requires_an_explicit_quantity_after_a_prior_observation() {
    let engine = QuadratureAccumulatorEngine::default();
    for start in [day(1, 2), day(1, 4)] {
        let mut terms = AccumulatorTerms::new(
            90.0,
            150.0,
            1.0,
            2.0,
            start,
            day(1, 7),
            (day(1, 7)).time_of_day(),
        );
        terms.knock_out_settled = Some(false);

        let option = Accumulator::new(terms).unwrap();
        assert_eq!(option.accumulated_quantity(), None);
        let first = if start == day(1, 4) { day(1, 6) } else { start };
        let current = market(100.0, first, 0.2, 0.0, 0.0);
        assert!(engine.price(&option, &current).is_ok());
        let positive = option
            .replace(AccumulatorChanges {
                accumulated_quantity: Some(Some(3.0)),
                ..Default::default()
            })
            .unwrap();
        for valuation in [start, first] {
            assert!(matches!(
                engine.price(&positive, &market(100.0, valuation, 0.2, 0.0, 0.0)),
                Err(Error::InvalidInput(_))
            ));
        }
        let prior = current
            .replace(PricingContextChanges {
                valuation_time: Some(Timestamp::new(first.date(), 12, 0, 0, 0).unwrap()),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&option, &prior),
            Err(Error::MissingHistory(_))
        ));
        assert!(
            engine
                .price(
                    &option
                        .replace(AccumulatorChanges {
                            accumulated_quantity: Some(Some(0.0)),
                            ..Default::default()
                        })
                        .unwrap(),
                    &prior
                )
                .is_ok()
        );
        let expiry = market(100.0, day(1, 7), 0.2, 0.0, 0.0);
        assert!(matches!(
            engine.price(&option, &expiry),
            Err(Error::MissingHistory(_))
        ));
        assert_eq!(
            engine
                .price(
                    &option
                        .replace(AccumulatorChanges {
                            accumulated_quantity: Some(Some(0.0)),
                            ..Default::default()
                        })
                        .unwrap(),
                    &expiry
                )
                .unwrap(),
            10.0
        );
        assert_eq!(
            engine
                .price(
                    &option
                        .replace(AccumulatorChanges {
                            accumulated_quantity: Some(Some(10.0)),
                            ..Default::default()
                        })
                        .unwrap(),
                    &expiry
                )
                .unwrap(),
            110.0
        );
        assert_eq!(
            option
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(Some(10.0)),
                    ..Default::default()
                })
                .unwrap()
                .replace(AccumulatorChanges {
                    accumulated_quantity: Some(None),
                    ..Default::default()
                })
                .unwrap(),
            option
        );
    }
}
