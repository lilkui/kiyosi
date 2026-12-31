#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::*;

fn day(y: i32, m: u32, d: u32) -> Timestamp {
    Date::new(y, m, d).unwrap().start_of_day()
}
fn terms(kind: BarrierType) -> BinaryBarrierTerms {
    BinaryBarrierTerms::new(
        OptionType::Call,
        100.0,
        day(2025, 1, 1),
        day(2026, 1, 1),
        120.0,
        kind,
    )
}
fn market(spot: f64, time: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        spot,
        time,
    )
    .unwrap()
}

#[test]
fn rising_deterministic_path_cannot_knock_in_and_finish_below_the_same_level() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let flat = RateTermStructure::flat(0.03_f64.ln_1p(), None)?;
    let curve = RateTermStructure::new(start, vec![start.add_days(550)?], vec![0.94])?;
    for (rate, level, dates) in [
        (flat, 103.0, vec![end]),
        // An earlier fixing must not change rounding at the interpolated expiry.
        (curve, 104.191_750_248_957_33, vec![start.add_days(2)?, end]),
    ] {
        let mut terms = BinaryBarrierTerms::new(
            OptionType::Put,
            level,
            start,
            end,
            level,
            BarrierType::UpAndIn,
        );
        let expiry_only = dates.len() == 1;
        terms.observation_schedule = Some(fixture_schedule(dates, None));
        let option = BinaryBarrierOption::cash(terms, 10.0)?;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.0)?,
            100.0,
            start,
        )?;
        if expiry_only {
            assert_eq!(AnalyticBinaryBarrierEngine.price(&option, &context)?, 0.0);
        }
        assert_eq!(
            FiniteDifferenceBinaryBarrierEngine::default().price(&option, &context)?,
            0.0
        );
    }
    Ok(())
}

#[test]
fn implied_volatility_checks_whether_expiry_can_activate_the_binary_payoff() -> Result<()> {
    let engine = AnalyticBinaryBarrierEngine;
    let mut terms = terms(BarrierType::UpAndIn);
    terms.option_type = OptionType::Put;
    terms.strike = terms.barrier_level;
    terms.observation_schedule = Some(fixture_schedule(
        vec![terms.effective_time, terms.expiry_time],
        None,
    ));
    let context = market(120.0, terms.effective_time.add_days(1)?);
    terms.touch_state = Some(BarrierTouchState::Untouched);
    let untouched = BinaryBarrierOption::cash(terms.clone(), 10.0)?;
    let settings = ImpliedVolatilitySettings::new(0.1, 0.3);
    assert!(matches!(
        implied_volatility(&engine, &untouched, &context, 0.0, settings),
        Err(Error::UnsupportedOperation(_))
    ));

    terms.touch_state = Some(BarrierTouchState::Touched);
    let touched = BinaryBarrierOption::cash(terms, 10.0)?;
    let quote = engine.price(&touched, &context)?;
    assert!((implied_volatility(&engine, &touched, &context, quote, settings)? - 0.2).abs() < 1e-7);
    Ok(())
}

#[test]
fn scheduled_asset_touch_payment_timings_match_without_dividends() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    for (kind, level) in [
        (BarrierType::UpAndIn, 120.0),
        (BarrierType::DownAndIn, 80.0),
    ] {
        let mut terms = TouchOptionTerms::new(start, end, level, kind);
        terms.observation_schedule = Some(fixture_schedule(vec![start.add_days(180)?, end], None));
        terms.settlement_timing = SettlementTiming::AtExpiry;
        let expiry =
            AnalyticBinaryBarrierEngine.price(&TouchOption::asset(terms.clone())?, &context)?;
        terms.settlement_timing = SettlementTiming::AtHit;
        let at_hit = AnalyticBinaryBarrierEngine.price(&TouchOption::asset(terms)?, &context)?;
        assert!(
            (at_hit - expiry).abs() < 1e-11,
            "{kind:?}: {at_hit} vs {expiry}"
        );
    }
    Ok(())
}

#[test]
fn scheduled_cash_touch_payment_timings_match_at_zero_rates() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = start.add_days(365)?;
    let dividend = 0.05_f64;
    let spot = 100.0;
    let barrier = spot * (-dividend).exp();
    let payout = 1e8;
    let mut terms = TouchOptionTerms::new(start, end, barrier, BarrierType::DownAndIn);
    terms.observation_schedule = Some(ObservationSchedule::new(
        vec![start.add_days(182)?, end],
        start,
        end,
        &TradingCalendar::all_days(),
    )?);
    for volatility in [0.2, 0.0001, 0.000_001] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, dividend, volatility)?,
            spot,
            start,
        )?;
        terms.settlement_timing = SettlementTiming::AtExpiry;
        let expiry = AnalyticBinaryBarrierEngine
            .price(&TouchOption::cash(terms.clone(), payout)?, &context)?;
        terms.settlement_timing = SettlementTiming::AtHit;
        let at_hit = AnalyticBinaryBarrierEngine
            .price(&TouchOption::cash(terms.clone(), payout)?, &context)?;
        assert!(
            (at_hit - expiry).abs() < 1e-3,
            "{volatility}: {at_hit} vs {expiry}"
        );
    }
    Ok(())
}

#[test]
fn remote_at_hit_cash_touch_rounds_to_zero_with_negative_rates() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = start.add_days(7)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(-0.01, -0.01, 0.005)?,
        100.0,
        start,
    )?;
    let mut terms = TouchOptionTerms::new(start, end, 120.0, BarrierType::UpAndIn);
    terms.settlement_timing = SettlementTiming::AtHit;
    // The barrier is over 260 standard deviations away, even before the adverse drift.
    for payout in [1e6, 1e300] {
        let option = TouchOption::cash(terms.clone(), payout)?;
        assert_eq!(AnalyticBinaryBarrierEngine.price(&option, &context)?, 0.0);
    }
    Ok(())
}

