use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use kiyosi::engines::{FiniteDifferenceEngine, FiniteDifferenceSettings, VanillaBatchEngine};
use kiyosi::*;

fn instant(year: i32, month: u32, day: u32, hour: u32) -> Timestamp {
    Timestamp::new(Date::new(year, month, day).unwrap(), hour, 0, 0, 0).unwrap()
}

#[test]
fn barrier_rate_bumps_preserve_the_weekend_fixing_branch() -> Result<()> {
    let start = instant(2025, 1, 4, 0);
    let fixing = start.add_days(1)?;
    let expiry = start.add_days(3)?;
    let option = BarrierOption::new(BarrierOptionTerms {
        rebate: 5.0,
        rebate_timing: RebateTiming::AtHit,
        observation_schedule: Some(ObservationSchedule::new(
            vec![fixing],
            start,
            expiry,
            &TradingCalendar::all_days(),
        )?),
        ..BarrierOptionTerms::new(
            OptionType::Call,
            90.0,
            start,
            expiry,
            100.0,
            BarrierType::UpAndOut,
        )
    })?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let market = PricingContext::new(model, 100.000_02, start)?;
    let engine = FiniteDifferenceBarrierEngine::default();
    let request = GreeksRequest::new([Greek::Rho, Greek::DividendRho]);
    let crossed = engine.price_with_greeks(&option, &market, request)?;
    assert_eq!(crossed.price(), 5.0);
    for greek in [Greek::Rho, Greek::DividendRho] {
        assert_eq!(crossed.status(greek), GreekStatus::StencilUnavailable);
    }
    let smooth = engine.price_with_greeks_with_settings(
        &option,
        &market,
        request,
        NumericalShiftSettings {
            rate_shift: 1e-5,
            ..Default::default()
        },
    )?;
    assert!((smooth.require(Greek::Rho)? + 5.0 / 365.0).abs() < 1e-9);
    assert_eq!(smooth.require(Greek::DividendRho)?, 0.0);
    Ok(())
}

#[test]
fn all_days_clock_keeps_long_expiry_strike_batch_within_budget() -> Result<()> {
    let start = instant(2025, 1, 1, 0);
    let expiry = instant(2065, 1, 1, 0);
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, expiry)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.03,
        0.02,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::all_days()),
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceVanillaEngine::new(FiniteDifferenceSettings {
        asset_step_count: 80_000,
        time_step_count: 2,
        ..Default::default()
    })?;
    assert_eq!(
        engine.price_strikes(&option, &market, &[100.0])?,
        [engine.price(&option, &market)?]
    );
    Ok(())
}

#[test]
fn fd_rejects_pre_effective_valuations_before_calendar_search() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let calendar = TradingCalendar::new(
        {
            let calls = Arc::clone(&calls);
            move |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                false
            }
        },
        252,
    )?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.05,
        0.02,
        0.2,
        VarianceTimeConvention::Business(calendar),
    )?;
    let start = instant(2026, 1, 1, 0);
    let expiry = start.add_days(7)?;
    let context = PricingContext::new(model, 100.0, start.add_days(-1)?)?;
    let american = AmericanOption::new(OptionType::Call, 100.0, start, expiry)?;
    let barrier = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        expiry,
        80.0,
        BarrierType::DownAndOut,
    ))?;
    let binary = BinaryBarrierOption::cash(
        BinaryBarrierTerms::new(
            OptionType::Call,
            100.0,
            start,
            expiry,
            80.0,
            BarrierType::DownAndOut,
        ),
        10.0,
    )?;
    let snowball = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.06,
        start,
        expiry,
        vec![SnowballObservation::new(expiry, 110.0, 0.08)?],
        TradingCalendar::weekdays(),
    ))?;
    let assert_rejected = |product: &str, price| {
        assert!(
            matches!(price, Err(Error::InvalidInput(message)) if message == "valuation outside contract life"),
            "{product} must reject a pre-effective valuation"
        );
        assert_eq!(
            calls.load(Ordering::Relaxed),
            0,
            "{product} must reject before consulting the variance calendar"
        );
    };
    assert_rejected(
        "American",
        FiniteDifferenceVanillaEngine::default().price(&american, &context),
    );
    assert_rejected(
        "barrier",
        FiniteDifferenceBarrierEngine::default().price(&barrier, &context),
    );
    assert_rejected(
        "binary barrier",
        FiniteDifferenceBinaryBarrierEngine::default().price(&binary, &context),
    );
    assert_rejected(
        "Snowball",
        FiniteDifferenceAutocallableEngine::default().price(&snowball, &context),
    );
    Ok(())
}

