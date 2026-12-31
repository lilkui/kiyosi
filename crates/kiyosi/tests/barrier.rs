#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::*;

fn terms(kind: BarrierType) -> BarrierOptionTerms {
    BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
        120.0,
        kind,
    )
}
fn market(spot: f64, time: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
        spot,
        time,
    )
    .unwrap()
}

#[test]
fn implied_volatility_rejects_an_impossible_expiry_knock_in() -> Result<()> {
    let engine = AnalyticBarrierEngine;
    let mut terms = terms(BarrierType::DownAndIn);
    terms.barrier_level = 90.0;
    terms.observation_schedule = Some(fixture_schedule(vec![terms.expiry_time], None));
    let context = market(100.0, terms.effective_time);
    let option = BarrierOption::new(terms.clone())?;
    for lower in [0.0, 0.1] {
        let settings = ImpliedVolatilitySettings::new(lower, 0.5);
        assert!(matches!(
            implied_volatility(&engine, &option, &context, 0.0, settings),
            Err(Error::UnsupportedOperation(_))
        ));
    }

    terms.rebate = 5.0;
    let with_rebate = BarrierOption::new(terms)?;
    let quote = engine.price(&with_rebate, &context)?;
    let settings = ImpliedVolatilitySettings::new(0.1, 0.3);
    assert!(
        (implied_volatility(&engine, &with_rebate, &context, quote, settings)? - 0.2).abs() < 1e-7
    );
    Ok(())
}

#[test]
fn impossible_expiry_knock_ins_have_zero_greeks_across_the_barrier() -> Result<()> {
    let mut terms = terms(BarrierType::DownAndIn);
    let start = terms.effective_time;
    let expiry = terms.expiry_time;
    terms.barrier_level = 90.0;
    terms.observation_schedule = Some(fixture_schedule(vec![expiry], None));
    let binary = BinaryBarrierOption::cash(
        BinaryBarrierTerms {
            observation_schedule: terms.observation_schedule.clone(),
            ..BinaryBarrierTerms::new(
                OptionType::Call,
                100.0,
                start,
                expiry,
                90.0,
                BarrierType::DownAndIn,
            )
        },
        1.0,
    )?;
    let plain = BarrierOption::new(terms)?;
    let schedule = fixture_schedule(vec![start, expiry], None);
    let outstanding = plain.replace(BarrierOptionChanges {
        observation_schedule: Some(Some(schedule.clone())),
        touch_state: Some(Some(BarrierTouchState::Untouched)),
        ..Default::default()
    })?;
    let outstanding_binary = binary.replace(BinaryBarrierOptionChanges {
        observation_schedule: Some(Some(schedule)),
        touch_state: Some(Some(BarrierTouchState::Untouched)),
        ..Default::default()
    })?;
    let greeks = [Greek::Delta, Greek::Gamma, Greek::Rho, Greek::Theta];
    let request = GreeksRequest::new(greeks);
    let current = market(90.0, start);
    let at_fixing = AnalyticBarrierEngine.price_with_greeks(&outstanding, &current, request)?;
    assert!(at_fixing.price() > 0.0);
    assert_eq!(at_fixing.get(Greek::Delta), None);
    for spot in [90.0, 90.005] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
            spot,
            start.add_days(5)?,
        )?;
        for result in [
            AnalyticBarrierEngine.price_with_greeks(&plain, &context, request)?,
            AnalyticBarrierEngine.price_with_greeks(&outstanding, &context, request)?,
            AnalyticBinaryBarrierEngine.price_with_greeks(
                &outstanding_binary,
                &context,
                request,
            )?,
            AnalyticBinaryBarrierEngine.price_with_greeks(&binary, &context, request)?,
        ] {
            for greek in greeks {
                assert_eq!(result.get(greek), Some(0.0), "{greek:?} at {spot}");
            }
        }
    }
    Ok(())
}

#[test]
fn unsupported_calendar_rate_bumps_preserve_available_barrier_greeks() -> Result<()> {
    let mut terms = terms(BarrierType::DownAndOut);
    terms.barrier_level = 85.0;
    let (start, end) = (terms.effective_time, terms.expiry_time);
    let option = BarrierOption::new(terms)?;
    let engine = AnalyticBarrierEngine;
    let calendar_curve = RateTermStructure::bounded_flat_with_calendar(
        0.0,
        start,
        end,
        TradingCalendar::weekdays(),
    )?;
    let flat = RateTermStructure::flat(0.01, None)?;
    for (risk, dividend, unavailable, available) in [
        (
            calendar_curve.clone(),
            flat.clone(),
            Greek::Rho,
            Greek::DividendRho,
        ),
        (flat, calendar_curve, Greek::DividendRho, Greek::Rho),
    ] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(risk, dividend, 0.2)?,
            100.0,
            start,
        )?;
        let result = engine.price_with_greeks(&option, &context, GreeksRequest::all())?;
        let delta =
            engine.price_with_greeks(&option, &context, GreeksRequest::new([Greek::Delta]))?;
        assert_eq!(result.price(), delta.price());
        assert_eq!(result.require(Greek::Delta)?, delta.require(Greek::Delta)?);
        assert_eq!(result.status(unavailable), GreekStatus::StencilUnavailable);
        assert_eq!(result.status(available), GreekStatus::Available);
    }
    Ok(())
}