#[test]
fn deterministic_touch_time_bumps_preserve_the_payout() -> Result<()> {
    use std::time::Duration;

    let start = day(2025, 1, 1);
    let end = start.add_days(365)?;
    let valuation = start.add_days(1)?;
    let rate = 0.05;
    let barrier = 120.0;
    let payout = 10.0;
    let carry = rate * valuation.years_until(end);
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, 0.0, 0.0)?,
        barrier * (5e-8 - carry).exp(),
        valuation,
    )?;
    let mut terms = TouchOptionTerms::new(start, end, barrier, BarrierType::UpAndIn);
    terms.touch_state = Some(BarrierTouchState::Untouched);
    let option = TouchOption::cash(terms, payout)?;
    let request = GreeksRequest::new([Greek::Theta]);
    let finite_difference = FiniteDifferenceBinaryBarrierEngine::default();
    for engine in [
        &AnalyticBinaryBarrierEngine as &dyn PricingEngine<TouchOption>,
        &finite_difference,
    ] {
        let quote = |time_shift| {
            engine.price_with_greeks_with_settings(
                &option,
                &context,
                request,
                NumericalShiftSettings {
                    time_shift,
                    ..Default::default()
                },
            )
        };
        let wide = quote(Some(Duration::from_secs(3_600)))?;
        assert_eq!(wide.status(Greek::Theta), GreekStatus::StencilUnavailable);
        let expected = rate * payout * (-carry).exp();
        for theta in [
            quote(None)?.require(Greek::Theta)?,
            quote(Some(Duration::from_secs(1)))?.require(Greek::Theta)?,
        ] {
            assert!((theta - expected).abs() < 1e-7, "{theta} vs {expected}");
        }
    }
    Ok(())
}

#[test]
fn scheduled_binary_knock_out_is_bounded_by_the_contractual_expiry_band() -> Result<()> {
    let engine = AnalyticBinaryBarrierEngine;
    let payout = 10.0;
    for (kind, direction, spot, strike) in [
        (BarrierType::UpAndOut, OptionType::Call, 100.0, 120.0 - 1e-6),
        (
            BarrierType::DownAndOut,
            OptionType::Put,
            140.0,
            120.0 + 1e-6,
        ),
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
        let context = market(spot, terms.effective_time);
        // Ignore the earlier observations to bound the discounted expiry-band probability.
        let bound = |level: f64| {
            let z = ((level / spot).ln() - (0.04 - 0.01 - 0.5 * 0.2 * 0.2)) / 0.2;
            0.5 * libm::erfc(-z / std::f64::consts::SQRT_2)
        };
        let bound = payout * (-0.04_f64).exp() * (bound(strike) - bound(terms.barrier_level)).abs();
        let price = engine.price(&BinaryBarrierOption::cash(terms, payout)?, &context)?;
        assert!(price > 0.0 && price <= bound, "{kind:?}: {price} > {bound}");
    }
    Ok(())
}