#[test]
fn business_time_counts_fractional_trading_dates_with_fixed_basis() {
    let friday = instant(2026, 11, 13, 12);
    let monday = instant(2026, 11, 16, 12);
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    assert!((clock.year_fraction(friday, monday).unwrap() - 1.0 / 261.0).abs() < 1e-15);
    assert!((clock.year_fraction(monday, friday).unwrap() + 1.0 / 261.0).abs() < 1e-15);
    assert_eq!(clock.year_fraction(friday, friday).unwrap(), 0.0);
    let micro = friday.add_micros(1).unwrap();
    let expected = 1.0 / (86_400_000_000.0 * 261.0);
    assert!((clock.year_fraction(friday, micro).unwrap() / expected - 1.0).abs() < 1e-14);
    let weekend = instant(2026, 11, 14, 0);
    assert_eq!(
        clock
            .year_fraction(weekend, weekend.add_days(2).unwrap())
            .unwrap(),
        0.0
    );
    let leap_start = instant(2024, 2, 28, 12);
    let leap_end = instant(2024, 3, 1, 12);
    assert!(
        (VarianceTimeConvention::default()
            .year_fraction(leap_start, leap_end)
            .unwrap()
            - 2.0 / 365.0)
            .abs()
            < 1e-15
    );
    let all_days = VarianceTimeConvention::Business(TradingCalendar::all_days());
    assert!((all_days.year_fraction(leap_start, leap_end).unwrap() - 2.0 / 365.0).abs() < 1e-15);
    let year_end = instant(2025, 12, 31, 12);
    let next_year = year_end.add_days(1).unwrap();
    let amended = TradingCalendar::custom(
        TradingCalendar::weekdays(),
        vec![year_end.date()],
        vec![],
        Some(243),
    )
    .unwrap();
    assert!(
        (VarianceTimeConvention::Business(amended)
            .year_fraction(year_end, next_year)
            .unwrap()
            - 0.5 / 243.0)
            .abs()
            < 1e-15
    );
}

#[test]
fn all_days_365_matches_natural_clock_for_constant_surface() -> Result<()> {
    let start = instant(2026, 11, 13, 12);
    let end = start.add_days(3)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let surface =
        LocalVolatilitySurface::new(vec![start, end], vec![50.0, 150.0], vec![vec![0.3; 2]; 2])?;
    let natural = LocalVolatilityParameters::new(0.07, 0.02, surface)?;
    let business = natural.replace(LocalVolatilityParameterChanges {
        variance_time_convention: Some(VarianceTimeConvention::Business(
            TradingCalendar::all_days(),
        )),
        ..Default::default()
    })?;
    let engine = FiniteDifferenceVanillaEngine::default();
    let expected = engine.price(&option, &PricingContext::new(natural, 100.0, start)?)?;
    let actual = engine.price(&option, &PricingContext::new(business, 100.0, start)?)?;
    assert!((actual - expected).abs() <= 1e-10, "{actual} != {expected}");
    Ok(())
}

#[test]
fn all_days_365_matches_natural_clock_for_finite_difference_theta() -> Result<()> {
    let start = instant(2025, 1, 1, 0);
    let end = start.add_days(365)?;
    let natural = BlackScholesMertonParameters::new(0.05, 0.02, 0.04)?;
    let business = natural.replace(BlackScholesMertonParameterChanges {
        variance_time_convention: Some(VarianceTimeConvention::Business(
            TradingCalendar::all_days(),
        )),
        ..Default::default()
    })?;
    let vanilla = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end)?;
    let settings = FiniteDifferenceSettings {
        asset_step_count: 80,
        time_step_count: 80,
        ..Default::default()
    };
    let vanilla_engine = FiniteDifferenceVanillaEngine::new(settings)?;
    let digital_engine = FiniteDifferenceDigitalEngine::new(settings)?;
    let request = GreeksRequest::new([Greek::Theta]);
    let theta = |model| -> Result<[f64; 2]> {
        let context = PricingContext::new(model, 100.0, start)?;
        Ok([
            vanilla_engine
                .price_with_greeks(&vanilla, &context, request)?
                .require(Greek::Theta)?,
            digital_engine
                .price_with_greeks(&digital, &context, request)?
                .require(Greek::Theta)?,
        ])
    };
    for ((expected, actual), product) in theta(natural)?
        .into_iter()
        .zip(theta(business)?)
        .zip(["vanilla", "digital"])
    {
        assert!(
            (actual - expected).abs() <= 1e-10,
            "{product}: {actual} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn all_days_365_matches_natural_clock_for_barriers_and_continuations() -> Result<()> {
    let start = instant(2025, 1, 1, 0);
    let end = start.add_days(365)?;
    let natural = BlackScholesMertonParameters::new(0.05, 0.02, 1.0)?;
    let business = natural.replace(BlackScholesMertonParameterChanges {
        variance_time_convention: Some(VarianceTimeConvention::Business(
            TradingCalendar::all_days(),
        )),
        ..Default::default()
    })?;
    let natural = PricingContext::new(natural, 100.0, start)?;
    let business = PricingContext::new(business, 100.0, start)?;
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        end,
        80.0,
        BarrierType::DownAndOut,
    ))?;
    let barrier = FiniteDifferenceBarrierEngine::default();
    let expected = barrier.price(&option, &natural)?;
    assert!((barrier.price(&option, &business)? - expected).abs() <= 1e-10);
    let natural_solution = barrier.solve(&option, &natural, 99.0..=101.0)?;
    let business_solution = barrier.solve(&option, &business, 99.0..=101.0)?;
    assert_eq!(
        kiyosi::binding_support::finite_difference_solution_query_work(&natural_solution),
        0
    );
    assert_eq!(
        kiyosi::binding_support::finite_difference_solution_query_work(&business_solution),
        0
    );
    assert!((business_solution.price(100.0)? - natural_solution.price(100.0)?).abs() <= 1e-10);

    let binary = BinaryBarrierOption::cash(
        BinaryBarrierTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            110.0,
            BarrierType::DownAndIn,
        ),
        10.0,
    )?;
    let engine = FiniteDifferenceBinaryBarrierEngine::default();
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end)?;
    let expected = AnalyticDigitalEngine.price(&digital, &natural)?;
    assert!((engine.price(&binary, &business)? - expected).abs() <= 1e-10);
    let solution = engine.solve(&binary, &business, 99.0..=101.0)?;
    assert!((solution.price(100.0)? - expected).abs() <= 1e-10);
    Ok(())
}