#[test]
fn analytic_barrier_ignores_unused_knots_on_flat_curves() -> Result<()> {
    let mut terms = terms(BarrierType::UpAndOut);
    let start = terms.effective_time;
    let knot = Date::new(2500, 1, 1)?.start_of_day();
    let expiry = knot.add_days(1)?;
    terms.expiry_time = expiry;
    let option = BarrierOption::new(terms)?;
    let curve =
        RateTermStructure::new(start, vec![knot, knot.add_micros(1)?, expiry], vec![1.0; 3])?;
    let scalar = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.01)?,
        100.0,
        start,
    )?;
    let tabulated = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.0, 0.01)?,
        100.0,
        start,
    )?;
    let expected = AnalyticBarrierEngine.price(&option, &scalar)?;
    let price = AnalyticBarrierEngine.price(&option, &tabulated)?;
    assert!((price - expected).abs() < 1e-12, "{price} vs {expected}");
    Ok(())
}

#[test]
fn later_guaranteed_touch_preserves_expiry_rebate_greeks() -> Result<()> {
    let mut terms = terms(BarrierType::UpAndOut);
    let start = terms.effective_time;
    let first = start.add_days(1)?;
    let second = start.add_days(2)?;
    let end = start.add_days(3)?;
    terms.expiry_time = end;
    terms.calendar = Some(TradingCalendar::all_days());
    terms.observation_schedule = Some(fixture_schedule(
        vec![first, second],
        terms.calendar.as_ref(),
    ));
    terms.rebate = 8.0;
    let risk = RateTermStructure::new(start, vec![first, second, end], vec![0.5, 0.25, 0.125])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, 0.0, 0.0)?,
        60.0,
        start,
    )?;
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let expiry = BarrierOption::new(terms.clone())?;
    let value = AnalyticBarrierEngine.price_with_greeks(&expiry, &context, request)?;
    assert!((value.price() - 1.0).abs() < 1e-12);
    assert!(value.require(Greek::Delta)?.abs() < 1e-12);
    assert!(value.require(Greek::Gamma)?.abs() < 1e-12);

    terms.rebate_timing = RebateTiming::AtHit;
    let hit = BarrierOption::new(terms)?;
    let value = AnalyticBarrierEngine.price_with_greeks(&hit, &context, request)?;
    assert!((value.price() - 4.0).abs() < 1e-12);
    assert_eq!(value.status(Greek::Delta), GreekStatus::Undefined);
    assert_eq!(value.status(Greek::Gamma), GreekStatus::Undefined);
    Ok(())
}

#[test]
fn remaining_barrier_fixings_determine_the_price() -> Result<()> {
    let mut terms = terms(BarrierType::UpAndIn);
    terms.barrier_level = 110.0;
    terms.touch_state = Some(BarrierTouchState::Untouched);
    terms.calendar = Some(TradingCalendar::all_days());
    let valuation = terms.expiry_time.add_days(-31)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.02, 0.0, 0.2)?,
        105.0,
        valuation,
    )?;
    let time = valuation.years_until(terms.expiry_time);
    let deviation = 0.2 * time.sqrt();
    let d2 = (105.0_f64 / 110.0).ln() / deviation;
    let normal = |x: f64| 0.5 * libm::erfc(-x / std::f64::consts::SQRT_2);
    let expected = 105.0 * normal(d2 + deviation) - 100.0 * (-0.02 * time).exp() * normal(d2);
    for extra in [None, Some(valuation.add_days(15)?)] {
        let price = |past: i64| -> Result<f64> {
            let mut terms = terms.clone();
            let mut times = (1..=past)
                .map(|offset| terms.effective_time.add_days(offset))
                .collect::<Result<Vec<_>>>()?;
            times.extend(extra);
            times.push(terms.expiry_time);
            terms.observation_schedule = Some(fixture_schedule(times, terms.calendar.as_ref()));
            AnalyticBarrierEngine.price(&BarrierOption::new(terms)?, &context)
        };
        let sparse = price(1)?;
        assert_eq!(sparse.to_bits(), price(333)?.to_bits());
        if extra.is_none() {
            assert!((sparse - expected).abs() < 1e-12, "{sparse} vs {expected}");
        }
    }
    Ok(())
}