#[test]
fn expiry_touch_and_binary_use_only_the_terminal_payoff() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let valuation = end.add_days(-31)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.02, 0.0, 0.2)?,
        105.0,
        valuation,
    )?;
    let calendar = TradingCalendar::all_days();
    let engine = AnalyticBinaryBarrierEngine;
    let time = valuation.years_until(end);
    let standardized = |level: f64| (105.0 / level).ln() / (0.2 * time.sqrt());
    let normal = |x: f64| 0.5 * libm::erfc(-x / std::f64::consts::SQRT_2);
    let discount = (-0.02 * time).exp();
    for past in [1, 333] {
        let mut times = (1..=past)
            .map(|offset| start.add_days(offset))
            .collect::<Result<Vec<_>>>()?;
        times.push(end);
        let schedule = fixture_schedule(times, Some(&calendar));
        let mut touch = TouchOptionTerms::new(start, end, 110.0, BarrierType::UpAndIn);
        touch.observation_schedule = Some(schedule.clone());
        touch.touch_state = Some(BarrierTouchState::Untouched);
        for timing in [SettlementTiming::AtExpiry, SettlementTiming::AtHit] {
            touch.settlement_timing = timing;
            let quote = engine.price(&TouchOption::cash(touch.clone(), 100.0)?, &context)?;
            let expected = 100.0 * discount * normal(standardized(110.0));
            assert!((quote - expected).abs() < 1e-12);
        }
        let mut binary = BinaryBarrierTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            110.0,
            BarrierType::UpAndOut,
        );
        binary.observation_schedule = Some(schedule);
        binary.touch_state = Some(BarrierTouchState::Untouched);
        let quote = engine.price(&BinaryBarrierOption::cash(binary, 100.0)?, &context)?;
        let expected =
            100.0 * discount * (normal(standardized(100.0)) - normal(standardized(110.0)));
        assert!((quote - expected).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn binary_knock_out_preserves_the_narrow_paying_band() -> Result<()> {
    // Integrate the absorbed lognormal density against cash and asset payoffs.
    let barrier = 100.0;
    for (spot, strike, option_type, kind, cash, asset) in [
        (
            90.0,
            99.999_999_9,
            OptionType::Call,
            BarrierType::UpAndOut,
            4.482_797_443_043_23e-6,
            4.482_797_440_054_69e-16,
        ),
        (
            110.0,
            100.000_000_1,
            OptionType::Put,
            BarrierType::DownAndOut,
            4.158_714_654_178_19e-6,
            4.158_714_656_950_66e-16,
        ),
        (
            90.0,
            libm::nextafter(barrier, 0.0),
            OptionType::Call,
            BarrierType::UpAndOut,
            9.052_938_406_894_2e-20,
            9.052_938_406_894_2e-30,
        ),
    ] {
        let mut terms = terms(kind);
        terms.barrier_level = barrier;
        terms.strike = strike;
        terms.option_type = option_type;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.02, 0.0, 0.2)?,
            spot,
            terms.effective_time,
        )?;
        for (contract, expected) in [
            (BinaryBarrierOption::cash(terms.clone(), 1e12)?, cash),
            (BinaryBarrierOption::asset(terms)?, asset),
        ] {
            let quote = AnalyticBinaryBarrierEngine.price(&contract, &context)?;
            assert!(
                (quote / expected - 1.0).abs() < 1e-11,
                "{quote} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn binary_knock_out_preserves_survival_when_drift_carries_spot_past_the_barrier() -> Result<()> {
    let mut t = terms(BarrierType::UpAndOut);
    t.barrier_level = 110.0;
    let start = t.effective_time;
    let touch = TouchOptionTerms::new(start, t.expiry_time, t.barrier_level, t.barrier_type);
    let no_touch = TouchOption::cash(touch, 1.0)?;
    let call = BinaryBarrierOption::cash(t, 1.0)?;
    let engine = AnalyticBinaryBarrierEngine;
    // Decimal prices from generate_barrier_references.py.
    for (rate, expected) in [
        (0.26, 4.017_445_538_538_974e-17),
        (0.27, 5.280_458_882_830_267e-19),
    ] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.02)?,
            100.0,
            start,
        )?;
        let price = engine.price(&call, &context)?;
        let bound = engine.price(&no_touch, &context)?;
        assert!(price <= bound * (1.0 + 1e-12), "{price} exceeds {bound}");
        assert!(
            (price / expected - 1.0).abs() < 1e-12,
            "{price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn binary_barriers_preserve_remote_payoff_tails() -> Result<()> {
    // 100-digit Decimal prices from generate_barrier_references.py.
    for (kind, cash, asset) in [
        (
            BarrierType::DownAndIn,
            7.251_623_680_694_244e-24,
            7.244_513_748_577_225e-22,
        ),
        (
            BarrierType::DownAndOut,
            7.081_875_178_139_378e-29,
            7.081_643_013_616_497e-27,
        ),
    ] {
        let mut t = terms(kind);
        t.barrier_level = 99.99;
        t.option_type = OptionType::Put;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.1, 0.0, 0.01)?,
            100.0,
            t.effective_time,
        )?;
        for (option, expected) in [
            (BinaryBarrierOption::cash(t.clone(), 1.0)?, cash),
            (BinaryBarrierOption::asset(t)?, asset),
        ] {
            let price = AnalyticBinaryBarrierEngine.price(&option, &context)?;
            assert!(
                (price / expected - 1.0).abs() < 1e-8,
                "{price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn adjacent_knock_out_retains_a_small_fraction_of_surviving_cash() -> Result<()> {
    let mut t = terms(BarrierType::UpAndOut);
    t.barrier_level = 100.0;
    let spot = libm::nextafter(t.barrier_level, 0.0);
    // Integrate 2xy times the drifted normal density from the wall to the strike,
    // with initial distance x and terminal distance y in standard deviations.
    for (sigma, dividend, strike, expected) in [
        (0.2, 0.0, 99.0, 7.141_852_343_92e-17),
        (
            0.005,
            0.124_987_5,
            100.0 * (-0.1_f64).exp(),
            3.228_461_640_81e-17,
        ),
    ] {
        let model = BlackScholesMertonParameters::new(0.0, dividend, sigma)?;
        let context = PricingContext::new(model, spot, t.effective_time)?;
        t.strike = strike;
        let option = BinaryBarrierOption::cash(t.clone(), 100.0)?;
        let price = AnalyticBinaryBarrierEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-9,
            "{price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn no_touch_preserves_survival_at_adjacent_barriers() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let sigma = 0.25;
    let spot = 1e16_f64;
    for (barrier, kind) in [
        (libm::nextafter(spot, f64::INFINITY), BarrierType::UpAndOut),
        (libm::nextafter(spot, 0.0), BarrierType::DownAndOut),
    ] {
        let relative = ((barrier - spot) / spot).ln_1p().abs();
        let survival = libm::erf(relative / (sigma * std::f64::consts::SQRT_2));
        let terms = TouchOptionTerms::new(start, end, barrier, kind);
        for (contract, rate) in [
            (TouchOption::cash(terms.clone(), spot)?, 0.03125_f64),
            (TouchOption::asset(terms.clone())?, -0.03125),
        ] {
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(rate, 0.0, sigma)?,
                spot,
                start,
            )?;
            let discount = if contract.payout().is_some() {
                (-rate).exp()
            } else {
                1.0
            };
            let expected = spot * discount * survival;
            let price = AnalyticBinaryBarrierEngine.price(&contract, &context)?;
            assert!(
                (price / expected - 1.0).abs() < 1e-12,
                "{price} vs {expected}"
            );
            let direction = if kind == BarrierType::UpAndOut {
                OptionType::Put
            } else {
                OptionType::Call
            };
            let binary_price = |direction, strike| {
                let terms = BinaryBarrierTerms::new(direction, strike, start, end, barrier, kind);
                let binary = if contract.payout().is_some() {
                    BinaryBarrierOption::cash(terms, spot)?
                } else {
                    BinaryBarrierOption::asset(terms)?
                };
                AnalyticBinaryBarrierEngine.price(&binary, &context)
            };
            let price = binary_price(direction, barrier)?;
            assert!(
                (price / expected - 1.0).abs() < 1e-12,
                "{direction:?} at {barrier}: {price} vs {expected}"
            );
            // At zero log drift the limiting survival density is proportional to y exp(-y²/2).
            for distance in [0.05_f64, 1.0, 4.0] {
                let sign = if kind == BarrierType::UpAndOut {
                    -1.0
                } else {
                    1.0
                };
                let strike = barrier * (sign * sigma * distance).exp();
                let tail = binary_price(direction, strike)?;
                let sum = binary_price(OptionType::Call, strike)?
                    + binary_price(OptionType::Put, strike)?;
                let expected_tail = expected * (-0.5 * distance * distance).exp();
                assert!(
                    (tail / expected_tail - 1.0).abs() < 1e-11,
                    "{tail} vs {expected_tail}"
                );
                assert!((sum / expected - 1.0).abs() < 1e-12, "{sum} vs {expected}");
            }
        }
    }
    Ok(())
}

#[test]
fn binary_branches_preserve_in_out_parity() {
    let engine = AnalyticBinaryBarrierEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        for (inside, outside, level) in [
            (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.0),
            (BarrierType::DownAndIn, BarrierType::DownAndOut, 80.0),
        ] {
            for strike in [70.0, 80.0, 100.0, 120.0, 130.0] {
                for asset in [false, true] {
                    let mut t = terms(inside);
                    t.option_type = direction;
                    t.strike = strike;
                    t.barrier_level = level;
                    let vanilla = if asset {
                        DigitalOption::asset_or_nothing(
                            direction,
                            strike,
                            t.effective_time,
                            t.expiry_time,
                        )
                    } else {
                        DigitalOption::cash_or_nothing(
                            direction,
                            strike,
                            10.0,
                            t.effective_time,
                            t.expiry_time,
                        )
                    }
                    .unwrap();
                    let make = |t| {
                        if asset {
                            BinaryBarrierOption::asset(t)
                        } else {
                            BinaryBarrierOption::cash(t, 10.0)
                        }
                        .unwrap()
                    };
                    let context = market(100.0, t.effective_time);
                    let a = engine.price(&make(t.clone()), &context).unwrap();
                    t.barrier_type = outside;
                    let b = engine.price(&make(t), &context).unwrap();
                    let expected = AnalyticDigitalEngine.price(&vanilla, &context).unwrap();
                    assert!(
                        (a + b - expected).abs() < 1e-10,
                        "{direction:?} {inside:?} {strike} {asset}: {a} + {b} != {expected}"
                    );
                }
            }
        }
    }
}

fn touch(kind: BarrierType) -> TouchOptionTerms {
    TouchOptionTerms::new(day(2025, 1, 1), day(2026, 1, 1), 120.0, kind)
}

#[test]
fn touch_barrier_types_select_the_payment_condition() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        100.0,
        start,
    )?;
    for (inside, outside, level) in [
        (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.0),
        (BarrierType::DownAndIn, BarrierType::DownAndOut, 80.0),
    ] {
        let terms = |kind| TouchOptionTerms::new(start, end, level, kind);
        for (option, expected) in [
            (TouchOption::cash(terms(inside), 10.0)?, 0.0),
            (TouchOption::cash(terms(outside), 10.0)?, 10.0),
            (TouchOption::asset(terms(inside))?, 0.0),
            (TouchOption::asset(terms(outside))?, 100.0),
        ] {
            assert_eq!(
                AnalyticBinaryBarrierEngine.price(&option, &context)?,
                expected
            );
        }
    }
    Ok(())
}