#[test]
fn model_defaults_replacement_and_calendar_validation_preserve_units() {
    let model = BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap();
    assert_eq!(
        model.variance_time_convention(),
        &VarianceTimeConvention::Actual365Fixed
    );
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    let changed = model
        .replace(BlackScholesMertonParameterChanges {
            variance_time_convention: Some(clock.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(changed.variance_time_convention(), &clock);
    assert_eq!(changed.volatility(), 0.2);
    assert_eq!(
        model.variance_time_convention(),
        &VarianceTimeConvention::Actual365Fixed
    );
    assert!(matches!(
        kiyosi::binding_support::variance_time_convention_from_inputs(true, None),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        kiyosi::binding_support::variance_time_convention_from_inputs(
            false,
            Some(TradingCalendar::weekdays())
        ),
        Err(Error::InvalidInput(_))
    ));
    let inputs = HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.3,
        correlation: -0.7,
    };
    let heston = HestonParameters::new(inputs).unwrap();
    let changed = heston
        .replace(HestonParameterChanges {
            initial_variance: Some(0.09),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        changed.variance_time_convention(),
        &VarianceTimeConvention::Actual365Fixed
    );
    assert_eq!(
        heston.variance_time_convention(),
        &VarianceTimeConvention::Actual365Fixed
    );
}

#[test]
fn european_pde_uses_business_variance_and_natural_day_rates() {
    let start = instant(2026, 11, 13, 12);
    let end = start.add_days(3).unwrap();
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    let variance_time = clock.year_fraction(start, end).unwrap();
    let natural_time = start.years_until(end);
    let model =
        BlackScholesMertonParameters::new_with_variance_time_convention(0.07, 0.02, 0.3, clock)
            .unwrap();
    let context = PricingContext::new(model, 100.0, start).unwrap();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let reference = PricingContext::new(
        BlackScholesMertonParameters::new(0.07, 0.02, 0.3 * (variance_time / natural_time).sqrt())
            .unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let expected = AnalyticEuropeanEngine.price(&option, &reference).unwrap();
    let engine = FiniteDifferenceVanillaEngine::new(FiniteDifferenceSettings {
        asset_step_count: 600,
        time_step_count: 300,
        ..Default::default()
    })
    .unwrap();
    assert!((engine.price(&option, &context).unwrap() - expected).abs() < 0.002);
    let tight = FiniteDifferenceVanillaEngine::new(FiniteDifferenceSettings {
        asset_upper_boundary: Some(101.0),
        ..engine.settings()
    })
    .unwrap();
    let price = tight.price(&option, &context).unwrap();
    assert!((price - expected).abs() < 0.002, "{price} vs {expected}");
    let surface =
        LocalVolatilitySurface::new(vec![start, end], vec![50.0, 150.0], vec![vec![0.3; 2]; 2])
            .unwrap();
    let local = LocalVolatilityParameters::new_with_variance_time_convention(
        0.07,
        0.02,
        surface,
        context
            .model_parameters()
            .variance_time_convention()
            .clone(),
    )
    .unwrap();
    let local = context
        .replace(PricingContextChanges {
            model_parameters: Some(local.into()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        (engine.price(&option, &local).unwrap() - engine.price(&option, &context).unwrap()).abs()
            < 1e-10
    );
    assert!(matches!(
        AnalyticEuropeanEngine.price(&option, &context),
        Err(Error::UnsupportedOperation(_))
    ));
}

#[test]
fn continuous_barriers_resolve_before_variance_resumes() -> Result<()> {
    let start = instant(2026, 11, 14, 0);
    let expiry = start.add_days(3)?;
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    let model =
        BlackScholesMertonParameters::new_with_variance_time_convention(0.07, 0.02, 0.3, clock)?;
    let context = PricingContext::new(model, 100.0, start)?;
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        90.0,
        start,
        expiry,
        100.01,
        BarrierType::UpAndOut,
    ))?;
    let engine = FiniteDifferenceBarrierEngine::default();
    assert_eq!(engine.price(&option, &context)?, 0.0);
    let solution = engine.solve(&option, &context, 99.0..=101.0)?;
    assert_eq!(solution.price(100.0)?, 0.0);
    assert!(solution.price(99.0)? > 0.0);
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &context,
            0.0,
            ImpliedVolatilitySettings::new(0.0, 1.0),
        ),
        Err(Error::UnsupportedOperation(_))
    ));
    Ok(())
}

#[test]
fn weekend_purchases_leave_no_volatility_to_solve_before_monday_settlement() -> Result<()> {
    let start = instant(2025, 1, 4, 9);
    let expiry = instant(2025, 1, 6, 10);
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let option = Accumulator::new(AccumulatorTerms {
        calendar: Some(TradingCalendar::all_days()),
        ..AccumulatorTerms::new(
            90.0,
            120.0,
            1.0,
            2.0,
            start,
            expiry,
            TimeOfDay::new(15, 0, 0, 0)?,
        )
    })?;
    let engine = FiniteDifferenceAccumulatorEngine::default();
    // Both purchases occur while variance is frozen. Only linear settlement remains.
    for lower in [0.0, 0.1] {
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &context,
                20.0,
                ImpliedVolatilitySettings::new(lower, 0.5)
            ),
            Err(Error::UnsupportedOperation(_))
        ));
    }
    Ok(())
}

