#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::*;

fn day(y: i32, m: u32, d: u32) -> Timestamp {
    Date::new(y, m, d).unwrap().start_of_day()
}
fn terms(direction: OptionType, kind: DoubleBarrierType) -> DoubleBarrierOptionTerms {
    DoubleBarrierOptionTerms::new(
        direction,
        100.0,
        day(2025, 1, 1),
        day(2026, 1, 1),
        80.0,
        120.0,
        kind,
    )
}
fn market(spot: f64, time: Timestamp, sigma: f64, rate: f64, dividend: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, sigma).unwrap(),
        spot,
        time,
    )
    .unwrap()
}

#[test]
fn double_barrier_preserves_rebates_when_the_vanilla_payoff_underflows() -> Result<()> {
    let mut input = terms(OptionType::Call, DoubleBarrierType::KnockIn);
    input.expiry_time = input.effective_time.add_days(3650)?;
    input.lower_barrier = 99.0;
    input.upper_barrier = libm::nextafter(100.0, f64::INFINITY);
    let context = market(100.0, input.effective_time, 0.001, 0.0, 0.1);
    let engine = AnalyticDoubleBarrierEngine;
    let knock_in = DoubleBarrierOption::new(input.clone())?;
    assert_eq!(engine.price(&knock_in, &context)?, 0.0);
    input.barrier_type = DoubleBarrierType::KnockOut;
    let knock_out = DoubleBarrierOption::new(input.clone())?;
    assert_eq!(engine.price(&knock_out, &context)?, 0.0);
    input.rebate = 10.0;
    assert!((engine.price(&DoubleBarrierOption::new(input)?, &context)? - 10.0).abs() < 1e-12);
    Ok(())
}

#[test]
fn double_knock_in_keeps_vanilla_value_when_strike_is_adjacent_to_barrier() -> Result<()> {
    let mut input = terms(OptionType::Call, DoubleBarrierType::KnockIn);
    input.expiry_time = input.effective_time.add_days(1825)?;
    input.strike = 110.0;
    input.lower_barrier = 90.0;
    input.upper_barrier = libm::nextafter(input.strike, f64::INFINITY);
    let context = market(100.0, input.effective_time, 0.02, 0.15, -0.05);
    let vanilla = EuropeanOption::new(
        input.option_type,
        input.strike,
        input.effective_time,
        input.expiry_time,
    )?;
    let expected = AnalyticEuropeanEngine.price(&vanilla, &context)?;
    let knock_in =
        AnalyticDoubleBarrierEngine.price(&DoubleBarrierOption::new(input)?, &context)?;
    assert!(
        (knock_in - expected).abs() < 1e-12,
        "{knock_in} != {expected}"
    );
    Ok(())
}