#[test]
fn analytic_barriers_preserve_remote_payoff_tails() -> Result<()> {
    // 100-digit Decimal prices from generate_barrier_references.py.
    for (side, barrier, rate, dividend, prices) in [
        (
            OptionType::Put,
            99.99,
            0.1,
            0.0,
            [
                (BarrierType::DownAndIn, 7.109_932_117_019_533e-25),
                (BarrierType::DownAndOut, 2.321_645_228_797_335_6e-31),
            ],
        ),
        (
            OptionType::Call,
            100.01,
            0.0,
            0.1,
            [
                (BarrierType::UpAndIn, 7.109_932_117_936_488e-25),
                (BarrierType::UpAndOut, 2.320_728_274_338_644_6e-31),
            ],
        ),
    ] {
        for (kind, expected) in prices {
            let mut t = terms(kind);
            t.barrier_level = barrier;
            t.option_type = side;
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(rate, dividend, 0.01)?,
                100.0,
                t.effective_time,
            )?;
            let price = AnalyticBarrierEngine.price(&BarrierOption::new(t)?, &context)?;
            assert!(
                (price / expected - 1.0).abs() < 1e-9,
                "{price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn analytic_knock_out_integrates_payoffs_beyond_twelve_standard_deviations() -> Result<()> {
    let mut t = terms(BarrierType::UpAndOut);
    t.barrier_level = 110.0;
    let start = t.effective_time;
    let option = BarrierOption::new(t)?;
    // Decimal prices from generate_barrier_references.py.
    for (rate, expected) in [
        (0.33, 1.485_684_453_102_981e-31),
        (0.35, 6.313_509_062_453_169e-37),
    ] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.02)?,
            100.0,
            start,
        )?;
        let price = AnalyticBarrierEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-9,
            "{price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn analytic_knock_out_preserves_narrow_paying_interval() -> Result<()> {
    let adjacent = libm::nextafter(100.0, 0.0);
    for (scale, strike, dividend, reference) in [
        (1.0, 99.999_99, 0.0, 1.494_266_104e-19),
        (1e6, 99.999_99, 0.0, 1.494_266_104e-19),
        (1.0, adjacent, 0.0, 4.288_333_082e-46),
        (1.0, adjacent, 3.0, 2.199_619_212e-98),
    ] {
        let mut t = terms(BarrierType::UpAndOut);
        t.strike = strike * scale;
        t.barrier_level = 100.0 * scale;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.02, dividend, 0.2)?,
            90.0 * scale,
            t.effective_time,
        )?;
        let option = BarrierOption::new(t)?;
        let price = AnalyticBarrierEngine.price(&option, &context)?;
        // Absorbed lognormal density, integrated directly or expanded over the adjacent band.
        assert!((price / (scale * reference) - 1.0).abs() < 1e-7, "{price}");
    }
    Ok(())
}

#[test]
fn expiry_only_knock_out_integrates_narrow_paying_intervals() -> Result<()> {
    for (direction, barrier_type, level, expected) in [
        (
            OptionType::Call,
            BarrierType::UpAndOut,
            100.000_000_1,
            9.475_288_247_705_45e-17,
        ),
        (
            OptionType::Put,
            BarrierType::DownAndOut,
            99.999_999_9,
            9.475_288_257_180_737e-17,
        ),
    ] {
        let mut terms = terms(barrier_type);
        terms.option_type = direction;
        terms.barrier_level = level;
        terms.observation_schedule = Some(fixture_schedule(vec![terms.expiry_time], None));
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
            100.0,
            terms.effective_time,
        )?;
        let option = BarrierOption::new(terms)?;
        // Direct integration of the lognormal density times the payoff over the paying interval.
        for price in [
            AnalyticBarrierEngine.price(&option, &context)?,
            QuadratureBarrierEngine::default().price(&option, &context)?,
        ] {
            assert!(
                (price / expected - 1.0).abs() < 1e-10,
                "{price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn history_is_strictly_prior_and_boundary_hit_rebates_are_not_paid_twice() {
    let mut t = terms(BarrierType::UpAndOut);
    t.rebate = 7.0;
    t.rebate_timing = RebateTiming::AtHit;
    let option = BarrierOption::new(t.clone()).unwrap();
    let start = t.effective_time;
    assert_eq!(
        AnalyticBarrierEngine
            .price(&option, &market(120.0, start))
            .unwrap(),
        7.0
    );
    let later = Timestamp::new(Date::new(2025, 1, 2).unwrap(), 0, 0, 0, 0).unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price(&option, &market(100.0, later))
            .unwrap_err(),
        Error::MissingHistory(_)
    ));
    let touched = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price(&touched, &market(100.0, start))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(
        AnalyticBarrierEngine
            .price(&touched, &market(100.0, later))
            .unwrap(),
        0.0
    );
    assert_eq!(option.touch_state(), None);
}

#[test]
fn live_barriers_preserve_in_out_parity_and_analytics() {
    let engine = AnalyticBarrierEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        for (inside, outside, level) in [
            (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.0),
            (BarrierType::DownAndIn, BarrierType::DownAndOut, 80.0),
        ] {
            for strike in [70.0, 100.0, 130.0] {
                let mut t = terms(inside);
                t.option_type = direction;
                t.strike = strike;
                t.barrier_level = level;
                let context = market(100.0, t.effective_time);
                let vanilla =
                    EuropeanOption::new(direction, strike, t.effective_time, t.expiry_time)
                        .unwrap();
                let a = engine
                    .price(&BarrierOption::new(t.clone()).unwrap(), &context)
                    .unwrap();
                t.barrier_type = outside;
                let b = engine
                    .price(&BarrierOption::new(t).unwrap(), &context)
                    .unwrap();
                assert!(
                    (a + b - AnalyticEuropeanEngine.price(&vanilla, &context).unwrap()).abs()
                        < 1e-10
                );
            }
        }
    }
    let option = BarrierOption::new(terms(BarrierType::UpAndOut))
        .unwrap()
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let context = market(100.0, option.effective_time());
    let result = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert!(Greek::ALL.into_iter().all(|g| result.get(g).is_some()));
    let solved = implied_volatility(
        &engine,
        &option,
        &context,
        result.price(),
        ImpliedVolatilitySettings::new(0.15, 0.25),
    )
    .unwrap();
    assert!((solved - 0.2).abs() < 1e-7);
}