#[test]
fn missed_weekend_knock_in_leaves_only_an_impossible_expiry_payoff() -> Result<()> {
    let start = instant(2025, 1, 4, 9);
    let expiry = instant(2025, 2, 6, 10);
    let schedule = ObservationSchedule::new(
        vec![start.add_days(1)?, expiry],
        start,
        expiry,
        &TradingCalendar::all_days(),
    )?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let kind = BarrierType::DownAndIn;
    let option = BarrierOption::new(BarrierOptionTerms {
        observation_schedule: Some(schedule.clone()),
        ..BarrierOptionTerms::new(OptionType::Call, 100.0, start, expiry, 90.0, kind)
    })?;
    let binary = BinaryBarrierOption::cash(
        BinaryBarrierTerms {
            observation_schedule: Some(schedule),
            ..BinaryBarrierTerms::new(OptionType::Call, 100.0, start, expiry, 90.0, kind)
        },
        1.0,
    )?;
    let plain_engine = FiniteDifferenceBarrierEngine::default();
    let binary_engine = FiniteDifferenceBinaryBarrierEngine::default();
    for lower in [0.0, 0.1] {
        let bounds = ImpliedVolatilitySettings::new(lower, 0.5);
        for result in [
            implied_volatility(&plain_engine, &option, &context, 0.0, bounds),
            implied_volatility(&binary_engine, &binary, &context, 0.0, bounds),
        ] {
            assert!(
                matches!(result, Err(Error::UnsupportedOperation(_))),
                "{result:?}"
            );
        }
    }
    // A weekend touch activates the call before stochastic trading starts.
    let touched = context.replace(PricingContextChanges {
        spot_price: Some(90.0),
        ..Default::default()
    })?;
    let price = plain_engine.price(&option, &touched)?;
    let sigma = implied_volatility(
        &plain_engine,
        &option,
        &touched,
        price,
        ImpliedVolatilitySettings::new(0.1, 0.5),
    )?;
    assert!((sigma - 0.2).abs() < 1e-6);
    Ok(())
}

#[test]
fn barriers_cannot_imply_volatility_from_a_nonpaying_weekend_fixing() -> Result<()> {
    let start = instant(2025, 1, 3, 12);
    let fixing = start.add_days(1)?;
    let expiry = start.add_days(2)?;
    let schedule =
        ObservationSchedule::new(vec![fixing], start, expiry, &TradingCalendar::all_days())?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let plain = FiniteDifferenceBarrierEngine::default();
    let binary = FiniteDifferenceBinaryBarrierEngine::default();
    for (kind, level) in [
        (BarrierType::DownAndIn, 99.0),
        (BarrierType::UpAndOut, 100.0),
    ] {
        let option = BarrierOption::new(BarrierOptionTerms {
            observation_schedule: Some(schedule.clone()),
            ..BarrierOptionTerms::new(OptionType::Call, 100.0, start, expiry, level, kind)
        })?;
        let digital = BinaryBarrierOption::cash(
            BinaryBarrierTerms {
                observation_schedule: Some(schedule.clone()),
                ..BinaryBarrierTerms::new(OptionType::Call, 100.0, start, expiry, level, kind)
            },
            1.0,
        )?;
        for lower in [0.0, 0.1, 0.2] {
            let bounds = ImpliedVolatilitySettings::new(lower, 0.4);
            for result in [
                implied_volatility(&plain, &option, &context, 0.0, bounds),
                implied_volatility(&binary, &digital, &context, 0.0, bounds),
            ] {
                assert!(
                    matches!(result, Err(Error::UnsupportedOperation(_))),
                    "{kind:?} {result:?}"
                );
            }
        }
        assert_eq!(plain.price(&option, &context)?, 0.0);
        assert_eq!(binary.price(&digital, &context)?, 0.0);
        assert_eq!(
            plain.solve(&option, &context, 95.0..=105.0)?.price(100.0)?,
            0.0
        );
        assert_eq!(
            binary
                .solve(&digital, &context, 95.0..=105.0)?
                .price(100.0)?,
            0.0
        );
    }
    // Weekend carry can lift an activated call above its strike.
    let live = BarrierOption::new(BarrierOptionTerms {
        observation_schedule: Some(schedule),
        ..BarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            expiry,
            100.0,
            BarrierType::DownAndIn,
        )
    })?;
    let growth = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.05,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let growing = PricingContext::new(growth, 100.0, start)?;
    assert!(plain.volatility_affects_price(&live, &growing));
    Ok(())
}