#[test]
fn strict_prior_history_and_current_settlement_are_distinct() {
    let engine = AnalyticBinaryBarrierEngine;
    for asset in [false, true] {
        for timing in [SettlementTiming::AtHit, SettlementTiming::AtExpiry] {
            let mut t = touch(BarrierType::UpAndIn);
            t.settlement_timing = timing;
            let option = if asset {
                TouchOption::asset(t)
            } else {
                TouchOption::cash(t, 10.0)
            }
            .unwrap();
            assert_eq!(option.touch_state(), None);
            let now = engine
                .price(&option, &market(130.0, day(2025, 1, 1)))
                .unwrap();
            let amount = if asset { 130.0 } else { 10.0 };
            let expected = if timing == SettlementTiming::AtHit {
                amount
            } else {
                amount * (-if asset { 0.01_f64 } else { 0.04_f64 }).exp()
            };
            assert!((now - expected).abs() < 1e-12);
            assert!(matches!(
                engine
                    .price(&option, &market(130.0, day(2025, 1, 2)))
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
                engine
                    .price(&known, &market(130.0, day(2025, 1, 1)))
                    .unwrap_err(),
                Error::InvalidInput(_)
            ));
            let later = market(100.0, day(2025, 7, 1));
            let expected = if timing == SettlementTiming::AtHit {
                0.0
            } else {
                (if asset { 100.0 } else { 10.0 })
                    * (-if asset { 0.01_f64 } else { 0.04_f64 } * 184.0 / 365.0).exp()
            };
            assert!((engine.price(&known, &later).unwrap() - expected).abs() < 1e-12);
            assert_eq!(
                known
                    .replace(TouchOptionChanges {
                        touch_state: Some(None),
                        ..Default::default()
                    })
                    .unwrap(),
                option
            );
            let quote = engine.price(&known, &later).unwrap();
            assert!(matches!(
                implied_volatility(
                    &engine,
                    &known,
                    &later,
                    quote,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                )
                .unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
            assert!(matches!(
                implied_volatility(
                    &engine,
                    &option,
                    &market(130.0, day(2025, 1, 1)),
                    now,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0),
                )
                .unwrap_err(),
                Error::UnsupportedOperation(_)
            ));
        }
    }
    for kind in [BarrierType::UpAndIn, BarrierType::UpAndOut] {
        let option = BinaryBarrierOption::cash(terms(kind), 10.0).unwrap();
        assert!(matches!(
            engine
                .price(&option, &market(130.0, day(2025, 7, 1)))
                .unwrap_err(),
            Error::MissingHistory(_)
        ));
        let paid = option
            .replace(BinaryBarrierOptionChanges {
                touch_state: Some(Some(BarrierTouchState::Touched)),
                ..Default::default()
            })
            .unwrap();
        let quote = engine
            .price(&paid, &market(100.0, day(2025, 7, 1)))
            .unwrap();
        assert_eq!(quote == 0.0, kind == BarrierType::UpAndOut);
        assert_eq!(option.touch_state(), None);
    }
}

#[test]
fn schedules_stop_monitoring_and_only_observe_at_midnight() {
    let engine = AnalyticBinaryBarrierEngine;
    let fixing = day(2025, 1, 2);
    for kind in [BarrierType::UpAndIn, BarrierType::UpAndOut] {
        let mut t = touch(kind);
        t.observation_schedule = Some(fixture_schedule(vec![fixing], t.calendar.as_ref()));
        let unknown = TouchOption::cash(t.clone(), 10.0).unwrap();
        assert!(engine.price(&unknown, &market(120.0, fixing)).is_ok());
        assert!(matches!(
            engine
                .price(&unknown, &market(100.0, day(2025, 1, 3)))
                .unwrap_err(),
            Error::MissingHistory(_)
        ));
        t.touch_state = Some(BarrierTouchState::Untouched);
        let option = TouchOption::cash(t.clone(), 10.0).unwrap();
        let expected = if kind == BarrierType::UpAndIn {
            0.0
        } else {
            10.0 * (-0.04_f64 * 363.0 / 365.0).exp()
        };
        assert!(
            (engine
                .price(&option, &market(130.0, day(2025, 1, 3)))
                .unwrap()
                - expected)
                .abs()
                < 1e-12
        );
        let intraday = market(130.0, fixing)
            .replace(PricingContextChanges {
                valuation_time: Some(Timestamp::new(fixing.date(), 0, 0, 0, 1).unwrap()),
                ..Default::default()
            })
            .unwrap();
        let price = engine.price(&option, &intraday).unwrap();
        assert_eq!(price == 0.0, kind == BarrierType::UpAndIn);
        t.touch_state = Some(BarrierTouchState::Touched);
        let touched = TouchOption::cash(t, 10.0).unwrap();
        assert!(matches!(
            engine.price(&touched, &market(120.0, fixing)).unwrap_err(),
            Error::InvalidInput(_)
        ));
        let mut b = terms(kind);
        b.observation_schedule = Some(fixture_schedule(vec![fixing], b.calendar.as_ref()));
        b.touch_state = Some(BarrierTouchState::Untouched);
        let binary = BinaryBarrierOption::cash(b, 10.0).unwrap();
        let value = engine
            .price(&binary, &market(130.0, day(2025, 1, 3)))
            .unwrap();
        assert_eq!(value == 0.0, kind == BarrierType::UpAndIn);
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &intraday,
                price,
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    let mut t = touch(BarrierType::UpAndIn);
    t.observation_schedule = Some(fixture_schedule(vec![fixing], t.calendar.as_ref()));
    assert!(matches!(
        engine
            .price(
                &TouchOption::cash(t.clone(), 10.0).unwrap(),
                &market(100.0, t.effective_time),
            )
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    t.observation_schedule = Some(fixture_schedule(
        vec![day(2025, 1, 4), t.expiry_time],
        Some(&TradingCalendar::all_days()),
    ));
    t.calendar = Some(TradingCalendar::weekdays());
    assert!(matches!(
        TouchOption::cash(t, 10.0),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn validation_expiry_and_numerical_analysis_preserve_contracts() {
    let engine = AnalyticBinaryBarrierEngine;
    let t = terms(BarrierType::UpAndOut);
    for payout in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        assert!(matches!(
            BinaryBarrierOption::cash(t.clone(), payout).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            TouchOption::cash(touch(BarrierType::UpAndIn), payout).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let mut invalid = t.clone();
    invalid.strike = 0.0;
    invalid.barrier_level = 0.0;
    assert!(matches!(
        BinaryBarrierOption::asset(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut invalid = touch(BarrierType::UpAndOut);
    invalid.settlement_timing = SettlementTiming::AtHit;
    assert!(matches!(
        TouchOption::asset(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    for level in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut invalid = touch(BarrierType::UpAndIn);
        invalid.barrier_level = level;
        assert!(matches!(
            TouchOption::asset(invalid).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let mut invalid = touch(BarrierType::UpAndIn);
    invalid.observation_schedule = Some(fixture_schedule(vec![], invalid.calendar.as_ref()));
    assert!(matches!(
        TouchOption::asset(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut invalid = t.clone();
    invalid.expiry_time = day(2024, 1, 1);
    assert!(matches!(
        BinaryBarrierOption::asset(invalid).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let option = BinaryBarrierOption::cash(t, 10.0)
        .unwrap()
        .replace(BinaryBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let context = market(100.0, day(2025, 1, 1));
    let result = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert!(Greek::ALL.into_iter().all(|g| result.get(g).is_some()));
    let controls = ImpliedVolatilitySettings::new(0.15, 0.25);
    assert!(
        (implied_volatility(&engine, &option, &context, result.price(), controls).unwrap() - 0.2)
            .abs()
            < 1e-6
    );

    for spot in [100.0, 120.0] {
        let expiry = market(spot, option.expiry_time());
        assert_eq!(engine.price(&option, &expiry).unwrap(), 0.0);
        let result = engine
            .price_with_greeks(&option, &expiry, GreeksRequest::all())
            .unwrap();
        for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
            assert_eq!(result.get(greek), None);
        }
        for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
            assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
        }
    }
    let boundary = engine
        .price_with_greeks(
            &option,
            &market(120.0, day(2025, 1, 1)),
            GreeksRequest::all(),
        )
        .unwrap();
    assert_eq!(boundary.get(Greek::Delta), None);
    assert_eq!(boundary.get(Greek::Gamma), None);
    let curve = RateTermStructure::new(
        context.valuation_time(),
        vec![
            option.expiry_time(),
            (option.expiry_time()).add_days(1).unwrap(),
        ],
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
    let curves = context
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &curves).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
    assert_eq!(option.payout(), Some(10.0));
}

#[test]
fn deterministic_scheduled_touch_discounts_before_scaling() -> Result<()> {
    let start = day(2025, 1, 4);
    let fixing = start.add_days(1)?;
    let expiry = start.add_days(3)?;
    let mut terms = TouchOptionTerms::new(start, expiry, 120.0, BarrierType::UpAndIn);
    terms.calendar = Some(TradingCalendar::all_days());
    terms.observation_schedule = Some(fixture_schedule(vec![fixing], terms.calendar.as_ref()));
    terms.settlement_timing = SettlementTiming::AtHit;
    let asset = TouchOption::asset(terms.clone())?;
    let cash = TouchOption::cash(terms, 1e300)?;
    let deterministic = PricingContext::new(
        BlackScholesMertonParameters::new(365_000.0, 7.3, 0.0)?,
        100.0,
        start,
    )?;
    let weekend_prefix = PricingContext::new(
        BlackScholesMertonParameters::new_with_variance_time_convention(
            365_000.0,
            7.3,
            0.2,
            VarianceTimeConvention::Business(TradingCalendar::weekdays()),
        )?,
        100.0,
        start,
    )?;
    for (option, expected) in [
        (asset, 100.0 * (-0.02_f64).exp()),
        (cash, 1e300 * (-500.0_f64).exp() * (-500.0_f64).exp()),
    ] {
        let analytic = AnalyticBinaryBarrierEngine.price(&option, &deterministic)?;
        let fd = FiniteDifferenceBinaryBarrierEngine::default().price(&option, &weekend_prefix)?;
        assert!((analytic / expected - 1.0).abs() < 1e-12);
        assert!((fd / expected - 1.0).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn first_hit_and_scheduled_prices_retain_scaled_tails() {
    let engine = AnalyticBinaryBarrierEngine;
    for up in [false, true] {
        let kind = if up {
            BarrierType::UpAndIn
        } else {
            BarrierType::DownAndIn
        };
        let ratio = (if up { 8.0_f64 } else { -8.0_f64 }).exp();
        for amount in [1e200, 1e300] {
            let expected = if up {
                1.332_529_530_174_435_5e-51
            } else {
                3.972_214_545_942_445_1e-48
            } * (amount / 1e300);
            for timing in [SettlementTiming::AtHit, SettlementTiming::AtExpiry] {
                let mut t = touch(kind);
                t.barrier_level = 100.0 * ratio;
                t.settlement_timing = timing;
                let option = TouchOption::cash(t.clone(), amount).unwrap();
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(0.0, 0.0, 0.2).unwrap(),
                    100.0,
                    t.effective_time,
                )
                .unwrap();
                let actual = engine.price(&option, &context).unwrap();
                assert!(
                    (actual / expected - 1.0).abs() < 1e-11,
                    "{actual} != {expected}"
                );
                t.barrier_level = amount;
                let asset = TouchOption::asset(t).unwrap();
                let asset_context = context
                    .replace(PricingContextChanges {
                        spot_price: Some(amount / ratio),
                        ..Default::default()
                    })
                    .unwrap();
                let actual = engine.price(&asset, &asset_context).unwrap();
                assert!((actual / expected - 1.0).abs() < 1e-11);
            }
        }
    }
    let normal = |z: f64| 0.5 * libm::erfc(-z / std::f64::consts::SQRT_2);
    let terminal = 1.7_f64.ln();
    let shifted = terminal + 0.582_597_157_939_010_7 / 2.0;
    let survive =
        normal(terminal + 0.5) - (-shifted).exp() * normal(terminal + 0.5 - 2.0 * shifted);
    for scale in [1.0, 1e306] {
        for (kind, expected) in [
            (BarrierType::UpAndIn, 1.0 - survive),
            (BarrierType::UpAndOut, survive),
        ] {
            let mut t = touch(kind);
            t.barrier_level = 170.0 * scale;
            t.observation_schedule = Some(fixture_schedule(
                vec![
                    day(2025, 4, 1),
                    day(2025, 7, 1),
                    day(2025, 10, 1),
                    t.expiry_time,
                ],
                t.calendar.as_ref(),
            ));
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 1.0).unwrap(),
                100.0 * scale,
                t.effective_time,
            )
            .unwrap();
            let value = engine
                .price(&TouchOption::cash(t.clone(), 1.0).unwrap(), &context)
                .unwrap();
            assert!((value - expected).abs() < 1e-12);
            if kind == BarrierType::UpAndIn {
                t.settlement_timing = SettlementTiming::AtHit;
                let value = engine
                    .price(&TouchOption::cash(t, 1.0).unwrap(), &context)
                    .unwrap();
                assert!((value - expected).abs() < 1e-11);
            }
        }
    }
}

#[test]
fn binary_prices_survive_variance_underflow_and_small_volatility_carry() {
    let engine = AnalyticBinaryBarrierEngine;
    for sigma in [1e-160, 1e-200] {
        for carry in [-0.3, -0.02, 0.0, 0.02, 0.3] {
            for (inside, outside, level, up) in [
                (BarrierType::UpAndIn, BarrierType::UpAndOut, 120.0, true),
                (BarrierType::DownAndIn, BarrierType::DownAndOut, 80.0, false),
            ] {
                for kind in [inside, outside] {
                    for direction in [OptionType::Call, OptionType::Put] {
                        for asset in [false, true] {
                            let mut t = terms(kind);
                            t.option_type = direction;
                            t.barrier_level = level;
                            let context = PricingContext::new(
                                BlackScholesMertonParameters::new(0.03, 0.03 - carry, sigma)
                                    .unwrap(),
                                100.0,
                                t.effective_time,
                            )
                            .unwrap();
                            let terminal = 100.0 * carry.exp();
                            let touched = if up {
                                terminal >= level
                            } else {
                                terminal <= level
                            };
                            let weight = if carry == 0.0 {
                                0.5
                            } else if (direction == OptionType::Call && terminal > 100.0)
                                || (direction == OptionType::Put && terminal < 100.0)
                            {
                                1.0
                            } else {
                                0.0
                            };
                            let expected = if (kind == inside) == touched {
                                (if asset { terminal } else { 10.0 }) * (-0.03_f64).exp() * weight
                            } else {
                                0.0
                            };
                            let option = if asset {
                                BinaryBarrierOption::asset(t)
                            } else {
                                BinaryBarrierOption::cash(t, 10.0)
                            }
                            .unwrap();
                            let actual = engine.price(&option, &context).unwrap();
                            assert!(
                                (actual - expected).abs() < 1e-11,
                                "{sigma} {carry} {kind:?} {direction:?}: {actual} != {expected}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn cash_one_touch_preserves_probability_at_the_forward_barrier() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let rate = 0.01_f64.ln_1p();
    let expected = 0.5 * (-rate).exp();
    for sigma in [1e-12, 1e-16] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, sigma)?,
            100.0,
            start,
        )?;
        for timing in [SettlementTiming::AtExpiry, SettlementTiming::AtHit] {
            let mut terms = TouchOptionTerms::new(start, end, 101.0, BarrierType::UpAndIn);
            terms.settlement_timing = timing;
            let contract = TouchOption::cash(terms, 1.0)?;
            let price = AnalyticBinaryBarrierEngine.price(&contract, &context)?;
            assert!((price - expected).abs() < 1e-6, "{timing:?}: {price}");
        }
    }
    Ok(())
}

#[test]
fn remote_knock_out_preserves_the_digital_price_at_an_exact_forward_strike() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let curve = |factor| RateTermStructure::new(start, vec![end], vec![factor]);
    let discount = 0.9375;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(curve(discount)?, curve(0.96875)?, 1e-18)?,
        93.75,
        start,
    )?;
    for (direction, level, kind) in [
        (OptionType::Call, 30.0, BarrierType::DownAndOut),
        (OptionType::Put, 150.0, BarrierType::UpAndOut),
    ] {
        let terms = BinaryBarrierTerms::new(direction, 96.875, start, end, level, kind);
        let option = BinaryBarrierOption::cash(terms, 1.0)?;
        let price = AnalyticBinaryBarrierEngine.price(&option, &context)?;
        // The remote barrier has negligible hit probability. Half the paths pay.
        assert!((price - 0.5 * discount).abs() < 1e-14, "{kind:?}: {price}");
    }
    Ok(())
}

#[test]
fn continuous_touch_includes_the_expiry_fixing_at_an_exact_forward_barrier() -> Result<()> {
    let start = day(2025, 1, 1);
    let end = day(2026, 1, 1);
    let discount = 0.625;
    let curve = RateTermStructure::new(start, vec![end], vec![discount])?;
    let engine = AnalyticBinaryBarrierEngine;
    for sigma in [1e-16, 1e-18, 1e-200] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(curve.clone(), 0.0, sigma)?,
            62.5,
            start,
        )?;
        let mut terms = TouchOptionTerms::new(start, end, 100.0, BarrierType::UpAndIn);
        let price = |terms| engine.price(&TouchOption::cash(terms, 1.0)?, &context);
        let continuous = price(terms.clone())?;
        terms.observation_schedule = Some(fixture_schedule(vec![end], None));
        let fixing = price(terms.clone())?;
        assert!(
            continuous >= fixing - 1e-14,
            "{sigma}: {continuous} < {fixing}"
        );
        // At vanishing volatility half the paths finish on either side of the forward.
        assert!((continuous - 0.5 * discount).abs() < 1e-14);
        terms.observation_schedule = None;
        terms.settlement_timing = SettlementTiming::AtHit;
        assert!((price(terms.clone())? - continuous).abs() < 1e-14);
        terms.settlement_timing = SettlementTiming::AtExpiry;
        terms.barrier_type = BarrierType::UpAndOut;
        assert!((price(terms)? + continuous - discount).abs() < 1e-14);
    }
    Ok(())
}

#[test]
fn touch_variance_underflow_retains_first_passage_and_half_probability_boundary() {
    let engine = AnalyticBinaryBarrierEngine;
    for up in [false, true] {
        let barrier: f64 = if up { 101.0 } else { 99.0 };
        let kind = if up {
            BarrierType::UpAndIn
        } else {
            BarrierType::DownAndIn
        };
        for sigma in [1e-160, 1e-200, f64::from_bits(1)] {
            for crossing in [false, true] {
                let dividend = if crossing {
                    if up { 0.0 } else { 0.1 }
                } else {
                    0.05
                };
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(0.05, dividend, sigma).unwrap(),
                    100.0,
                    day(2025, 1, 1),
                )
                .unwrap();
                let hit_time = if crossing {
                    ((barrier - 100.0) / 100.0).ln_1p() / (0.05 - dividend)
                } else {
                    0.0
                };
                for timing in [SettlementTiming::AtHit, SettlementTiming::AtExpiry] {
                    let mut t = touch(kind);
                    t.barrier_level = barrier;
                    t.settlement_timing = timing;
                    let discount = (-0.05
                        * if timing == SettlementTiming::AtHit {
                            hit_time
                        } else {
                            1.0
                        })
                    .exp();
                    let cash = TouchOption::cash(t.clone(), 1.0).unwrap();
                    let asset = TouchOption::asset(t).unwrap();
                    let expected = if crossing { discount } else { 0.0 };
                    assert!((engine.price(&cash, &context).unwrap() - expected).abs() < 1e-12);
                    let expected = if !crossing {
                        0.0
                    } else if timing == SettlementTiming::AtHit {
                        barrier * discount
                    } else {
                        100.0 * (-dividend).exp()
                    };
                    assert!((engine.price(&asset, &context).unwrap() - expected).abs() < 1e-10);
                }
                let mut t = touch(if up {
                    BarrierType::UpAndOut
                } else {
                    BarrierType::DownAndOut
                });
                t.barrier_level = barrier;
                let expected = if crossing { 0.0 } else { (-0.05_f64).exp() };
                assert!(
                    (engine
                        .price(&TouchOption::cash(t.clone(), 1.0).unwrap(), &context)
                        .unwrap()
                        - expected)
                        .abs()
                        < 1e-12
                );
                let expected = if crossing {
                    0.0
                } else {
                    100.0 * (-dividend).exp()
                };
                assert!(
                    (engine
                        .price(&TouchOption::asset(t).unwrap(), &context)
                        .unwrap()
                        - expected)
                        .abs()
                        < 1e-10
                );
            }
        }
        let drift = ((barrier - 100.0) / 100.0).ln_1p();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, -drift, 1e-200).unwrap(),
            100.0,
            day(2025, 1, 1),
        )
        .unwrap();
        let mut t = touch(kind);
        t.barrier_level = barrier;
        assert_eq!(
            engine
                .price(&TouchOption::cash(t, 1.0).unwrap(), &context)
                .unwrap(),
            0.5
        );
    }
}

#[test]
fn overflowing_reflection_and_extreme_first_hit_discounts_remain_finite() {
    let engine = AnalyticBinaryBarrierEngine;
    let (spot, barrier) = (1e20_f64, 1e-300_f64);
    let drift = barrier.ln() - spot.ln();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, -drift, 1e-200).unwrap(),
        spot,
        day(2025, 1, 1),
    )
    .unwrap();
    let mut t = touch(BarrierType::DownAndIn);
    t.barrier_level = barrier;
    assert_eq!(
        engine
            .price(&TouchOption::cash(t, 1.0).unwrap(), &context)
            .unwrap(),
        0.5
    );
    for sigma in [1e-160, 1e-200] {
        let carry = std::f64::consts::LN_2;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(carry, 0.0, sigma).unwrap(),
            0.5,
            day(2025, 1, 1),
        )
        .unwrap();
        let mut t = terms(BarrierType::UpAndIn);
        t.option_type = OptionType::Put;
        t.strike = 1.0;
        t.barrier_level = 1.0;
        let value = engine
            .price(&BinaryBarrierOption::cash(t, 1e300).unwrap(), &context)
            .unwrap();
        let expected = (1e300 * sigma) / (4.0 * carry * (2.0 * std::f64::consts::PI).sqrt());
        assert!((value / expected - 1.0).abs() < 1e-12);
    }
    for up in [false, true] {
        let (spot, barrier, rate) = if up {
            (1e-200_f64, 1e200_f64, -1000.0)
        } else {
            (1e200_f64, 1e-200_f64, 1000.0)
        };
        let expected = (spot.ln() - rate * ((barrier.ln() - spot.ln()).abs() / 1000.0)).exp();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 2.0 * rate, 1e-200).unwrap(),
            spot,
            day(2025, 1, 1),
        )
        .unwrap();
        let mut t = touch(if up {
            BarrierType::UpAndIn
        } else {
            BarrierType::DownAndIn
        });
        t.barrier_level = barrier;
        t.settlement_timing = SettlementTiming::AtHit;
        let value = engine
            .price(&TouchOption::cash(t, spot).unwrap(), &context)
            .unwrap();
        assert!((value / expected - 1.0).abs() < 1e-11);
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "Exact comparisons select fixed test cases and payoff boundaries."
)]
fn settled_binaries_delegate_extreme_digital_prices_and_strict_strike_boundaries() {
    let engine = AnalyticBinaryBarrierEngine;
    for direction in [OptionType::Call, OptionType::Put] {
        for asset in [false, true] {
            for history in [BarrierTouchState::Touched, BarrierTouchState::Untouched] {
                let mut t = terms(if history == BarrierTouchState::Touched {
                    BarrierType::DownAndIn
                } else {
                    BarrierType::DownAndOut
                });
                t.option_type = direction;
                t.barrier_level = 50.0;
                t.observation_schedule = Some(fixture_schedule(
                    vec![t.effective_time],
                    t.calendar.as_ref(),
                ));
                t.touch_state = Some(history);
                for sigma in [1e155, 0.5] {
                    let mut t = t.clone();
                    if sigma == 0.5 {
                        t.strike = 1e9;
                    }
                    let context = PricingContext::new(
                        BlackScholesMertonParameters::new(0.0, 0.0, sigma).unwrap(),
                        if sigma == 0.5 { 1.0 } else { 100.0 },
                        day(2025, 1, 2),
                    )
                    .unwrap();
                    let digital = if asset {
                        DigitalOption::asset_or_nothing(
                            direction,
                            t.strike,
                            t.effective_time,
                            t.expiry_time,
                        )
                    } else {
                        DigitalOption::cash_or_nothing(
                            direction,
                            t.strike,
                            1e305,
                            t.effective_time,
                            t.expiry_time,
                        )
                    }
                    .unwrap();
                    let option = if asset {
                        BinaryBarrierOption::asset(t)
                    } else {
                        BinaryBarrierOption::cash(t, 1e305)
                    }
                    .unwrap();
                    assert_eq!(
                        engine.price(&option, &context).unwrap(),
                        AnalyticDigitalEngine.price(&digital, &context).unwrap()
                    );
                }
                let option = if asset {
                    BinaryBarrierOption::asset(t)
                } else {
                    BinaryBarrierOption::cash(t, 7.0)
                }
                .unwrap();
                for spot in [99.0, 100.0, 101.0] {
                    let exercised = if direction == OptionType::Call {
                        spot > 100.0
                    } else {
                        spot < 100.0
                    };
                    let expected = if exercised {
                        if asset { spot } else { 7.0 }
                    } else {
                        0.0
                    };
                    assert_eq!(
                        engine
                            .price(&option, &market(spot, option.expiry_time()))
                            .unwrap(),
                        expected
                    );
                }
            }
        }
    }
}
