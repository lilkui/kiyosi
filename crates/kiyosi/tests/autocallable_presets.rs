use kiyosi::engines::{FiniteDifferenceSettings, MonteCarloSettings};
use kiyosi::instruments::{PhoenixPreset, PhoenixPresetTerms, SnowballPreset, SnowballPresetTerms};
use kiyosi::*;

fn date(month: u32, day: u32) -> Timestamp {
    Date::new(2025, month, day).unwrap().start_of_day()
}

fn market(spot: f64, valuation: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.3).unwrap(),
        spot,
        valuation,
    )
    .unwrap()
}

const FCN: PhoenixPreset = PhoenixPreset::FixedCouponNote {
    expiry_knock_in_level: 80.0,
};
const DCN: PhoenixPreset = dcn(None);

const fn dcn(final_knock_out_level: Option<f64>) -> PhoenixPreset {
    PhoenixPreset::DynamicCouponNote {
        coupon_barrier_level: 90.0,
        final_knock_out_level,
    }
}

fn phoenix_terms() -> PhoenixPresetTerms {
    PhoenixPresetTerms::new(
        0.01,
        100.0,
        110.0,
        date(1, 1),
        date(4, 1),
        vec![date(2, 3), date(4, 1)],
    )
}

#[test]
fn phoenix_presets_expand_lockout_and_start_the_ladder_at_first_eligible_observation() {
    let mut input = phoenix_terms();
    input.autocall_times = vec![date(1, 2), date(2, 3), date(3, 3), date(4, 1)];
    input.knock_in_observation_clock_time = Some(date(1, 1).time_of_day());
    input.lockout_periods = 2;
    let step = input
        .clone()
        .expand(PhoenixPreset::StepDown {
            knock_in_level: 80.0,
            coupon_barrier_level: 90.0,
            knock_out_level_decrement: 2.0,
        })
        .unwrap();
    let mut expected = PhoenixTerms::new(
        0.01,
        100.0,
        80.0,
        100.0,
        0.0,
        input.effective_time,
        input.expiry_time,
        input
            .autocall_times
            .iter()
            .zip([110.0, 110.0, 110.0, 108.0].iter())
            .map(|(&time, &level)| kiyosi::KnockOutObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        input
            .autocall_times
            .iter()
            .zip([90.0; 4].iter())
            .map(|(&time, &level)| kiyosi::CouponObservation::new(time, level))
            .collect::<kiyosi::Result<Vec<_>>>()
            .unwrap(),
        kiyosi::KnockInObservation::EveryTradingDay {
            observation_clock_time: input.knock_in_observation_clock_time.unwrap(),
        },
        TradingCalendar::weekdays(),
    );
    expected.knock_out_observations.drain(..2);
    assert_eq!(step.terms(), &expected);
    let moved = step
        .replace(PhoenixOptionChanges {
            knock_out_observations: Some(step.knock_out_observations()[1..].to_vec()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(moved.coupon_observations(), step.coupon_observations());
    assert_eq!(moved.knock_out_observations()[0].knock_out_level(), 108.0);
    let standard = input
        .clone()
        .expand(PhoenixPreset::Standard {
            knock_in_level: 80.0,
            coupon_barrier_level: 90.0,
        })
        .unwrap();
    assert_eq!(
        standard,
        input
            .clone()
            .expand(PhoenixPreset::StepDown {
                knock_in_level: 80.0,
                coupon_barrier_level: 90.0,
                knock_out_level_decrement: 0.0
            })
            .unwrap()
    );
    input.knock_in_observation_clock_time = None;
    for preset in [FCN, DCN] {
        let note = input.clone().expand(preset).unwrap();
        assert_eq!(note.knock_out_observations().len(), 2);
        assert_eq!(note.coupon_observations().len(), 4);
        assert_eq!(note.terms().upper_strike, 100.0);
        assert_eq!(
            note.terms().knock_in_observation,
            KnockInObservation::AtExpiry
        );
    }
    assert!(matches!(
        input.clone().expand(PhoenixPreset::Standard {
            knock_in_level: 80.0,
            coupon_barrier_level: 90.0
        }),
        Err(Error::InvalidInput(_))
    ));
    input.knock_in_observation_clock_time = Some(date(1, 1).time_of_day());
    assert!(matches!(
        input.clone().expand(FCN),
        Err(Error::InvalidInput(_))
    ));
    for decrement in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 110.0] {
        assert!(matches!(
            input.clone().expand(PhoenixPreset::StepDown {
                knock_in_level: 80.0,
                coupon_barrier_level: 90.0,
                knock_out_level_decrement: decrement
            }),
            Err(Error::InvalidInput(_))
        ));
    }
}

#[test]
fn fcn_dcn_expand_to_owned_phoenix_terms_and_pay_fixed_coupons_at_boundaries() {
    let engine = QuadratureAutocallableEngine::default();
    for (preset, barrier, knock_in) in [(FCN, 0.0, 80.0), (DCN, 90.0, 100.0)] {
        for coupon in [0.01, -0.01] {
            let mut input = phoenix_terms();
            input.coupon_per_period = coupon;
            input.principal_redemption_ratio = 0.25;
            input.barrier_state = Some(AutocallableBarrierState::NoEvent);

            let note = input.expand(preset).unwrap();
            let mut expected = PhoenixTerms::new(
                coupon,
                100.0,
                knock_in,
                100.0,
                0.0,
                date(1, 1),
                date(4, 1),
                [date(2, 3), date(4, 1)]
                    .iter()
                    .zip([110.0; 2].iter())
                    .map(|(&time, &level)| kiyosi::KnockOutObservation::new(time, level))
                    .collect::<kiyosi::Result<Vec<_>>>()
                    .unwrap(),
                [date(2, 3), date(4, 1)]
                    .iter()
                    .zip([barrier; 2].iter())
                    .map(|(&time, &level)| kiyosi::CouponObservation::new(time, level))
                    .collect::<kiyosi::Result<Vec<_>>>()
                    .unwrap(),
                KnockInObservation::AtExpiry,
                TradingCalendar::weekdays(),
            );
            expected.barrier_state = Some(AutocallableBarrierState::NoEvent);

            expected.principal_redemption_ratio = 0.25;
            assert_eq!(note, PhoenixOption::new(expected).unwrap());
            for spot in [70.0, 79.999, 80.0, 89.999, 90.0, 100.0, 110.0] {
                let base = if spot < knock_in {
                    0.25 - (100.0 - spot) / 100.0
                } else {
                    0.25
                };
                let expected = base + if spot >= barrier { coupon } else { 0.0 };
                assert!(
                    (engine.price(&note, &market(spot, date(4, 1))).unwrap() - expected).abs()
                        < 1e-14
                );
            }
            // The shorter first period pays the same coupon, including on knock-out.
            assert_eq!(
                engine.price(&note, &market(110.0, date(2, 3))).unwrap(),
                0.25 + coupon
            );
            let changed = note
                .replace(PhoenixOptionChanges {
                    coupon_per_period: Some(0.02),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(changed.terms().coupon_per_period, 0.02);
            assert_eq!(note.terms().coupon_per_period, coupon);
            assert!(matches!(
                note.replace(PhoenixOptionChanges {
                    coupon_per_period: Some(f64::NAN),
                    ..Default::default()
                }),
                Err(Error::InvalidInput(_))
            ));
            assert_eq!(
                note.replace(PhoenixOptionChanges {
                    barrier_state: Some(None),
                    ..Default::default()
                })
                .unwrap()
                .terms()
                .coupon_per_period,
                note.terms().coupon_per_period
            );
        }
    }
    let mut input = phoenix_terms();
    input.knock_out_level = 85.0;
    input.barrier_state = Some(AutocallableBarrierState::NoEvent);

    let note = input.expand(DCN).unwrap();
    assert_eq!(engine.price(&note, &market(85.0, date(2, 3))).unwrap(), 1.0);
}

#[test]
fn final_knock_out_redeems_principal_independently_of_the_dynamic_coupon() {
    let mut input = phoenix_terms();
    input.knock_out_level = 100.0;
    input.coupon_per_period = 0.013;
    input.barrier_state = Some(AutocallableBarrierState::NoEvent);
    let note = input
        .expand(PhoenixPreset::DynamicCouponNote {
            coupon_barrier_level: 85.0,
            final_knock_out_level: Some(68.0),
        })
        .unwrap();
    assert_eq!(note.knock_out_observations()[0].knock_out_level(), 100.0);
    let engine = QuadratureAutocallableEngine::default();
    for (spot, expected) in [
        (67.0, 0.67),
        (68.0, 1.0),
        (75.0, 1.0),
        (85.0, 1.013),
        (100.0, 1.013),
    ] {
        let actual = engine.price(&note, &market(spot, date(4, 1))).unwrap();
        assert!((actual - expected).abs() < 1e-14);
    }
}

#[test]
fn final_knock_out_override_requires_a_positive_level_and_an_expiry_observation() {
    let mut early = phoenix_terms();
    early.autocall_times.pop();
    assert!(early.clone().expand(DCN).is_ok());
    assert!(matches!(
        early.expand(dcn(Some(68.0))),
        Err(Error::InvalidInput(_))
    ));
    for level in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        for preset in [
            dcn(Some(level)),
            PhoenixPreset::FixedCouponNote {
                expiry_knock_in_level: level,
            },
        ] {
            assert!(matches!(
                phoenix_terms().expand(preset),
                Err(Error::InvalidInput(_))
            ));
        }
    }
}

#[test]
fn fixed_period_cashflows_exclude_settled_coupons_and_ignore_period_length() {
    let quad = QuadratureAutocallableEngine::default();
    let fd = FiniteDifferenceAutocallableEngine::default();
    let mc = MonteCarloAutocallableEngine::new(MonteCarloSettings {
        path_count: 4096,
        seed: Some(42),
        ..Default::default()
    })
    .unwrap();
    for (preset, spot, total, remaining) in [
        (FCN, 100.0, 1.02, 1.01),
        (FCN, 70.0, 0.72, 0.71),
        (DCN, 105.0, 1.02, 1.01),
        (DCN, 85.0, 0.85, 0.85),
    ] {
        let note = phoenix_terms()
            .expand(preset)
            .unwrap()
            .replace(PhoenixOptionChanges {
                barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
                ..Default::default()
            })
            .unwrap();
        for (day, expected) in [(date(1, 1), total), (date(2, 4), remaining)] {
            // Positive near-zero volatility keeps these far-from-barrier payoffs effectively deterministic.
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 1e-8).unwrap(),
                spot,
                day,
            )
            .unwrap();
            for value in [
                quad.price(&note, &context).unwrap(),
                fd.price(&note, &context).unwrap(),
                mc.price(&note, &context).unwrap(),
            ] {
                assert!((value - expected).abs() < 1e-9);
            }
        }
    }
    let fixed = phoenix_terms()
        .expand(FCN)
        .unwrap()
        .replace(PhoenixOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
            ..Default::default()
        })
        .unwrap();
    for at in [date(2, 3), date(4, 1)] {
        let context = market(110.0, at);
        assert_eq!(quad.price(&fixed, &context).unwrap(), 1.01);
    }
}

#[test]
fn fixed_period_coupons_match_independent_put_and_digital_values_in_all_engines() {
    let context = market(100.0, date(1, 1));
    let end = date(4, 1);
    let discount = (-0.04_f64 * 90.0 / 365.0).exp();
    let quad = QuadratureAutocallableEngine::default();
    let fd = FiniteDifferenceAutocallableEngine::new(FiniteDifferenceSettings {
        asset_step_count: 800,
        time_step_count: 1000,
        ..Default::default()
    })
    .unwrap();
    let mc = MonteCarloAutocallableEngine::new(MonteCarloSettings {
        path_count: 32768,
        seed: Some(42),
        ..Default::default()
    })
    .unwrap();
    let digital_price = |kind, strike, cash| {
        let digital = DigitalOption::cash_or_nothing(kind, strike, cash, date(1, 1), end).unwrap();
        AnalyticDigitalEngine.price(&digital, &context).unwrap()
    };
    // Below H the loss is (100 - S_T) / 100, decomposed into a put at H
    // and a cash-or-nothing put paying the gap between H and 100.
    let conditional_coupon = digital_price(OptionType::Call, 90.0, 0.01);
    for (preset, threshold, coupon_value) in [
        (FCN, 80.0, 0.01 * discount),
        (DCN, 100.0, conditional_coupon),
        (dcn(Some(68.0)), 68.0, conditional_coupon),
    ] {
        let mut input = phoenix_terms();
        input.autocall_times = vec![end];
        let note = input.expand(preset).unwrap();
        let put = EuropeanOption::new(OptionType::Put, threshold, date(1, 1), end).unwrap();
        let put_price = AnalyticEuropeanEngine.price(&put, &context).unwrap();
        let gap = if threshold < 100.0 {
            digital_price(OptionType::Put, threshold, 1.0 - threshold / 100.0)
        } else {
            0.0
        };
        let expected = discount - put_price / 100.0 - gap + coupon_value;
        assert!((quad.price(&note, &context).unwrap() - expected).abs() < 1e-12);
        assert!((fd.price(&note, &context).unwrap() - expected).abs() < 3e-5);
        let estimate = mc.price_with_statistics(&note, &context).unwrap();
        assert!((estimate.price() - expected).abs() < 5.0 * estimate.standard_error().unwrap());
        for actual in [
            implied_phoenix_coupon(
                &quad,
                &note,
                &context,
                quad.price(
                    &note
                        .replace(PhoenixOptionChanges {
                            coupon_per_period: Some(-0.02),
                            ..Default::default()
                        })
                        .unwrap(),
                    &context,
                )
                .unwrap(),
                ImpliedCouponSettings {
                    lower_bound: -0.05,
                    upper_bound: 0.05,
                    ..Default::default()
                },
            )
            .unwrap(),
            implied_phoenix_coupon(
                &fd,
                &note,
                &context,
                fd.price(
                    &note
                        .replace(PhoenixOptionChanges {
                            coupon_per_period: Some(-0.02),
                            ..Default::default()
                        })
                        .unwrap(),
                    &context,
                )
                .unwrap(),
                ImpliedCouponSettings {
                    lower_bound: -0.05,
                    upper_bound: 0.05,
                    ..Default::default()
                },
            )
            .unwrap(),
            implied_phoenix_coupon(
                &mc,
                &note,
                &context,
                mc.price(
                    &note
                        .replace(PhoenixOptionChanges {
                            coupon_per_period: Some(-0.02),
                            ..Default::default()
                        })
                        .unwrap(),
                    &context,
                )
                .unwrap(),
                ImpliedCouponSettings {
                    lower_bound: -0.05,
                    upper_bound: 0.05,
                    ..Default::default()
                },
            )
            .unwrap(),
        ] {
            let value = actual;
            assert!((value + 0.02).abs() < 1e-7);
        }
    }
}

#[test]
fn stage_cutoffs_are_inclusive_and_coupon_uses_the_whole_holding_period() {
    let dates = vec![date(2, 3), date(2, 4), date(3, 3), date(3, 4), date(4, 1)];
    let base = SnowballPresetTerms::new(
        0.2,
        100.0,
        80.0,
        110.0,
        date(1, 1),
        date(4, 1),
        dates.clone(),
        Some((date(4, 1)).time_of_day()),
    );
    for (preset, rates, maturity) in [
        (
            SnowballPreset::EarlyProfit {
                first_stage_end_time: date(2, 3),
                second_coupon_rate: 0.05,
            },
            [0.2, 0.05, 0.05, 0.05, 0.05],
            0.05,
        ),
        (
            SnowballPreset::Butterfly {
                first_stage_end_time: date(2, 3),
                second_coupon_rate: 0.05,
                second_stage_end_time: date(3, 3),
                third_coupon_rate: -0.02,
            },
            [0.2, 0.05, 0.05, -0.02, -0.02],
            -0.02,
        ),
    ] {
        let note = base
            .clone()
            .expand(preset)
            .unwrap()
            .replace(SnowballOptionChanges {
                barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            note.autocall_observations()
                .iter()
                .map(SnowballObservation::coupon_rate)
                .collect::<Vec<_>>(),
            rates
        );
        let mut expected = SnowballTerms::new(
            maturity,
            100.0,
            80.0,
            100.0,
            0.0,
            date(1, 1),
            date(4, 1),
            SnowballObservation::from_columns(&dates, &[110.0; 5], &rates).unwrap(),
            kiyosi::KnockInObservation::EveryTradingDay {
                observation_clock_time: (date(4, 1)).time_of_day(),
            },
            TradingCalendar::weekdays(),
        );
        expected.barrier_state = Some(AutocallableBarrierState::NoEvent);

        assert_eq!(note, SnowballOption::new(expected).unwrap());
        for ((&observation, &rate), days) in
            dates.iter().zip(&rates).zip([33.0, 34.0, 61.0, 62.0, 90.0])
        {
            let years = days / 365.0;
            let expected = 1.0 + rate * years;
            assert_eq!(
                QuadratureAutocallableEngine::default()
                    .price(&note, &market(110.0, observation))
                    .unwrap(),
                expected
            );
            assert_eq!(
                FiniteDifferenceAutocallableEngine::default()
                    .price(&note, &market(110.0, observation))
                    .unwrap(),
                expected
            );
            assert_eq!(
                MonteCarloAutocallableEngine::default()
                    .price(&note, &market(110.0, observation))
                    .unwrap(),
                expected
            );
        }
        assert_eq!(
            QuadratureAutocallableEngine::default()
                .price(&note, &market(100.0, date(4, 1)))
                .unwrap(),
            1.0 + maturity * 90.0 / 365.0
        );
    }
}

#[test]
fn stage_validation_checks_unused_rates_and_allows_empty_stages_and_non_observation_cutoffs() {
    let base = SnowballPresetTerms::new(
        0.2,
        100.0,
        80.0,
        110.0,
        date(1, 1),
        date(4, 1),
        vec![date(4, 1)],
        Some((date(4, 1)).time_of_day()),
    );
    for cutoff in [date(1, 1), date(2, 1)] {
        let note = base
            .clone()
            .expand(SnowballPreset::EarlyProfit {
                first_stage_end_time: cutoff,
                second_coupon_rate: -0.02,
            })
            .unwrap();
        assert_eq!(note.autocall_observations()[0].coupon_rate(), -0.02);
    }
    let mut increasing = base.clone();
    increasing.coupon_rate = -0.02;
    let note = increasing
        .expand(SnowballPreset::Butterfly {
            first_stage_end_time: date(2, 1),
            second_coupon_rate: 0.0,
            second_stage_end_time: date(3, 1),
            third_coupon_rate: 0.2,
        })
        .unwrap();
    assert_eq!(note.terms().maturity_coupon_rate, 0.2);
    assert_eq!(note.autocall_observations()[0].coupon_rate(), 0.2);
    for cutoff in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        date(4, 1),
        date(4, 2),
    ] {
        assert!(matches!(
            base.clone().expand(SnowballPreset::EarlyProfit {
                first_stage_end_time: cutoff,
                second_coupon_rate: 0.05
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    for second in [date(1, 31), date(2, 1), date(4, 1)] {
        assert!(matches!(
            base.clone().expand(SnowballPreset::Butterfly {
                first_stage_end_time: date(2, 1),
                second_coupon_rate: 0.05,
                second_stage_end_time: second,
                third_coupon_rate: 0.02
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut input = base.clone();
        input.coupon_rate = rate;
        assert!(matches!(
            input.expand(SnowballPreset::EarlyProfit {
                first_stage_end_time: date(2, 1),
                second_coupon_rate: 0.05
            }),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            base.clone().expand(SnowballPreset::Butterfly {
                first_stage_end_time: date(2, 1),
                second_coupon_rate: rate,
                second_stage_end_time: date(3, 1),
                third_coupon_rate: 0.02
            }),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            base.clone().expand(SnowballPreset::EarlyProfit {
                first_stage_end_time: date(2, 1),
                second_coupon_rate: rate
            }),
            Err(Error::InvalidInput(_))
        ));
    }
}

#[test]
fn phoenix_presets_reuse_core_validation_and_history_defaults() {
    for coupon in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut input = phoenix_terms();
        input.coupon_per_period = coupon;
        assert!(matches!(input.expand(FCN), Err(Error::InvalidInput(_))));
    }
    for barrier in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            phoenix_terms().expand(PhoenixPreset::DynamicCouponNote {
                final_knock_out_level: None,
                coupon_barrier_level: barrier
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    for dates in [
        vec![],
        vec![date(4, 1), date(2, 3)],
        vec![date(2, 3); 2],
        vec![date(4, 2)],
    ] {
        let mut input = phoenix_terms();
        input.autocall_times = dates;
        assert!(matches!(input.expand(FCN), Err(Error::InvalidInput(_))));
    }
    let note = phoenix_terms().expand(FCN).unwrap();
    assert_eq!(note.barrier_state(), None);
    assert_eq!(note.terms().principal_redemption_ratio, 1.0);
    assert!(matches!(
        QuadratureAutocallableEngine::default().price(&note, &market(100.0, date(3, 3))),
        Err(Error::MissingHistory(_))
    ));
    let settled = note
        .replace(PhoenixOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::KnockedOut)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        QuadratureAutocallableEngine::default()
            .price(&settled, &market(100.0, date(3, 3)))
            .unwrap(),
        0.0
    );
}