#[test]
fn saved_double_barriers_avoid_repeated_calendar_scans() -> Result<()> {
    let start = instant(2025, 1, 3, 0);
    let expiry = start.add_days(365)?;
    // Individual quotes still check the valuation and final trading dates.
    let last_day = expiry.add_days(-1)?.date();
    let interior_calls = Arc::new(AtomicUsize::new(0));
    let weekdays = TradingCalendar::weekdays();
    let calendar = TradingCalendar::new(
        {
            let calls = Arc::clone(&interior_calls);
            move |date| {
                if date > start.date() && date < last_day {
                    calls.fetch_add(1, Ordering::Relaxed);
                }
                weekdays.is_trading_day(date)
            }
        },
        261,
    )?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.02,
        0.01,
        0.2,
        VarianceTimeConvention::Business(calendar),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let touch = DoubleTouchOption::cash(
        DoubleTouchOptionTerms::new(start, expiry, 70.0, 130.0, DoubleBarrierType::KnockIn),
        1.0,
    )?;
    let call = DoubleBarrierOption::new(DoubleBarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        expiry,
        70.0,
        130.0,
        DoubleBarrierType::KnockOut,
    ))?;
    let binary =
        FiniteDifferenceDoubleTouchEngine::default().solve(&touch, &context, 65.0..=135.0)?;
    let plain =
        FiniteDifferenceDoubleBarrierEngine::default().solve(&call, &context, 65.0..=135.0)?;
    assert!(interior_calls.swap(0, Ordering::Relaxed) > 0);
    let spots = [65.0, 100.0, 135.0];
    let hits = binary.price_many(&spots)?;
    let calls = plain.price_many(&spots)?;
    assert_eq!(hits[0], hits[2]);
    assert!(hits[1] < hits[0]);
    assert!(calls[0] == 0.0 && calls[1] > 0.0 && calls[2] == 0.0);
    assert_eq!(interior_calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn weekend_carry_forces_a_double_barrier_touch_before_trading_resumes() -> Result<()> {
    let start = instant(2025, 1, 3, 0);
    let close = start.add_days(1)?;
    let reopen = start.add_days(3)?;
    let expiry = reopen.add_days(1)?;
    let schedule = ObservationSchedule::new(
        vec![close, reopen],
        start,
        expiry,
        &TradingCalendar::all_days(),
    )?;
    let context = |rate| {
        let model = BlackScholesMertonParameters::new_with_variance_time_convention(
            rate,
            0.0,
            0.01,
            VarianceTimeConvention::Business(TradingCalendar::weekdays()),
        )?;
        PricingContext::new(model, 100.0, start)
    };
    let growing = context(RateTermStructure::flat(0.1, None)?)?;
    let flat = context(RateTermStructure::flat(0.0, None)?)?;
    let plain = FiniteDifferenceDoubleBarrierEngine::default();
    let binary = FiniteDifferenceDoubleTouchEngine::default();
    // Any Saturday survivor is above 99.975 * exp(0.1 * 2 / 365) > 100.025 on Monday.
    for end in [reopen, expiry] {
        let call = DoubleBarrierOption::new(DoubleBarrierOptionTerms {
            observation_schedule: Some(schedule.clone()),
            ..DoubleBarrierOptionTerms::new(
                OptionType::Call,
                90.0,
                start,
                end,
                99.975,
                100.025,
                DoubleBarrierType::KnockOut,
            )
        })?;
        let no_touch = DoubleTouchOption::cash(
            DoubleTouchOptionTerms {
                observation_schedule: Some(schedule.clone()),
                ..DoubleTouchOptionTerms::new(
                    start,
                    end,
                    99.975,
                    100.025,
                    DoubleBarrierType::KnockOut,
                )
            },
            1.0,
        )?;
        assert!(binary.volatility_affects_price(&no_touch, &flat));
        assert_eq!(plain.price(&call, &growing)?, 0.0);
        assert_eq!(binary.price(&no_touch, &growing)?, 0.0);
        assert_eq!(
            plain.solve(&call, &growing, 99.0..=101.0)?.price(100.0)?,
            0.0
        );
        assert_eq!(
            binary
                .solve(&no_touch, &growing, 99.0..=101.0)?
                .price(100.0)?,
            0.0
        );
        let bounds = ImpliedVolatilitySettings::new(0.0, 0.01);
        for result in [
            implied_volatility(&plain, &call, &growing, 0.001, bounds),
            implied_volatility(&binary, &no_touch, &growing, 0.001, bounds),
        ] {
            assert!(
                matches!(result, Err(Error::UnsupportedOperation(_))),
                "{result:?}"
            );
        }
    }
    // Only continuous monitoring sees the Sunday reversal.
    let reversal = context(RateTermStructure::new(
        start,
        vec![close, close.add_days(1)?, reopen, expiry],
        vec![1.0, 1.001, 1.0, 1.0],
    )?)?;
    let mut terms =
        DoubleTouchOptionTerms::new(start, expiry, 99.975, 100.025, DoubleBarrierType::KnockIn);
    let continuous = DoubleTouchOption::cash(terms.clone(), 1.0)?;
    assert_eq!(binary.price(&continuous, &reversal)?, 1.0);
    terms.observation_schedule = Some(schedule);
    assert!(
        binary.volatility_affects_price(&DoubleTouchOption::cash(terms.clone(), 1.0)?, &reversal)
    );
    terms.settlement_timing = SettlementTiming::AtHit;
    let touch = DoubleTouchOption::cash(terms.clone(), 1.0)?;
    assert!(binary.volatility_affects_price(&touch, &growing));
    let falling = PricingContext::new(
        BlackScholesMertonParameters::new_with_variance_time_convention(
            0.0,
            0.1,
            0.01,
            VarianceTimeConvention::Business(TradingCalendar::weekdays()),
        )?,
        100.0,
        start,
    )?;
    assert_eq!(binary.price(&touch, &falling)?, 1.0);
    assert!(!binary.volatility_affects_price(&touch, &falling));
    let rebate = DoubleBarrierOption::new(DoubleBarrierOptionTerms {
        observation_schedule: terms.observation_schedule,
        rebate: 1.0,
        rebate_timing: RebateTiming::AtHit,
        ..DoubleBarrierOptionTerms::new(
            OptionType::Call,
            150.0,
            start,
            expiry,
            99.975,
            100.025,
            DoubleBarrierType::KnockOut,
        )
    })?;
    // The Friday discount applies to both weekend payments, even with a Sunday rate change.
    let fixed = PricingContext::new(
        BlackScholesMertonParameters::new_with_variance_time_convention(
            RateTermStructure::new(
                start,
                vec![close, close.add_days(1)?, reopen, expiry],
                vec![0.9999, 0.9998, 0.9999, 0.9997],
            )?,
            0.1,
            0.01,
            VarianceTimeConvention::Business(TradingCalendar::weekdays()),
        )?,
        100.0,
        start,
    )?;
    for lower in [0.0, 0.005] {
        let bounds = ImpliedVolatilitySettings::new(lower, 0.02);
        for result in [
            implied_volatility(&binary, &touch, &fixed, 0.9999, bounds),
            implied_volatility(&plain, &rebate, &fixed, 0.9999, bounds),
        ] {
            assert!(
                matches!(result, Err(Error::UnsupportedOperation(_))),
                "{result:?}"
            );
        }
    }
    // The lognormal Saturday survival probability is 0.2859483712950691
    // (one day of variance on a 261-day basis). Only survivors pay on Monday.
    for price in [
        binary.price(&touch, &growing)?,
        binary.solve(&touch, &growing, 99.9..=100.1)?.price(100.0)?,
        plain.price(&rebate, &growing)?,
        plain.solve(&rebate, &growing, 99.9..=100.1)?.price(100.0)?,
    ] {
        assert!((price - 0.999_569_466_714_052_2).abs() < 1e-12, "{price}");
    }
    assert!(matches!(
        implied_volatility(
            &binary,
            &touch,
            &growing,
            0.995,
            ImpliedVolatilitySettings::new(0.0, 0.01)
        ),
        Err(Error::RootNotBracketed(_))
    ));
    // A prior stochastic fixing needs a grid. The Tuesday fixing is unreachable.
    let extra = ObservationSchedule::new(
        vec![instant(2025, 1, 3, 12), close, reopen, expiry],
        start,
        expiry,
        &TradingCalendar::all_days(),
    )?;
    let touch = touch.replace(DoubleTouchOptionChanges {
        observation_schedule: Some(Some(extra.clone())),
        ..Default::default()
    })?;
    let rebate = rebate.replace(DoubleBarrierOptionChanges {
        observation_schedule: Some(Some(extra)),
        ..Default::default()
    })?;
    assert!(binary.volatility_affects_price(&touch, &fixed));
    assert!(plain.volatility_affects_price(&rebate, &fixed));
    let bounds = (-0.3_f64 / 365.0).exp()..=(-0.05_f64 / 365.0).exp();
    for price in [
        binary.price(&touch, &growing)?,
        plain.price(&rebate, &growing)?,
    ] {
        assert!(bounds.contains(&price), "{price}");
    }
    Ok(())
}

#[test]
fn continuous_knock_out_excludes_exercise_during_the_final_closure() -> Result<()> {
    let start = instant(2025, 1, 3, 12);
    let close = instant(2025, 1, 4, 0);
    let expiry = start.add_days(2)?;
    let put = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Put,
        100.01,
        start,
        expiry,
        100.0,
        BarrierType::DownAndOut,
    ))?;
    let digital = BinaryBarrierOption::cash(
        BinaryBarrierTerms::new(
            OptionType::Put,
            100.01,
            start,
            expiry,
            100.0,
            BarrierType::DownAndOut,
        ),
        1.0,
    )?;
    let plain = FiniteDifferenceBarrierEngine::default();
    let binary = FiniteDifferenceBinaryBarrierEngine::default();
    // A survivor must finish above 100 * exp(0.05 * 1.5 / 365).
    // On the second curve only the interior weekend low rules out exercise.
    let reversal = RateTermStructure::new(
        start,
        vec![close, close.add_days(1)?, expiry],
        vec![1.0, 1.001, 1.0],
    )?;
    for rate in [RateTermStructure::flat(0.05, None)?, reversal] {
        let model = BlackScholesMertonParameters::new_with_variance_time_convention(
            rate,
            0.0,
            0.1,
            VarianceTimeConvention::Business(TradingCalendar::weekdays()),
        )?;
        let context = PricingContext::new(model, 100.5, start)?;
        let bounds = ImpliedVolatilitySettings::new(0.1, 0.4);
        for result in [
            implied_volatility(&plain, &put, &context, 0.0, bounds),
            implied_volatility(&binary, &digital, &context, 0.0, bounds),
        ] {
            assert!(
                matches!(result, Err(Error::UnsupportedOperation(_))),
                "{result:?}"
            );
        }
        assert_eq!(plain.price(&put, &context)?, 0.0);
        assert_eq!(binary.price(&digital, &context)?, 0.0);
    }
    Ok(())
}