#[test]
fn narrow_double_knock_out_payoffs_match_high_precision_killed_density() -> Result<()> {
    // The benchmark reference integrates the absorbing image series using
    // 110-digit Decimal arithmetic and the exact binary64 contract inputs.
    let upper = 120.0;
    let call = OptionType::Call;
    let put = OptionType::Put;
    for (spot, lower, strike, sigma, direction, expected) in [
        (100.0, 70.0, 119.99, 0.2, call, 1.334_232_042_618_02e-10),
        (
            100.0,
            70.0,
            119.999_999_999_99,
            0.2,
            call,
            1.335_927_242_439_007e-37,
        ),
        (
            100.0,
            70.0,
            70.000_000_000_01,
            0.2,
            put,
            2.338_087_628_593_86e-37,
        ),
        (
            100.0,
            80.0,
            119.999_999_999_99,
            0.3,
            call,
            2.672_050_907_677_928e-38,
        ),
        (
            libm::nextafter(80.0, f64::INFINITY),
            80.0,
            119.999_999_999_99,
            0.15,
            call,
            1.785_768_137_712_572e-52,
        ),
        (
            libm::nextafter(upper, 0.0),
            80.0,
            119.999_999_999_99,
            0.15,
            call,
            3.112_062_778_205_047e-52,
        ),
    ] {
        let input = DoubleBarrierOptionTerms {
            lower_barrier: lower,
            strike,
            ..terms(direction, DoubleBarrierType::KnockOut)
        };
        let context = market(spot, input.effective_time, sigma, 0.04, 0.02);
        let option = DoubleBarrierOption::new(input)?;
        let price = AnalyticDoubleBarrierEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-11,
            "{price} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn remote_opposite_wall_preserves_the_payoff_one_float_from_knock_out() -> Result<()> {
    for spot in [100.0, 1e12] {
        for direction in [OptionType::Call, OptionType::Put] {
            let mut input = terms(direction, DoubleBarrierType::KnockOut);
            if direction == OptionType::Call {
                input.lower_barrier = libm::nextafter(spot, 0.0);
                input.upper_barrier = spot * 10.0;
                input.strike = input.lower_barrier;
            } else {
                input.lower_barrier = spot / 10.0;
                input.upper_barrier = libm::nextafter(spot, f64::INFINITY);
                input.strike = input.upper_barrier;
            }
            // At zero carry the stopped spot has mean spot. The near wall pays
            // zero and the far wall is over 22 standard deviations away.
            let expected = (spot - input.strike).abs();
            let context = market(spot, input.effective_time, 0.1, 0.0, 0.0);
            let price =
                AnalyticDoubleBarrierEngine.price(&DoubleBarrierOption::new(input)?, &context)?;
            assert!(
                (price / expected - 1.0).abs() < 1e-11,
                "{direction:?} {spot}: {price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn tight_double_barriers_preserve_small_payoffs_and_in_out_parity() -> Result<()> {
    let spot = 1e13;
    // Decimal image series with the exact binary64 wall prices.
    for (gap, sigma, expected_in, expected_out) in [
        (
            0.1,
            1e-14,
            0.033_248_865_706_173_77,
            0.006_645_362_333_969_498,
        ),
        (
            0.3,
            1e-14,
            0.000_791_462_068_937_731_9,
            0.039_102_765_971_205_54,
        ),
        (10.0, 1e-12, 3.315_784_001_298_354, 0.673_638_802_715_972_7),
    ] {
        let mut input = terms(OptionType::Call, DoubleBarrierType::KnockIn);
        input.strike = spot;
        input.lower_barrier = spot - gap;
        input.upper_barrier = spot + gap;
        let context = market(spot, input.effective_time, sigma, 0.0, 0.0);
        let engine = AnalyticDoubleBarrierEngine;
        let knock_in = engine.price(&DoubleBarrierOption::new(input.clone())?, &context)?;
        input.barrier_type = DoubleBarrierType::KnockOut;
        let option = DoubleBarrierOption::new(input)?;
        let knock_out = engine.price(&option, &context)?;
        let vanilla = EuropeanOption::new(
            OptionType::Call,
            spot,
            option.effective_time(),
            option.expiry_time(),
        )?;
        let vanilla = AnalyticEuropeanEngine.price(&vanilla, &context)?;
        assert!((knock_in / expected_in - 1.0).abs() < 1e-12, "{knock_in}");
        assert!(
            (knock_out / expected_out - 1.0).abs() < 1e-12,
            "{knock_out}"
        );
        assert!(((knock_in + knock_out) / vanilla - 1.0).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn remote_double_knockouts_preserve_small_at_the_money_payoffs() -> Result<()> {
    let spot = 1e13;
    let sigma = 1e-12;
    let rate = 0.04_f64;
    let expected = spot * sigma * (-rate).exp() / (2.0 * std::f64::consts::PI).sqrt();
    for direction in [OptionType::Call, OptionType::Put] {
        let mut terms = terms(direction, DoubleBarrierType::KnockOut);
        terms.strike = spot;
        terms.lower_barrier = 0.8 * spot;
        terms.upper_barrier = 1.2 * spot;
        let context = market(spot, terms.effective_time, sigma, rate, rate);
        let option = DoubleBarrierOption::new(terms)?;
        let price = AnalyticDoubleBarrierEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-12,
            "{direction:?}: {price}"
        );
    }
    Ok(())
}

#[test]
fn continuous_prices_and_greeks_match_independent_quantlib_regressions() {
    let engine = AnalyticDoubleBarrierEngine;
    for (direction, price, delta, gamma) in [
        (
            OptionType::Call,
            1.083_881_459_258_316_6,
            -0.009_437_716_341_942_348,
            -0.006_614_552_070_516_311,
        ),
        (
            OptionType::Put,
            1.576_043_514_776_614_5,
            -0.031_725_540_191_196_444,
            -0.008_683_048_910_995_694,
        ),
    ] {
        let option =
            DoubleBarrierOption::new(terms(direction, DoubleBarrierType::KnockOut)).unwrap();
        let context = market(100.0, day(2025, 1, 1), 0.2, 0.04, 0.01);
        let result = engine
            .price_with_greeks(
                &option,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
            )
            .unwrap();
        assert!((result.price() - price).abs() < 1e-9);
        assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-7);
        assert!((result.require(Greek::Gamma).unwrap() - gamma).abs() < 1e-6);
        assert!(result.get(Greek::Vega).is_none());
        let inside =
            DoubleBarrierOption::new(terms(direction, DoubleBarrierType::KnockIn)).unwrap();
        let vanilla = EuropeanOption::new(
            direction,
            100.0,
            option.effective_time(),
            option.expiry_time(),
        )
        .unwrap();
        assert!(
            (engine.price(&inside, &context).unwrap() + result.price()
                - AnalyticEuropeanEngine.price(&vanilla, &context).unwrap())
            .abs()
                < 1e-9
        );
    }
}

#[test]
fn construction_validates_boundaries_schedules_and_rebates_in_core() {
    let base = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    let defaults = BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        base.effective_time,
        base.expiry_time,
        80.0,
        BarrierType::DownAndOut,
    );
    assert_eq!(base.rebate, defaults.rebate);
    assert_eq!(base.rebate_timing, defaults.rebate_timing);
    assert_eq!(base.observation_schedule, defaults.observation_schedule);
    assert_eq!(base.touch_state, defaults.touch_state);
    for (lower, upper) in [
        (0.0, 120.0),
        (-1.0, 120.0),
        (120.0, 80.0),
        (80.0, 80.0),
        (f64::NAN, 120.0),
        (f64::NEG_INFINITY, 120.0),
        (f64::INFINITY, 120.0),
        (80.0, f64::NAN),
        (80.0, f64::NEG_INFINITY),
        (80.0, f64::INFINITY),
    ] {
        let mut t = base.clone();
        t.lower_barrier = lower;
        t.upper_barrier = upper;
        assert!(matches!(
            DoubleBarrierOption::new(t).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let mut t = base.clone();
    t.strike = 0.0;
    assert!(matches!(
        DoubleBarrierOption::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut t = base.clone();
    t.expiry_time = day(2024, 1, 1);
    assert!(matches!(
        DoubleBarrierOption::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
    for rebate in [-1.0, f64::NAN, f64::INFINITY] {
        let mut t = base.clone();
        t.rebate = rebate;
        assert!(matches!(
            DoubleBarrierOption::new(t).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let mut t = base.clone();
    t.barrier_type = DoubleBarrierType::KnockIn;
    t.rebate_timing = RebateTiming::AtHit;
    assert!(matches!(
        DoubleBarrierOption::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
    for dates in [
        vec![base.expiry_time; 2],
        vec![base.expiry_time, base.effective_time],
    ] {
        assert!(matches!(
            ObservationSchedule::new(
                dates,
                base.effective_time,
                base.expiry_time,
                &TradingCalendar::weekdays()
            ),
            Err(Error::InvalidInput(_))
        ));
    }
    for dates in [vec![], vec![day(2024, 12, 31)], vec![day(2026, 1, 2)]] {
        let mut t = base.clone();
        t.observation_schedule = Some(fixture_schedule(dates, t.calendar.as_ref()));
        assert!(matches!(
            DoubleBarrierOption::new(t).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "Exact comparisons select fixed test cases and payoff boundaries."
)]
fn current_touches_strict_prior_history_and_expiry_preserve_remaining_cashflows() {
    let engine = AnalyticDoubleBarrierEngine;
    let start = day(2025, 1, 1);
    let later = day(2025, 1, 2);
    let end = day(2026, 1, 1);
    for spot in [79.0, 80.0, 120.0, 121.0] {
        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
            let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
            t.rebate = 3.0;
            t.rebate_timing = timing;
            let option = DoubleBarrierOption::new(t).unwrap();
            assert_eq!(option.touch_state(), None);
            let expected = if timing == RebateTiming::AtHit {
                3.0
            } else {
                3.0 * (-0.04_f64).exp()
            };
            assert!(
                (engine
                    .price(&option, &market(spot, start, 0.2, 0.04, 0.01))
                    .unwrap()
                    - expected)
                    .abs()
                    < 1e-12
            );
            assert!(matches!(
                engine
                    .price(&option, &market(spot, later, 0.2, 0.04, 0.01))
                    .unwrap_err(),
                Error::MissingHistory(_)
            ));
            let past = option
                .replace(DoubleBarrierOptionChanges {
                    touch_state: Some(Some(BarrierTouchState::Touched)),
                    ..Default::default()
                })
                .unwrap();
            assert!(matches!(
                engine
                    .price(&past, &market(spot, start, 0.2, 0.04, 0.01))
                    .unwrap_err(),
                Error::InvalidInput(_)
            ));
            let expected = if timing == RebateTiming::AtHit {
                0.0
            } else {
                3.0 * (-0.04_f64 * 364.0 / 365.0).exp()
            };
            assert!(
                (engine
                    .price(&past, &market(100.0, later, 0.2, 0.04, 0.01))
                    .unwrap()
                    - expected)
                    .abs()
                    < 1e-12
            );
            assert_eq!(
                past.replace(DoubleBarrierOptionChanges {
                    touch_state: Some(None),
                    ..Default::default()
                })
                .unwrap(),
                option
            );
            let result = engine
                .price_with_greeks(
                    &option,
                    &market(spot, start, 0.2, 0.04, 0.01),
                    GreeksRequest::all(),
                )
                .unwrap();
            if spot == 80.0 || spot == 120.0 {
                assert_eq!(result.get(Greek::Delta), None);
                assert_eq!(result.get(Greek::Gamma), None);
            }
        }
    }
    for kind in [DoubleBarrierType::KnockIn, DoubleBarrierType::KnockOut] {
        let mut t = terms(OptionType::Call, kind);
        t.rebate = 2.0;
        let option = DoubleBarrierOption::new(t)
            .unwrap()
            .replace(DoubleBarrierOptionChanges {
                touch_state: Some(Some(BarrierTouchState::Untouched)),
                ..Default::default()
            })
            .unwrap();
        for spot in [80.0, 110.0, 120.0] {
            let context = market(spot, end, 0.2, 0.04, 0.01);
            let touched = spot != 110.0;
            let expected = if (kind == DoubleBarrierType::KnockIn) == touched {
                (spot - 100.0).max(0.0)
            } else {
                2.0
            };
            let result = engine
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap();
            assert_eq!(result.price(), expected);
            assert_eq!(result.get(Greek::Theta), None);
            assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
            if touched {
                assert_eq!(result.get(Greek::Delta), None);
            } else {
                let delta = f64::from(kind == DoubleBarrierType::KnockOut);
                assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-10);
            }
        }
        let touched = option
            .replace(DoubleBarrierOptionChanges {
                touch_state: Some(Some(BarrierTouchState::Touched)),
                ..Default::default()
            })
            .unwrap();
        let context = market(100.0, later, 0.2, 0.04, 0.01);
        if kind == DoubleBarrierType::KnockIn {
            assert_eq!(
                engine.price(&touched, &context).unwrap(),
                AnalyticEuropeanEngine
                    .price(
                        &EuropeanOption::new(
                            option.option_type(),
                            option.strike(),
                            option.effective_time(),
                            option.expiry_time()
                        )
                        .unwrap(),
                        &context
                    )
                    .unwrap()
            );
        }
    }
}

#[test]
fn unresolved_schedules_reject_after_calendar_history_and_settlement_validation() {
    let engine = AnalyticDoubleBarrierEngine;
    let first = day(2025, 6, 30);
    let context = market(100.0, day(2025, 1, 1), 0.2, 0.04, 0.01);
    let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    t.observation_schedule = Some(fixture_schedule(vec![first], t.calendar.as_ref()));
    t.rebate = 3.0;
    let option = DoubleBarrierOption::new(t.clone()).unwrap();
    assert_eq!(option.observation_schedule().unwrap().times(), &[first]);
    assert_eq!(option.observation_schedule().unwrap().times(), &[first]);
    assert!(matches!(
        engine.price(&option, &context).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let impossible = option
        .replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&impossible, &context).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let at_fixing = market(120.0, first, 0.2, 0.04, 0.01);
    let expected = 3.0 * (-0.04_f64 * 185.0 / 365.0).exp();
    assert!((engine.price(&option, &at_fixing).unwrap() - expected).abs() < 1e-12);
    let intraday = at_fixing
        .replace(PricingContextChanges {
            valuation_time: Some(Timestamp::new(first.date(), 12, 0, 0, 0).unwrap()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &intraday).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let known = option
        .replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        engine.price(&known, &intraday).unwrap(),
        AnalyticEuropeanEngine
            .price(
                &EuropeanOption::new(OptionType::Call, 100.0, t.effective_time, t.expiry_time)
                    .unwrap(),
                &intraday
            )
            .unwrap()
    );
    t.barrier_type = DoubleBarrierType::KnockIn;
    let inside = DoubleBarrierOption::new(t.clone())
        .unwrap()
        .replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    assert!(
        (engine.price(&inside, &intraday).unwrap() - 3.0 * (-0.04_f64 * 184.5 / 365.0).exp()).abs()
            < 1e-12
    );
    t.observation_schedule = Some(fixture_schedule(
        vec![day(2025, 7, 5)],
        Some(&TradingCalendar::all_days()),
    ));
    t.calendar = Some(TradingCalendar::weekdays());
    assert!(matches!(
        DoubleBarrierOption::new(t),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn image_spectral_switch_and_band_limits_preserve_independent_values() {
    let engine = AnalyticDoubleBarrierEngine;
    for (sigma, expected) in [
        (0.202_732_552_026_756_63, 1.045_594_059_652_574),
        (0.202_732_556_081_407_72, 1.045_594_003_631_924_5),
        (0.304_098_831_081_123_3, 0.212_713_284_426_091_05),
    ] {
        let option =
            DoubleBarrierOption::new(terms(OptionType::Call, DoubleBarrierType::KnockOut)).unwrap();
        let actual = engine
            .price(
                &option,
                &market(100.0, option.effective_time(), sigma, 0.04, 0.01),
            )
            .unwrap();
        assert!((actual - expected).abs() < 1e-9);
    }
    for (lower, upper) in [(99.99, 100.01), (0.01, 10000.0)] {
        let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
        t.lower_barrier = lower;
        t.upper_barrier = upper;
        let option = DoubleBarrierOption::new(t).unwrap();
        let context = market(100.0, option.effective_time(), 0.2, 0.04, 0.01);
        let expected = if lower > 99.0 {
            0.0
        } else {
            AnalyticEuropeanEngine
                .price(
                    &EuropeanOption::new(
                        OptionType::Call,
                        100.0,
                        option.effective_time(),
                        option.expiry_time(),
                    )
                    .unwrap(),
                    &context,
                )
                .unwrap()
        };
        assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-9);
    }
    for (direction, strike) in [(OptionType::Call, 125.0), (OptionType::Put, 75.0)] {
        let mut t = terms(direction, DoubleBarrierType::KnockOut);
        t.strike = strike;
        let option = DoubleBarrierOption::new(t.clone()).unwrap();
        let context = market(100.0, option.effective_time(), 0.2, 0.04, 0.01);
        assert_eq!(engine.price(&option, &context).unwrap(), 0.0);
        t.barrier_type = DoubleBarrierType::KnockIn;
        assert_eq!(
            engine
                .price(&DoubleBarrierOption::new(t).unwrap(), &context)
                .unwrap(),
            AnalyticEuropeanEngine
                .price(
                    &EuropeanOption::new(
                        direction,
                        strike,
                        option.effective_time(),
                        option.expiry_time()
                    )
                    .unwrap(),
                    &context
                )
                .unwrap()
        );
    }
}

// Independent driftless killed-Brownian Fourier survival and exit integral.
fn rebate_reference(rate: f64, count: i32) -> [f64; 3] {
    let width = (125.0_f64 / 80.0).ln();
    let (mut survival, mut integrated) = (0.0, 0.0);
    for index in 0..count {
        let frequency = f64::from(2 * index + 1);
        let coefficient =
            4.0 * if index % 2 == 0 { 1.0 } else { -1.0 } / (frequency * std::f64::consts::PI);
        let decay = 0.5 * 0.04 * (frequency * std::f64::consts::PI / width).powi(2);
        survival += coefficient * (-decay).exp();
        integrated += coefficient * -(-(rate + decay)).exp_m1() / (rate + decay);
    }
    let discounted = (-rate).exp() * survival;
    [
        3.0 * ((-rate).exp() - discounted),
        3.0 * (1.0 - discounted - rate * integrated),
        3.0 * discounted,
    ]
}

#[test]
fn rebates_match_independent_exit_series_including_negative_rates() {
    let engine = AnalyticDoubleBarrierEngine;
    for rate in [-0.02, 0.0, 0.04] {
        let reference = rebate_reference(rate, 4097);
        let refined = rebate_reference(rate, 8193);
        for (a, b) in reference.into_iter().zip(refined) {
            assert!((a - b).abs() < 1e-11);
        }
        for (index, kind, timing) in [
            (0, DoubleBarrierType::KnockOut, RebateTiming::AtExpiry),
            (1, DoubleBarrierType::KnockOut, RebateTiming::AtHit),
            (2, DoubleBarrierType::KnockIn, RebateTiming::AtExpiry),
        ] {
            let mut t = terms(OptionType::Call, kind);
            t.upper_barrier = 125.0;
            t.rebate_timing = timing;
            let option = DoubleBarrierOption::new(t.clone()).unwrap();
            let context = market(100.0, option.effective_time(), 0.2, rate, rate - 0.02);
            let base = engine.price(&option, &context).unwrap();
            t.rebate = 3.0;
            let actual = engine
                .price(&DoubleBarrierOption::new(t).unwrap(), &context)
                .unwrap();
            assert!(
                (actual - base - reference[index]).abs() < 1e-9,
                "{rate} {timing:?}: {actual} - {base} != {}",
                reference[index]
            );
        }
    }
}

#[test]
fn rare_double_barrier_knock_ins_preserve_the_touch_payoff() -> Result<()> {
    for (direction, strike, lower, upper, reference) in [
        (
            OptionType::Call,
            90.0,
            1.0,
            150.0,
            2.493_376_877_255_129e-14,
        ),
        (
            OptionType::Put,
            110.0,
            67.0,
            10_000.0,
            6.046_151_400_270_126e-14,
        ),
    ] {
        // QuantLib single-barrier values, with the opposite barrier too remote to contribute.
        for scale in [1.0, 1e12] {
            let mut contract = terms(direction, DoubleBarrierType::KnockIn);
            contract.strike = strike * scale;
            contract.lower_barrier = lower * scale;
            contract.upper_barrier = upper * scale;
            let context = market(100.0 * scale, contract.effective_time, 0.05, 0.0, 0.0);
            let option = DoubleBarrierOption::new(contract)?;
            let price = AnalyticDoubleBarrierEngine.price(&option, &context)?;
            assert!(
                (price / (scale * reference) - 1.0).abs() < 1e-11,
                "{direction:?} at scale {scale}: {price}"
            );
        }
    }
    Ok(())
}

#[test]
fn remote_reflections_vanish_in_the_zero_volatility_limit() -> Result<()> {
    let mut contract = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    contract.strike = 90.0;
    let start = contract.effective_time;
    let option = DoubleBarrierOption::new(contract)?;
    for (rate, dividend) in [(0.0_f64, 0.0_f64), (0.05, 0.02), (0.02, 0.05)] {
        let expected = 100.0 * (-dividend).exp() - 90.0 * (-rate).exp();
        for volatility in [1e-150, 1e-160, 1e-170, f64::from_bits(1)] {
            let context = market(100.0, start, volatility, rate, dividend);
            let price = AnalyticDoubleBarrierEngine.price(&option, &context)?;
            assert!(
                (price - expected).abs() < 1e-12,
                "{volatility}, {rate}, {dividend}: {price}"
            );
        }
    }
    Ok(())
}

#[test]
fn tiny_positive_volatility_preserves_future_hit_timing_and_surviving_payoff() {
    let engine = AnalyticDoubleBarrierEngine;
    for up in [false, true] {
        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
            let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
            t.lower_barrier = if up { 80.0 } else { 98.0 };
            t.upper_barrier = if up { 102.0 } else { 120.0 };
            t.rebate = 3.0;
            t.rebate_timing = timing;
            let context = market(
                100.0,
                t.effective_time,
                1e-12,
                0.04,
                if up { 0.01 } else { 0.07 },
            );
            let hit = (if up {
                102.0_f64 / 100.0
            } else {
                100.0_f64 / 98.0
            })
            .ln()
                / 0.03;
            let expected = 3.0
                * (-0.04
                    * if timing == RebateTiming::AtHit {
                        hit
                    } else {
                        1.0
                    })
                .exp();
            let actual = engine
                .price(&DoubleBarrierOption::new(t).unwrap(), &context)
                .unwrap();
            assert!(
                (actual - expected).abs() < 1e-7,
                "{up} {timing:?}: {actual} != {expected}"
            );
        }
    }
    let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    t.lower_barrier = 99.5;
    t.upper_barrier = 100.5;
    t.strike = 90.0;
    let context = market(100.0, t.effective_time, 1e-12, 0.04, 0.04);
    assert!(
        (engine
            .price(&DoubleBarrierOption::new(t).unwrap(), &context)
            .unwrap()
            - 10.0 * (-0.04_f64).exp())
        .abs()
            < 1e-10
    );
}

#[test]
fn shared_analysis_solver_and_failure_categories_preserve_inputs() {
    let engine = AnalyticDoubleBarrierEngine;
    let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    t.lower_barrier = 50.0;
    t.upper_barrier = 200.0;
    let option = DoubleBarrierOption::new(t.clone()).unwrap();
    let context = market(100.0, t.effective_time, 0.2, 0.04, 0.01);
    let original = (option.clone(), context.clone());
    let quote = engine.price(&option, &context).unwrap();
    let solved = implied_volatility(
        &engine,
        &option,
        &context,
        quote,
        ImpliedVolatilitySettings::new(0.15, 0.25),
    )
    .unwrap();
    assert!((solved - 0.2).abs() < 1e-7);
    let known = option
        .replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let later = market(100.0, day(2025, 1, 2), 0.2, 0.04, 0.01);
    let result = engine
        .price_with_greeks(&known, &later, GreeksRequest::all())
        .unwrap();
    for greek in Greek::ALL {
        assert!(result.require(greek).unwrap().is_finite());
    }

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
    t.rebate = 3.0;
    let fixed = DoubleBarrierOption::new(t)
        .unwrap()
        .replace(DoubleBarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        implied_volatility(
            &engine,
            &fixed,
            &later,
            engine.price(&fixed, &later).unwrap(),
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0),
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let curve = RateTermStructure::new(
        option.effective_time(),
        vec![
            option.expiry_time(),
            (option.expiry_time()).add_days(1).unwrap(),
        ],
        vec![0.95, (0.95) * 0.99],
    )
    .unwrap();
    for risk_free in [false, true] {
        let model = context
            .model_parameters()
            .as_bsm()
            .unwrap()
            .replace(BlackScholesMertonParameterChanges {
                risk_free_rate: risk_free.then(|| curve.clone().into()),
                dividend_yield: (!risk_free).then(|| curve.clone().into()),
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
            engine.price(&option, &curved).unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
        assert!(matches!(
            engine
                .price_with_greeks(&option, &curved, GreeksRequest::new([]))
                .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &curved,
                f64::NAN,
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    let enormous = market(100.0, option.effective_time(), f64::MAX, 0.04, 0.01);
    assert!(matches!(
        engine.price(&option, &enormous).unwrap_err(),
        Error::ComputationFailure(_)
    ));
    for time in [day(2024, 12, 31), day(2026, 1, 2)] {
        assert!(matches!(
            engine
                .price(&known, &market(100.0, time, 0.2, 0.04, 0.01))
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let narrow =
        DoubleBarrierOption::new(terms(OptionType::Call, DoubleBarrierType::KnockOut)).unwrap();
    for spot in [80.005, 119.995] {
        let context = market(spot, option.effective_time(), 0.2, 0.04, 0.01);
        let result = engine
            .price_with_greeks(
                &narrow,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega]),
            )
            .unwrap();
        assert!(result.get(Greek::Delta).is_none());
        assert!(result.get(Greek::Gamma).is_none());
        assert!(result.get(Greek::Vega).is_some());
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| engine.price(&option, &context).unwrap()))
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), quote);
        }
    });
    assert_eq!((option, context), original);
}

#[test]
fn settled_zero_rebates_do_not_require_a_representable_discount() {
    let engine = AnalyticDoubleBarrierEngine;
    let mut t = terms(OptionType::Call, DoubleBarrierType::KnockOut);
    t.expiry_time = day(2027, 1, 1);
    let context = market(120.0, t.effective_time, 0.2, 1e308, 0.0);
    let outside = DoubleBarrierOption::new(t.clone()).unwrap();
    assert_eq!(engine.price(&outside, &context).unwrap(), 0.0);
    t.barrier_type = DoubleBarrierType::KnockIn;
    t.observation_schedule = Some(fixture_schedule(
        vec![t.effective_time],
        t.calendar.as_ref(),
    ));
    t.touch_state = Some(BarrierTouchState::Untouched);
    let inside = DoubleBarrierOption::new(t).unwrap();
    let later = market(100.0, day(2025, 1, 2), 0.2, 1e308, 0.0);
    assert_eq!(engine.price(&inside, &later).unwrap(), 0.0);
}