#[test]
fn greeks_do_not_cross_touch_discontinuities_or_history_regimes() {
    let mut t = terms(BarrierType::UpAndOut);
    t.rebate = 7.0;
    t.touch_state = Some(BarrierTouchState::Untouched);
    let option = BarrierOption::new(t.clone()).unwrap();
    let context = market(120.0, t.effective_time);
    let result = AnalyticBarrierEngine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.get(Greek::Delta), None);
    assert_eq!(result.get(Greek::Vega), Some(0.0));
    assert!((result.require(Greek::Rho).unwrap() + 7.0 * (-0.05_f64).exp()).abs() < 2e-8);
    let near = market(119.995, t.effective_time);
    let result = numerical_greeks(
        &AnalyticBarrierEngine,
        &option,
        &near,
        GreeksRequest::all(),
        Default::default(),
    )
    .unwrap();
    for g in [
        Greek::Delta,
        Greek::Gamma,
        Greek::Speed,
        Greek::Vanna,
        Greek::Zomma,
        Greek::Charm,
        Greek::Color,
    ] {
        assert!(result.get(g).is_none(), "{g:?}");
    }
    assert!(result.get(Greek::Vega).is_some());
    assert!(result.get(Greek::Rho).is_some());
    t.observation_schedule = Some(fixture_schedule(
        vec![Date::new(2025, 1, 2).unwrap().start_of_day(), t.expiry_time],
        t.calendar.as_ref(),
    ));
    let scheduled = BarrierOption::new(t).unwrap();
    let result = AnalyticBarrierEngine
        .price_with_greeks(
            &scheduled,
            &market(100.0, scheduled.effective_time()),
            GreeksRequest::all(),
        )
        .unwrap();
    assert!(result.require(Greek::Theta).unwrap().is_finite());
    assert!(result.get(Greek::Vega).is_some());
}