#[test]
fn implied_volatility_rejects_closed_horizon() -> Result<()> {
    let start = instant(2026, 11, 14, 12);
    let end = start.add_days(1)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 90.0, start, end)?;
    let engine = FiniteDifferenceVanillaEngine::default();
    let price = engine.price(&option, &context)?;
    for lower in [0.0, 0.1] {
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &context,
                price,
                ImpliedVolatilitySettings::new(lower, 1.0)
            ),
            Err(Error::UnsupportedOperation(_))
        ));
    }
    Ok(())
}

#[test]
fn digital_call_preserves_positive_delta_after_a_weekend_closure() -> Result<()> {
    let start = instant(2025, 1, 1, 0);
    let expiry = instant(2025, 1, 27, 0);
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, start, expiry)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.5,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceDigitalEngine::default();
    let result = engine.price_with_greeks(&option, &market, GreeksRequest::new([Greek::Delta]))?;
    // The cash digital delta at the strike is phi(-width/2) / (spot * width).
    let width = 0.5 * (18.0_f64 / 261.0).sqrt();
    let expected = (-width * width / 8.0).exp() / (std::f64::consts::TAU.sqrt() * 100.0 * width);
    let delta = result.require(Greek::Delta)?;
    assert!((delta - expected).abs() < 1e-4, "{delta} vs {expected}");
    let saved = engine.solve(&option, &market, 99.0..=101.0)?;
    assert!(saved.price(99.99)? < saved.price(100.01)?);
    Ok(())
}

#[test]
fn european_surface_preserves_call_convexity_through_a_weekend_closure() -> Result<()> {
    let start = instant(2025, 1, 1, 0);
    let end = start.add_days(365)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let expiries = [
        start.add_days(24)?,
        start.add_days(25)?,
        start.add_days(26)?,
        end,
    ];
    let strikes = [99.99, 100.0, 100.01, 101.0];
    let rows = FiniteDifferenceVanillaEngine::default()
        .price_surface(&option, &market, &expiries, &strikes)?;
    // Saturday through Monday midnight all have 18 trading days of variance.
    for row in &rows[..3] {
        assert!(row[0] - 2.0 * row[1] + row[2] >= 0.0, "{row:?}");
        assert!((row[1] - 2.095_106_690_628_911).abs() < 0.001, "{row:?}");
    }
    Ok(())
}

#[test]
fn weekend_carry_preserves_the_digital_transition_in_a_short_trading_window() -> Result<()> {
    let start = instant(2025, 1, 4, 0).add_micros(-100_000)?;
    let expiry = instant(2025, 1, 6, 0);
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.03, 1.0, start, expiry)?;
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    let equivalent_vol =
        0.2 * (clock.year_fraction(start, expiry)? / start.years_until(expiry)).sqrt();
    let reference = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, equivalent_vol)?,
        100.0,
        start,
    )?;
    let expected = AnalyticDigitalEngine.price(&option, &reference)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.05,
        0.0,
        0.2,
        clock.clone(),
    )?;
    let surface = LocalVolatilitySurface::new(
        vec![start, expiry],
        vec![90.0, 110.0],
        vec![vec![0.2; 2]; 2],
    )?;
    let local =
        LocalVolatilityParameters::new_with_variance_time_convention(0.05, 0.0, surface, clock)?;
    let engine = FiniteDifferenceDigitalEngine::default();
    for market in [
        PricingContext::new(model, 100.0, start)?,
        PricingContext::new(local, 100.0, start)?,
    ] {
        let saved = engine.solve(&option, &market, 99.0..=101.0)?;
        for actual in [engine.price(&option, &market)?, saved.price(100.0)?] {
            assert!((actual - expected).abs() < 0.0001, "{actual} vs {expected}");
        }
    }
    Ok(())
}