#[test]
fn construction_defaults_validation_and_calendar_are_core_semantics() {
    let t = terms(BarrierType::UpAndOut);
    let option = BarrierOption::new(t.clone()).unwrap();
    assert_eq!(option.rebate(), 0.0);
    assert_eq!(option.rebate_timing(), RebateTiming::AtExpiry);
    assert!(option.observation_schedule().is_none());
    for value in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut invalid = t.clone();
        invalid.barrier_level = value;
        invalid.strike = -1.0;
        assert!(matches!(
            BarrierOption::new(invalid).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let mut invalid = t.clone();
    invalid.strike = -1.0;
    assert!(matches!(
        BarrierOption::new(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut invalid = t.clone();
    invalid.expiry_time = Date::new(2024, 1, 1).unwrap().start_of_day();
    assert!(matches!(
        BarrierOption::new(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut invalid = t.clone();
    invalid.barrier_type = BarrierType::UpAndIn;
    invalid.rebate_timing = RebateTiming::AtHit;
    assert!(matches!(
        BarrierOption::new(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut scheduled = t.clone();

    for dates in [vec![], vec![Date::new(2026, 1, 2).unwrap().start_of_day()]] {
        scheduled.observation_schedule = Some(fixture_schedule(dates, scheduled.calendar.as_ref()));
        assert!(matches!(
            BarrierOption::new(scheduled.clone()).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for dates in [
        vec![t.expiry_time, t.effective_time],
        vec![t.expiry_time; 2],
    ] {
        assert!(matches!(
            ObservationSchedule::new(
                dates,
                t.effective_time,
                t.expiry_time,
                &TradingCalendar::weekdays()
            ),
            Err(Error::InvalidInput(_))
        ));
    }
    scheduled.observation_schedule = Some(fixture_schedule(
        vec![Date::new(2025, 1, 4).unwrap().start_of_day()],
        Some(&TradingCalendar::all_days()),
    ));
    scheduled.calendar = Some(TradingCalendar::weekdays());
    assert!(matches!(
        BarrierOption::new(scheduled),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(option, BarrierOption::new(t).unwrap());
}

#[test]
fn expiry_settlement_matrix_includes_equality_and_paid_rebates() {
    for kind in [
        BarrierType::UpAndIn,
        BarrierType::UpAndOut,
        BarrierType::DownAndIn,
        BarrierType::DownAndOut,
    ] {
        for state in [BarrierTouchState::Touched, BarrierTouchState::Untouched] {
            for level in [90.0, 100.0, 120.0] {
                for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
                    let knock_in = matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn);
                    if knock_in && timing == RebateTiming::AtHit {
                        continue;
                    }
                    let mut t = terms(kind);
                    t.strike = 80.0;
                    t.barrier_level = level;
                    t.rebate = 7.0;
                    t.rebate_timing = timing;
                    t.touch_state = Some(state);
                    let context = market(100.0, t.expiry_time);
                    let prior = state == BarrierTouchState::Touched;
                    let hit = prior
                        || if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
                            100.0 >= level
                        } else {
                            100.0 <= level
                        };
                    let unpaid = if prior && timing == RebateTiming::AtHit {
                        0.0
                    } else {
                        7.0
                    };
                    let expected = if knock_in {
                        if hit { 20.0 } else { 7.0 }
                    } else if hit {
                        unpaid
                    } else {
                        20.0
                    };
                    let option = BarrierOption::new(t).unwrap();
                    assert_eq!(
                        AnalyticBarrierEngine.price(&option, &context).unwrap(),
                        expected
                    );
                    assert!(matches!(
                        implied_volatility(
                            &AnalyticBarrierEngine,
                            &option,
                            &context,
                            expected,
                            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                        )
                        .unwrap_err(),
                        Error::UnsupportedOperation(_)
                    ));
                }
            }
        }
    }
}

#[test]
fn completed_schedules_resolve_before_analytic_applicability_and_do_not_repeat_fixings() {
    let mut t = terms(BarrierType::UpAndOut);

    let fixing = Date::new(2025, 1, 2).unwrap().start_of_day();
    t.observation_schedule = Some(fixture_schedule(vec![fixing], t.calendar.as_ref()));
    t.rebate = 7.0;
    let option = BarrierOption::new(t.clone()).unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price(&option, &market(100.0, t.effective_time))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let hit = market(120.0, fixing);
    assert!(
        (AnalyticBarrierEngine.price(&option, &hit).unwrap()
            - 7.0 * (-0.05_f64 * 364.0 / 365.0).exp())
        .abs()
            < 1e-12
    );
    let noon = Timestamp::new(fixing.date(), 12, 0, 0, 0).unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price(&option, &market(150.0, noon))
            .unwrap_err(),
        Error::MissingHistory(_)
    ));
    let untouched = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let vanilla =
        EuropeanOption::new(t.option_type, t.strike, t.effective_time, t.expiry_time).unwrap();
    assert_eq!(
        AnalyticBarrierEngine
            .price(&untouched, &market(150.0, noon))
            .unwrap(),
        AnalyticEuropeanEngine
            .price(&vanilla, &market(150.0, noon))
            .unwrap()
    );
    let touched = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price(&touched, &market(150.0, fixing))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn tiny_volatility_splits_the_payoff_at_a_nearby_barrier() -> Result<()> {
    let spot = 1e16;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 1e-15)?,
        spot,
        terms(BarrierType::UpAndIn).effective_time,
    )?;
    // In the small-width limit the payoff is 10 z. The density below the
    // one-deviation barrier is normal(z) - normal(2 - z) on surviving paths.
    for (direction, barrier, inside, outside) in [
        (
            OptionType::Call,
            spot + 10.0,
            BarrierType::UpAndIn,
            BarrierType::UpAndOut,
        ),
        (
            OptionType::Put,
            spot - 10.0,
            BarrierType::DownAndIn,
            BarrierType::DownAndOut,
        ),
    ] {
        for (kind, expected) in [
            (inside, 3.258_012_104_797_44),
            (outside, 0.731_410_699_216_89),
        ] {
            let mut t = terms(kind);
            t.option_type = direction;
            t.strike = spot;
            t.barrier_level = barrier;
            let price = AnalyticBarrierEngine.price(&BarrierOption::new(t)?, &context)?;
            assert!(
                (price - expected).abs() < 1e-10,
                "{kind:?}: {price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn analytic_knock_in_preserves_nearly_cancelled_reflected_payoff() -> Result<()> {
    let spot = 1e16;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 1e-15)?,
        spot,
        terms(BarrierType::DownAndIn).effective_time,
    )?;
    // 90-digit evaluation of each reflected European payoff at H²/S, scaled by S/H.
    let expected = 2.304_388_369_474_53;
    for (kind, direction, barrier) in [
        (BarrierType::DownAndIn, OptionType::Call, spot - 2.0),
        (BarrierType::UpAndIn, OptionType::Put, spot + 2.0),
    ] {
        let mut terms = terms(kind);
        terms.option_type = direction;
        terms.strike = spot;
        terms.barrier_level = barrier;
        let price = AnalyticBarrierEngine.price(&BarrierOption::new(terms)?, &context)?;
        assert!(
            (price - expected).abs() < 1e-12,
            "{kind:?}: {price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn tiny_positive_volatility_retains_time_value_and_extreme_monetary_scales() {
    for kind in [
        BarrierType::UpAndIn,
        BarrierType::UpAndOut,
        BarrierType::DownAndIn,
        BarrierType::DownAndOut,
    ] {
        let up = matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut);
        let knock_in = matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn);
        for direction in [OptionType::Call, OptionType::Put] {
            for spot in [1e16, 1e150] {
                for sigma in [1e-12, 1e-16, 1e-20, 1e-200] {
                    let mut t = terms(kind);
                    t.option_type = direction;
                    t.strike = spot;
                    t.barrier_level = (if up { 1.2 } else { 0.8 }) * spot;
                    let context = PricingContext::new(
                        BlackScholesMertonParameters::new(0.0, 0.0, sigma).unwrap(),
                        spot,
                        t.effective_time,
                    )
                    .unwrap();
                    let actual = AnalyticBarrierEngine
                        .price(&BarrierOption::new(t).unwrap(), &context)
                        .unwrap();
                    let expected = if knock_in {
                        0.0
                    } else {
                        spot * sigma / (2.0 * std::f64::consts::PI).sqrt()
                    };
                    assert!(
                        (actual - expected).abs() <= 1e-12 * expected.abs(),
                        "{kind:?} {direction:?} {sigma} {actual} {expected}"
                    );
                }
            }
            let mut t = terms(kind);
            t.option_type = direction;
            t.barrier_level = if up { 120.0 } else { 80.0 };
            let unit = AnalyticBarrierEngine
                .price(
                    &BarrierOption::new(t.clone()).unwrap(),
                    &market(100.0, t.effective_time),
                )
                .unwrap();
            for scale in [1e-300, 1e300] {
                t.strike = 100.0 * scale;
                t.barrier_level = (if up { 120.0 } else { 80.0 }) * scale;
                let actual = AnalyticBarrierEngine
                    .price(
                        &BarrierOption::new(t.clone()).unwrap(),
                        &market(100.0 * scale, t.effective_time),
                    )
                    .unwrap();
                assert!((actual / scale - unit).abs() < 1e-9);
            }
        }
    }
}

#[test]
fn hit_rebates_match_independent_first_passage_integration_including_negative_rates() {
    // Integrate on squared elapsed time, independently of the engine's inverse-root transform.
    let integral = |distance: f64, drift: f64, sigma: f64, rate: f64| {
        let density = |fraction: f64| {
            if fraction == 0.0 {
                return 0.0;
            }
            let time = fraction * fraction;
            let z = (distance + drift * time) / (sigma * time.sqrt());
            2.0 * fraction * distance / (sigma * (2.0 * std::f64::consts::PI * time).sqrt() * time)
                * (-0.5 * z * z - rate * time).exp()
        };
        let n = 131_072;
        let mut sum = density(1.0);
        for i in 1..n {
            sum += (if i % 2 == 0 { 2.0 } else { 4.0 }) * density(f64::from(i) / f64::from(n));
        }
        sum / (3.0 * f64::from(n))
    };
    for drift in [-0.04, 0.0, 0.04] {
        for up in [false, true] {
            for distance in [0.001_f64, 0.1, 1.0] {
                let rate = -0.02;
                let sigma = 0.2;
                let dividend = rate - drift - 0.5 * sigma * sigma;
                let mut t = terms(if up {
                    BarrierType::UpAndOut
                } else {
                    BarrierType::DownAndOut
                });
                t.option_type = if up {
                    OptionType::Call
                } else {
                    OptionType::Put
                };
                t.barrier_level = 100.0 * (if up { distance } else { -distance }).exp();
                t.strike = t.barrier_level;
                t.rebate = 7.0;
                t.rebate_timing = RebateTiming::AtHit;
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(rate, dividend, sigma).unwrap(),
                    100.0,
                    t.effective_time,
                )
                .unwrap();
                let price = AnalyticBarrierEngine
                    .price(&BarrierOption::new(t).unwrap(), &context)
                    .unwrap();
                let expected =
                    7.0 * integral(distance, if up { -drift } else { drift }, sigma, rate);
                assert!(
                    (price - expected).abs() < 2e-8,
                    "{drift} {up} {distance}: {price} {expected}"
                );
            }
        }
    }
}

#[test]
fn scheduled_requests_recover_volatility_and_support_concurrent_reads() {
    let mut t = terms(BarrierType::DownAndOut);
    t.barrier_level = 80.0;
    t.observation_schedule = Some(fixture_schedule(
        vec![Date::new(2025, 1, 2).unwrap().start_of_day(), t.expiry_time],
        t.calendar.as_ref(),
    ));
    t.touch_state = Some(BarrierTouchState::Untouched);
    let option = BarrierOption::new(t.clone()).unwrap();
    let context = market(
        100.25,
        Timestamp::new(t.effective_time.date(), 12, 0, 0, 0).unwrap(),
    );
    let engine = AnalyticBarrierEngine;
    let result = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert!(result.require(Greek::Theta).unwrap().is_finite());
    let settings = ImpliedVolatilitySettings::new(0.15, 0.25);
    let sigma = implied_volatility(&engine, &option, &context, result.price(), settings).unwrap();
    assert!((sigma - 0.2).abs() < 1e-7);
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
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            engine
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap()
        });
        let second = engine
            .price_with_greeks(&option, &context, GreeksRequest::all())
            .unwrap();
        assert_eq!(first.join().unwrap().values(), second.values());
    });
}

#[test]
fn scheduled_knock_out_payoff_stops_at_the_contractual_expiry_barrier() -> Result<()> {
    let engine = AnalyticBarrierEngine;
    for (kind, direction, strike) in [
        (BarrierType::UpAndOut, OptionType::Call, 120.0 - 1e-6),
        (BarrierType::DownAndOut, OptionType::Put, 120.0 + 1e-6),
    ] {
        let mut terms = terms(kind);
        terms.option_type = direction;
        terms.strike = strike;
        let calendar = TradingCalendar::all_days();
        terms.observation_schedule = Some(ObservationSchedule::monthly(
            terms.effective_time,
            terms.expiry_time,
            1,
            &calendar,
            terms.expiry_time.time_of_day(),
        )?);
        let spot = if kind == BarrierType::UpAndOut {
            100.0
        } else {
            140.0
        };
        let context = market(spot, terms.effective_time);
        let bound = (-0.05_f64).exp() * (strike - terms.barrier_level).abs();
        let price = engine.price(&BarrierOption::new(terms)?, &context)?;
        assert!(price > 0.0 && price <= bound, "{kind:?}: {price} > {bound}");
    }
    Ok(())
}

#[test]
fn scheduled_bgk_domain_flat_rate_restrictions_and_solver_failures_are_explicit() {
    for (kind, level, sign, outside) in [
        (BarrierType::UpAndOut, 120.0, 1.0, 150.0),
        (BarrierType::DownAndOut, 80.0, -1.0, 50.0),
    ] {
        let mut t = terms(kind);
        t.barrier_level = level;
        // The paying region stays on the surviving side of both barriers.
        t.option_type = if kind == BarrierType::UpAndOut {
            OptionType::Put
        } else {
            OptionType::Call
        };
        t.observation_schedule = Some(fixture_schedule(
            vec![t.expiry_time.add_days(-1).unwrap(), t.expiry_time],
            t.calendar.as_ref(),
        ));
        t.touch_state = Some(BarrierTouchState::Untouched);
        let scheduled = BarrierOption::new(t.clone()).unwrap();
        let context = market(
            100.0,
            Timestamp::new(t.effective_time.date(), 12, 0, 0, 0).unwrap(),
        );
        let spacing = context.valuation_time().years_until(t.expiry_time) / 2.0;
        t.observation_schedule = None;
        t.barrier_level *= (sign * 0.582_597_157_939_010_7_f64 * 0.2 * spacing.sqrt()).exp();
        let continuous = BarrierOption::new(t.clone()).unwrap();
        assert!(
            (AnalyticBarrierEngine.price(&scheduled, &context).unwrap()
                - AnalyticBarrierEngine.price(&continuous, &context).unwrap())
            .abs()
                < 1e-11
        );
        let outside = context
            .replace(PricingContextChanges {
                spot_price: Some(outside),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            AnalyticBarrierEngine
                .price(&scheduled, &outside)
                .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    let t = terms(BarrierType::UpAndOut);
    let option = BarrierOption::new(t.clone())
        .unwrap()
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let context = market(100.0, t.effective_time);
    let curve = RateTermStructure::new(
        t.effective_time,
        vec![t.expiry_time, (t.expiry_time).add_days(1).unwrap()],
        vec![0.95, (0.95) * 0.99],
    )
    .unwrap();
    let model = context
        .model_parameters()
        .as_bsm()
        .unwrap()
        .replace(BlackScholesMertonParameterChanges {
            risk_free_rate: Some(curve.into()),
            ..Default::default()
        })
        .unwrap();
    let curved = context
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        AnalyticBarrierEngine
            .price_with_greeks(&option, &curved, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let controls = ImpliedVolatilitySettings::new(-0.1, 4.0);
    assert!(matches!(
        implied_volatility(&AnalyticBarrierEngine, &option, &curved, 1.0, controls).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        implied_volatility(&AnalyticBarrierEngine, &option, &context, 1.0, controls).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let controls = ImpliedVolatilitySettings::new(0.15, 0.25);
    assert!(matches!(
        implied_volatility(&AnalyticBarrierEngine, &option, &context, -1.0, controls).unwrap_err(),
        Error::RootNotBracketed(_)
    ));
    assert_eq!(option.touch_state(), Some(BarrierTouchState::Untouched));
    let resolved = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    let later = market(100.0, Date::new(2025, 1, 2).unwrap().start_of_day());
    assert!(matches!(
        implied_volatility(&AnalyticBarrierEngine, &resolved, &later, 0.0, controls).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
}

#[test]
fn quantlib_reference_prices_cover_direction_activation_and_rebate_timing() {
    // QuantLib 1.43 analytic barriers; expiry knock-out rebates use an independent bond/knock-in portfolio.
    for (kind, direction, timing, expected) in [
        (
            BarrierType::UpAndIn,
            OptionType::Call,
            RebateTiming::AtExpiry,
            12.232_027_467_703_755,
        ),
        (
            BarrierType::UpAndIn,
            OptionType::Put,
            RebateTiming::AtExpiry,
            4.368_127_409_260_037,
        ),
        (
            BarrierType::UpAndOut,
            OptionType::Call,
            RebateTiming::AtHit,
            3.718_230_415_424_074_4,
        ),
        (
            BarrierType::UpAndOut,
            OptionType::Call,
            RebateTiming::AtExpiry,
            3.653_584_011_955_294,
        ),
        (
            BarrierType::UpAndOut,
            OptionType::Put,
            RebateTiming::AtHit,
            8.685_205_593_263_646,
        ),
        (
            BarrierType::UpAndOut,
            OptionType::Put,
            RebateTiming::AtExpiry,
            8.620_559_189_794_864,
        ),
        (
            BarrierType::DownAndIn,
            OptionType::Call,
            RebateTiming::AtExpiry,
            5.087_560_973_330_836,
        ),
        (
            BarrierType::DownAndIn,
            OptionType::Put,
            RebateTiming::AtExpiry,
            9.591_264_766_055_238,
        ),
        (
            BarrierType::DownAndOut,
            OptionType::Call,
            RebateTiming::AtHit,
            10.835_112_903_397_224,
        ),
        (
            BarrierType::DownAndOut,
            OptionType::Call,
            RebateTiming::AtExpiry,
            10.798_050_506_328_213,
        ),
        (
            BarrierType::DownAndOut,
            OptionType::Put,
            RebateTiming::AtHit,
            3.434_484_230_068_676_4,
        ),
        (
            BarrierType::DownAndOut,
            OptionType::Put,
            RebateTiming::AtExpiry,
            3.397_421_832_999_665_3,
        ),
    ] {
        let mut t = terms(kind);
        t.option_type = direction;
        t.barrier_level = if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
            120.0
        } else {
            80.0
        };
        t.rebate = 7.0;
        t.rebate_timing = timing;
        let context = market(100.0, t.effective_time);
        let actual = AnalyticBarrierEngine
            .price(&BarrierOption::new(t).unwrap(), &context)
            .unwrap();
        assert!((actual - expected).abs() < 1e-8);
    }
}

#[test]
fn continuous_knock_in_rebate_preserves_survival_one_float_from_the_barrier() -> Result<()> {
    let mut t = terms(BarrierType::UpAndIn);
    t.strike = 1000.0;
    t.barrier_level = libm::nextafter(100.0, f64::INFINITY);
    t.rebate = 1e15;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.02, 0.2)?,
        100.0,
        t.effective_time,
    )?;
    // Zero log drift gives the reflection-principle survival probability directly.
    let distance = ((t.barrier_level - 100.0) / 100.0).ln_1p();
    let expected = t.rebate * (-0.04_f64).exp() * libm::erf(distance / (0.2 * 2.0_f64.sqrt()));
    let price = AnalyticBarrierEngine.price(&BarrierOption::new(t)?, &context)?;
    assert!((price - expected).abs() < 1e-13, "{price} != {expected}");
    Ok(())
}

#[test]
fn rare_hit_rebates_survive_tail_scaling_and_cancellation_is_nonnegative() {
    for up in [false, true] {
        for rate in [-0.03, 0.0, 0.04] {
            for amount in [10.0, 1e9, 1e300] {
                let barrier: f64 = if up { 500.0 } else { 20.0 };
                let distance = (barrier / 100.0).ln().abs();
                let drift = (if up { 1.0 } else { -1.0 }) * (rate - 0.01 - 0.02);
                let normal = |x: f64| 0.5 * libm::erfc(-x / std::f64::consts::SQRT_2);
                let probability = normal((drift - distance) / 0.2)
                    + (2.0 * drift * distance / 0.04).exp() * normal((-drift - distance) / 0.2);
                let expected = amount * (-rate).exp() * probability;
                let mut t = terms(if up {
                    BarrierType::UpAndOut
                } else {
                    BarrierType::DownAndOut
                });
                t.option_type = if up {
                    OptionType::Call
                } else {
                    OptionType::Put
                };
                t.strike = if up { 1000.0 } else { 10.0 };
                t.barrier_level = barrier;
                t.rebate = amount;
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(rate, 0.01, 0.2).unwrap(),
                    100.0,
                    t.effective_time,
                )
                .unwrap();
                let actual = AnalyticBarrierEngine
                    .price(&BarrierOption::new(t).unwrap(), &context)
                    .unwrap();
                assert!(actual > 0.0);
                assert!((actual / expected - 1.0).abs() < 1e-11);
            }
        }
    }
    let mut t = terms(BarrierType::UpAndIn);
    t.option_type = OptionType::Put;
    t.strike = 187.0;
    t.barrier_level = 127.0;
    t.expiry_time = Date::new(2025, 2, 1).unwrap().start_of_day();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.01, 0.0, 0.09).unwrap(),
        100.0,
        t.effective_time,
    )
    .unwrap();
    let actual = AnalyticBarrierEngine
        .price(&BarrierOption::new(t).unwrap(), &context)
        .unwrap();
    assert!((0.0..1e-10).contains(&actual));
}

#[test]
fn contract_calendars_reject_closed_observations_on_construction_and_replacement() {
    let mut t = terms(BarrierType::UpAndOut);
    t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
    let option = BarrierOption::new(t.clone()).unwrap();
    let closed = TradingCalendar::new(|_| false, 365).unwrap();
    assert!(matches!(
        option.replace(BarrierOptionChanges {
            calendar: Some(closed),
            ..Default::default()
        }),
        Err(Error::InvalidInput(_))
    ));
    t.observation_schedule = Some(fixture_schedule(
        vec![Date::new(2025, 1, 4).unwrap().start_of_day()],
        Some(&TradingCalendar::all_days()),
    ));
    t.calendar = Some(TradingCalendar::weekdays());
    assert!(matches!(BarrierOption::new(t), Err(Error::InvalidInput(_))));
}