#[test]
fn european_grid_resolves_short_trading_windows_before_closed_expiry() -> Result<()> {
    let expiry = instant(2025, 1, 6, 0);
    let saturday = instant(2025, 1, 4, 0);
    let clock = VarianceTimeConvention::Business(TradingCalendar::weekdays());
    let engine = FiniteDifferenceVanillaEngine::default();
    for micros in [1, 1_000_000, 60_000_000, 3_600_000_000] {
        let start = saturday.add_micros(-micros)?;
        let option = EuropeanOption::new(OptionType::Call, 1_000_000.0, start, expiry)?;
        let variance_time = clock.year_fraction(start, expiry)?;
        let equivalent_vol = 0.2 * (variance_time / start.years_until(expiry)).sqrt();
        let model = BlackScholesMertonParameters::new_with_variance_time_convention(
            0.0,
            0.0,
            0.2,
            clock.clone(),
        )?;
        let market = PricingContext::new(model, 1_000_000.0, start)?;
        let reference = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, equivalent_vol)?,
            1_000_000.0,
            start,
        )?;
        let expected = AnalyticEuropeanEngine.price(&option, &reference)?;
        let actual = engine.price(&option, &market)?;
        assert!(
            (actual - expected).abs() < 0.005 * expected,
            "{micros}us: {actual} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn closed_weekend_needs_no_surface_coverage_at_expiry() -> Result<()> {
    let start = instant(2026, 11, 14, 0);
    let expiry = start.add_days(1)?;
    let surface = LocalVolatilitySurface::new(
        vec![start, instant(2026, 11, 14, 12)],
        vec![80.0, 120.0],
        vec![vec![0.2; 2]; 2],
    )?;
    let model = LocalVolatilityParameters::new_with_variance_time_convention(
        0.0,
        0.0,
        surface,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, expiry)?;
    let context = PricingContext::new(model, 110.0, start)?;
    let engine = FiniteDifferenceVanillaEngine::default();
    assert!((engine.price(&option, &context)? - 10.0).abs() < 1e-12);
    let solution = engine.solve(&option, &context, 90.0..=120.0)?;
    assert!((solution.price(110.0)? - 10.0).abs() < 1e-12);
    assert_eq!(solution.price(90.0)?, 0.0);
    Ok(())
}

#[test]
fn local_volatility_surface_may_end_before_a_closed_expiry() -> Result<()> {
    let friday = instant(2026, 11, 13, 0);
    let saturday = friday.add_days(1)?;
    let monday = friday.add_days(3)?;
    let surface = LocalVolatilitySurface::new(
        vec![friday, saturday],
        vec![50.0, 150.0],
        vec![vec![0.8; 2]; 2],
    )?;
    let model = LocalVolatilityParameters::new_with_variance_time_convention(
        0.07,
        0.02,
        surface,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0, friday)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, friday, monday)?;
    let engine = FiniteDifferenceVanillaEngine::default();

    // One trading day of variance and three calendar days of carry and discounting.
    let volatility = 0.8 * (365.0_f64 / (3.0 * 261.0)).sqrt();
    let reference = PricingContext::new(
        BlackScholesMertonParameters::new(0.07, 0.02, volatility)?,
        100.0,
        friday,
    )?;
    let expected = AnalyticEuropeanEngine.price(&option, &reference)?;
    assert!((engine.price(&option, &context)? - expected).abs() < 0.002);
    let strikes = [95.0, 99.0, 100.0, 105.0];
    let quotes = engine.price_strikes(&option, &context, &strikes)?;
    assert!((quotes[2] - expected).abs() < 0.002);
    let rows = engine.price_surface(&option, &context, &[saturday, monday], &strikes)?;
    assert!((rows[1][2] - expected).abs() < 0.002);

    assert_eq!(
        engine.price_strikes(&option, &context, &[])?,
        Vec::<f64>::new()
    );
    assert_eq!(
        engine.price_surface(&option, &context, &[monday], &[])?,
        [Vec::<f64>::new()]
    );

    let open_expiry = option.replace(VanillaOptionChanges {
        expiry_time: Some(monday.add_micros(1)?),
        ..Default::default()
    })?;
    assert!(matches!(
        engine.price(&open_expiry, &context),
        Err(Error::InvalidInput(_))
    ));
    let expiry = open_expiry.expiry_time();
    let american = AmericanOption::new(OptionType::Call, 100.0, friday, expiry)?;
    let expiries = [expiry, monday];
    for result in [
        engine
            .price_strikes(&open_expiry, &context, &[])
            .map(|_| ()),
        engine.price_strikes(&american, &context, &[]).map(|_| ()),
        engine
            .price_surface(&option, &context, &expiries, &[])
            .map(|_| ()),
        engine
            .price_surface(&american, &context, &expiries, &[])
            .map(|_| ()),
    ] {
        assert!(
            matches!(result, Err(Error::InvalidInput(message)) if message.contains("outside local-volatility coverage"))
        );
    }
    Ok(())
}

#[test]
fn changing_local_volatility_preserves_natural_dates_and_business_variance() {
    let start = instant(2026, 11, 13, 12);
    let end = start.add_days(3).unwrap();
    let integral = |days: f64| {
        0.2_f64.powi(2) * days + 0.2 * 0.1 * days.powi(2) + 0.1_f64.powi(2) * days.powi(3) / 3.0
    };
    let variance = (integral(0.5) + integral(3.0) - integral(2.5)) / 261.0;
    let surface = LocalVolatilitySurface::new(
        vec![start, end],
        vec![50.0, 150.0],
        vec![vec![0.2; 2], vec![0.5; 2]],
    )
    .unwrap();
    let model = LocalVolatilityParameters::new_with_variance_time_convention(
        0.07,
        0.02,
        surface,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )
    .unwrap();
    let context = PricingContext::new(model, 100.0, start).unwrap();
    let reference = PricingContext::new(
        BlackScholesMertonParameters::new(0.07, 0.02, (variance / start.years_until(end)).sqrt())
            .unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let engine = FiniteDifferenceVanillaEngine::new(FiniteDifferenceSettings {
        asset_step_count: 600,
        time_step_count: 300,
        ..Default::default()
    })
    .unwrap();
    let expected = AnalyticEuropeanEngine.price(&option, &reference).unwrap();
    assert!((engine.price(&option, &context).unwrap() - expected).abs() < 0.002);
}
