#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::engines::BinomialSettings;
use kiyosi::*;

#[test]
fn implied_volatility_accepts_the_analytic_fallback_domain() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        130.0,
        start,
        start.add_days(365)?,
        99.999,
        BarrierType::DownAndOut,
    ))?;
    let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 256 })?;
    let context = market(start, 100.0, 0.30, 0.01);
    let quote = AnalyticBarrierEngine.price(&option, &context)?;
    for lower in [0.0, 0.005] {
        let recovered = implied_volatility(
            &engine,
            &option,
            &context,
            quote,
            ImpliedVolatilitySettings::new(lower, 0.015),
        )?;
        assert!((recovered - 0.01).abs() < 1e-8, "{recovered}");
    }
    Ok(())
}

#[test]
fn near_continuous_barriers_match_independent_prices_across_step_counts() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.65)?,
        100.0,
        start,
    )?;
    // QuantLib 1.44 analytic barrier prices.
    for (barrier, expected, tolerance, method) in [
        (101.0, 1.120_829_868_500_792, 2e-4, GreekMethod::Native),
        (
            100.01,
            0.011_383_238_698_713,
            1e-10,
            GreekMethod::NumericalWithSpotControl,
        ),
    ] {
        let option = BarrierOption::new(BarrierOptionTerms::new(
            OptionType::Put,
            115.0,
            start,
            end,
            barrier,
            BarrierType::UpAndOut,
        ))?;
        for step_count in [256, 4_096, 8_192] {
            let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count })?;
            assert_eq!(engine.greek_method(&option, &context)?, method);
            let price = engine.price(&option, &context)?;
            assert!(
                (price - expected).abs() < tolerance,
                "{step_count}: {price}"
            );
            let result = engine.price_with_greeks_with_settings(
                &option,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                NumericalShiftSettings {
                    spot_shift: Some(0.001),
                    ..Default::default()
                },
            )?;
            assert_eq!(price.to_bits(), result.price().to_bits());
            assert!(result.require(Greek::Delta)? < 0.0);
            assert!(result.require(Greek::Gamma)?.is_finite());
        }
    }
    Ok(())
}

#[test]
fn continuous_barrier_prices_stay_close_to_reference_across_tree_nodes() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let option = BarrierOption::new(BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        start.add_days(365)?,
        95.0,
        BarrierType::DownAndOut,
    ))?;
    let model = BlackScholesMertonParameters::new(0.08, 0.0, 0.2)?;
    let engine = CoxRossRubinsteinBarrierEngine::default();
    // QuantLib 1.44 analytic prices on either side of two tree moves from the barrier.
    let mut prices = [0.0; 2];
    for (price, (spot, expected)) in prices.iter_mut().zip([
        (97.404_935_232_259_04, 3.377_786_768_023_213_4),
        (97.404_937_667_382_46, 3.377_790_036_143_842_7),
    ]) {
        let context = PricingContext::new(model.clone(), spot, start)?;
        *price = engine.price(&option, &context)?;
        assert!((*price - expected).abs() < 0.005, "{spot}: {price}");
    }
    assert!((prices[1] - prices[0]).abs() < 0.005);
    Ok(())
}

#[test]
fn barrier_rollback_budget_preserves_resolved_settlement() -> Result<()> {
    let option = BarrierOption::new(BarrierOptionTerms {
        rebate: 2.0,
        rebate_timing: RebateTiming::AtHit,
        ..terms(BarrierType::UpAndOut, 10)
    })?;
    let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 16_001 })?;
    let start = option.effective_time();
    let ordinary = market(start, 100.0, 0.05, 0.2);
    let reference = AnalyticBarrierEngine.price(&option, &ordinary)?;
    assert!((engine.price(&option, &ordinary)? - reference).abs() < 0.03);
    assert!(matches!(
        engine.price(&option, &market(start, 100.0, 0.05, 10.0)),
        Err(Error::InvalidInput(_))
    ));
    assert!((engine.price(&option, &market(start, 102.0, 0.05, 10.0))? - 2.0).abs() < 1e-12);
    Ok(())
}

#[test]
fn sparse_barrier_rolls_back_a_tree_above_the_full_rollback_limit() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let option = BarrierOption::new(BarrierOptionTerms {
        calendar: Some(TradingCalendar::all_days()),
        observation_schedule: Some(fixture_schedule(
            vec![start.add_days(73)?, end],
            Some(&TradingCalendar::all_days()),
        )),
        rebate: 2.0,
        ..BarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            80.0,
            BarrierType::DownAndOut,
        )
    })?;
    let context = market(start, 100.0, 0.05, 0.2);
    let tree = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 20_000 })?;
    let reference = QuadratureBarrierEngine::default().price(&option, &context)?;
    assert!((tree.price(&option, &context)? - reference).abs() < 0.005);
    Ok(())
}

#[test]
fn reflected_tree_matches_rollback_with_every_node_observed() -> Result<()> {
    const HOUR: i64 = 3_600_000_000;
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let context = market(start, 100.0, -0.02, 0.2);
    // Choose barriers reached by the original grid so both engines use the same steps.
    let distance = (10.0 - 1e-9) * 0.2 * (1.0_f64 / (24.0 * 365.0)).sqrt();
    for step_count in [767, 768, 1024] {
        let end = start.add_micros(i64::from(step_count) * HOUR)?;
        let dates = (0..=i64::from(step_count))
            .map(|hour| start.add_micros(hour * HOUR))
            .collect::<Result<Vec<_>>>()?;
        let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count })?;
        for kind in KINDS {
            for timing in [RebateTiming::AtExpiry, RebateTiming::AtHit] {
                if matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn)
                    && timing == RebateTiming::AtHit
                {
                    continue;
                }
                let input = BarrierOptionTerms {
                    expiry_time: end,
                    barrier_level: 100.0 * if is_up(kind) { distance } else { -distance }.exp(),
                    calendar: Some(TradingCalendar::all_days()),
                    rebate: 7.0,
                    rebate_timing: timing,
                    ..terms(kind, 10)
                };
                let continuous = BarrierOption::new(input.clone())?;
                let scheduled = BarrierOption::new(BarrierOptionTerms {
                    observation_schedule: Some(fixture_schedule(
                        dates.clone(),
                        Some(&TradingCalendar::all_days()),
                    )),
                    ..input
                })?;
                let fast = engine.price_with_greeks(&continuous, &context, request)?;
                let reference = engine.price_with_greeks(&scheduled, &context, request)?;
                assert_eq!(
                    engine.price(&continuous, &context)?.to_bits(),
                    fast.price().to_bits()
                );
                assert!((fast.price() - reference.price()).abs() < 1e-10);
                for greek in [Greek::Delta, Greek::Gamma] {
                    assert!((fast.require(greek)? - reference.require(greek)?).abs() < 1e-9);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn barrier_crr_prices_an_expiry_only_observation() {
    let start = Date::new(2025, 1, 1).unwrap().start_of_day();
    let end = Date::new(2025, 1, 3).unwrap().start_of_day();
    let mut terms = BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        end,
        101.0,
        BarrierType::UpAndOut,
    );
    terms.observation_schedule = Some(fixture_schedule(vec![end], terms.calendar.as_ref()));
    terms.rebate = 2.0;
    let option = BarrierOption::new(terms).unwrap();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2).unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 1 }).unwrap();
    // One up move pays the rebate; one down move expires worthless.
    let up = (0.2_f64 * (2.0_f64 / 365.0).sqrt()).exp();
    let expected = 2.0 / (1.0 + up);
    assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-12);
}

#[test]
fn expiry_only_barrier_prices_a_tree_above_the_rollback_limit() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let option = BarrierOption::new(BarrierOptionTerms {
        calendar: Some(TradingCalendar::all_days()),
        observation_schedule: Some(fixture_schedule(
            vec![end],
            Some(&TradingCalendar::all_days()),
        )),
        rebate: 2.0,
        ..BarrierOptionTerms::new(
            OptionType::Call,
            120.0,
            start,
            end,
            120.0,
            BarrierType::UpAndOut,
        )
    })?;
    let context = market(start, 100.0, 0.05, 0.2);
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 120.0, 2.0, start, end)?;
    let reference = AnalyticDigitalEngine.price(&digital, &context)?;
    let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 20_000 })?;
    let result = engine.price_with_greeks(
        &option,
        &context,
        GreeksRequest::new([Greek::Delta, Greek::Gamma]),
    )?;
    assert!((result.price() - reference).abs() < 0.005);
    assert_eq!(
        result.price().to_bits(),
        engine.price(&option, &context)?.to_bits()
    );
    assert!(result.require(Greek::Delta)? > 0.0);
    assert!(result.require(Greek::Gamma)?.is_finite());
    Ok(())
}

fn terms(kind: BarrierType, days: u32) -> BarrierOptionTerms {
    BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2025, 1, 1 + days).unwrap().start_of_day(),
        if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
            102.0
        } else {
            98.0
        },
        kind,
    )
}
fn market(time: Timestamp, spot: f64, rate: f64, sigma: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, 0.01, sigma).unwrap(),
        spot,
        time,
    )
    .unwrap()
}
const KINDS: [BarrierType; 4] = [
    BarrierType::UpAndIn,
    BarrierType::UpAndOut,
    BarrierType::DownAndIn,
    BarrierType::DownAndOut,
];
fn is_in(kind: BarrierType) -> bool {
    matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn)
}
fn is_up(kind: BarrierType) -> bool {
    matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut)
}

// Independent path enumeration also prices subtrees for node-Greek references.
#[expect(
    clippy::cast_precision_loss,
    reason = "test times and counts are within exact f64 integer precision."
)]
fn enumerated(
    option: &BarrierOption,
    context: &PricingContext,
    steps: usize,
    observed: &[bool],
    initial: (usize, usize),
) -> f64 {
    let (initial_level, initial_node) = initial;
    let time = context.valuation_time();
    let days = f64::from(option.expiry_time().date().day() - time.date().day())
        - time.micros_since_midnight() as f64 / 86_400_000_000.0;
    let dt = days / 365.0 / steps as f64;
    let model = context.model_parameters().as_bsm().unwrap();
    let jump = model.volatility() * dt.sqrt();
    let rate = model.flat_risk_free_rate().unwrap();
    let p = (((rate - model.flat_dividend_yield().unwrap()) * dt).exp() - (-jump).exp())
        / (jump.exp() - (-jump).exp());
    let mut result = 0.0;
    for path in 0..(1 << (steps - initial_level)) {
        let mut node = initial_node;
        let mut hit = None;
        let mut weight = 1.0;
        for (level, &monitored) in observed
            .iter()
            .enumerate()
            .take(steps + 1)
            .skip(initial_level)
        {
            let asset = context.spot_price() * ((2.0 * node as f64 - level as f64) * jump).exp();
            if hit.is_none()
                && monitored
                && if is_up(option.barrier_type()) {
                    asset >= option.barrier_level()
                } else {
                    asset <= option.barrier_level()
                }
            {
                hit = Some(level);
            }
            if level < steps {
                let up = path & (1 << (level - initial_level)) != 0;
                node += usize::from(up);
                weight *= if up { p } else { 1.0 - p };
            }
        }
        let asset = context.spot_price() * ((2.0 * node as f64 - steps as f64) * jump).exp();
        let sign = if option.option_type() == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        let pays_rebate = hit.is_some() != is_in(option.barrier_type());
        let amount = if pays_rebate {
            option.rebate()
        } else {
            (sign * (asset - option.strike())).max(0.0)
        };
        let payment_level = if pays_rebate && option.rebate_timing() == RebateTiming::AtHit {
            hit.unwrap()
        } else {
            steps
        };
        result += weight * amount * (-rate * (payment_level - initial_level) as f64 * dt).exp();
    }
    result
}

#[test]
#[expect(
    clippy::cast_precision_loss,
    reason = "test counts are within exact f64 integer precision."
)]
fn prices_and_node_greeks_match_independent_paths_across_supported_terms() {
    for steps in [1, 2, 5] {
        let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings {
            step_count: i32::try_from(steps).unwrap(),
        })
        .unwrap();
        for kind in KINDS {
            for direction in [OptionType::Call, OptionType::Put] {
                for scheduled in [false, true] {
                    for rebate in [0.0, 2.0] {
                        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
                            if is_in(kind) && timing == RebateTiming::AtHit {
                                continue;
                            }
                            let mut t = terms(kind, 10);
                            t.option_type = direction;
                            t.rebate = rebate;
                            t.rebate_timing = timing;
                            let context = market(t.effective_time, 100.0, 0.04, 0.25);
                            let jump = 0.25 * (10.0 / 365.0 / steps as f64).sqrt();
                            t.barrier_level =
                                100.0 * (if is_up(kind) { 1.5 * jump } else { -1.5 * jump }).exp();
                            if scheduled {
                                t.observation_schedule = Some(fixture_schedule(
                                    vec![t.expiry_time],
                                    Some(&TradingCalendar::all_days()),
                                ));
                            }
                            let option = BarrierOption::new(BarrierOptionTerms {
                                calendar: Some(TradingCalendar::all_days()),
                                ..t
                            })
                            .unwrap();
                            let mut observed = vec![!scheduled; steps + 1];
                            observed[steps] = true;
                            let result = engine
                                .price_with_greeks(&option, &context, GreeksRequest::all())
                                .unwrap();
                            assert!(
                                (result.price()
                                    - enumerated(&option, &context, steps, &observed, (0, 0)))
                                .abs()
                                    < 2e-12
                            );
                            assert_eq!(result.price(), engine.price(&option, &context).unwrap());
                            let low = enumerated(&option, &context, steps, &observed, (1, 0));
                            let high = enumerated(&option, &context, steps, &observed, (1, 1));
                            assert!(
                                (result.require(Greek::Delta).unwrap()
                                    - (high - low) / (100.0 * (jump.exp() - (-jump).exp())))
                                .abs()
                                    < 1e-10
                            );
                            assert_eq!(result.get(Greek::Gamma).is_some(), steps >= 2);
                            if steps >= 2 {
                                let v: [f64; 3] = std::array::from_fn(|node| {
                                    enumerated(&option, &context, steps, &observed, (2, node))
                                });
                                let gamma = ((v[2] - v[1]) / (100.0 * (2.0 * jump).exp_m1())
                                    - (v[1] - v[0]) / (-100.0 * (-2.0 * jump).exp_m1()))
                                    / (50.0 * ((2.0 * jump).exp() - (-2.0 * jump).exp()));
                                assert!(
                                    (result.require(Greek::Gamma).unwrap() - gamma).abs() < 1e-10
                                );
                            }
                            for greek in Greek::ALL {
                                if !matches!(greek, Greek::Delta | Greek::Gamma) {
                                    assert!(result.get(greek).is_none());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn exact_intraday_alignment_early_ending_monitoring_and_node_equality() {
    for kind in KINDS {
        let mut t = terms(kind, 4);
        t.barrier_level = 100.0;
        t.rebate = 2.0;
        t.observation_schedule = Some(fixture_schedule(
            vec![Date::new(2025, 1, 3).unwrap().start_of_day()],
            t.calendar.as_ref(),
        ));
        let context = market(
            Timestamp::new(t.effective_time.date(), 12, 0, 0, 0).unwrap(),
            100.0,
            -0.02,
            0.3,
        );
        let option = BarrierOption::new(t).unwrap();
        let engine =
            CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 7 }).unwrap();
        let expected = enumerated(
            &option,
            &context,
            7,
            &[false, false, false, true, false, false, false, false],
            (0, 0),
        );
        assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-11);
        let shifted = context
            .replace(PricingContextChanges {
                valuation_time: Some(
                    Timestamp::new(option.effective_time().date(), 12, 0, 0, 1).unwrap(),
                ),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&option, &shifted).unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    for sigma in [0.1, 0.2, 0.3, 0.4] {
        for up in [false, true] {
            let mut t = terms(
                if up {
                    BarrierType::UpAndOut
                } else {
                    BarrierType::DownAndOut
                },
                2,
            );
            t.option_type = if up {
                OptionType::Call
            } else {
                OptionType::Put
            };
            let jump = sigma * (1.0_f64 / 365.0).sqrt();
            t.barrier_level = 100.0 * (if up { jump } else { -jump }).exp();
            t.observation_schedule = Some(fixture_schedule(
                vec![Date::new(2025, 1, 2).unwrap().start_of_day()],
                t.calendar.as_ref(),
            ));
            let context = market(t.effective_time, 100.0, 0.04, sigma);
            let option = BarrierOption::new(t).unwrap();
            let engine =
                CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 2 }).unwrap();
            assert!(
                (engine.price(&option, &context).unwrap()
                    - enumerated(&option, &context, 2, &[false, true, false], (0, 0)))
                .abs()
                    < 1e-12
            );
        }
    }
}

#[test]
fn continuous_refinement_matches_analytic_prices_and_node_greeks() {
    for kind in KINDS {
        for direction in [OptionType::Call, OptionType::Put] {
            let mut t = terms(kind, 10);
            t.expiry_time = Date::new(2026, 1, 1).unwrap().start_of_day();
            t.barrier_level = if is_up(kind) { 120.0 } else { 80.0 };
            t.rebate = 2.0;
            t.option_type = direction;
            let context = market(t.effective_time, 100.0, 0.04, 0.2);
            let option = BarrierOption::new(t).unwrap();
            let expected = AnalyticBarrierEngine
                .price_with_greeks(
                    &option,
                    &context,
                    GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                )
                .unwrap();
            for steps in [1023, 1024, 2047, 2048] {
                let result =
                    CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: steps })
                        .unwrap()
                        .price_with_greeks(&option, &context, GreeksRequest::all())
                        .unwrap();
                assert!((result.price() - expected.price()).abs() < 0.25);
                assert!(
                    (result.require(Greek::Delta).unwrap()
                        - expected.require(Greek::Delta).unwrap())
                    .abs()
                        < 0.07
                );
                assert!(
                    (result.require(Greek::Gamma).unwrap()
                        - expected.require(Greek::Gamma).unwrap())
                    .abs()
                        < 0.01
                );
            }
        }
    }
}

#[test]
fn settings_validation_order_history_and_failure_state_match_core_contracts() {
    assert_eq!(
        CoxRossRubinsteinBarrierEngine::default().settings(),
        BinomialSettings::default()
    );
    for steps in [0, -1, 1_000_001] {
        assert!(matches!(
            CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: steps })
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for steps in [1, 1_000_000] {
        assert!(
            CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: steps }).is_ok()
        );
    }
    let engine = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 3 }).unwrap();
    let mut t = terms(BarrierType::UpAndOut, 10);
    t.barrier_level = 120.0;
    t.rebate = 3.0;
    t.rebate_timing = RebateTiming::AtHit;
    t.observation_schedule = Some(fixture_schedule(
        vec![
            t.effective_time,
            Date::new(2025, 1, 2).unwrap().start_of_day(),
            t.expiry_time,
        ],
        Some(&TradingCalendar::all_days()),
    ));
    let context = market(
        Timestamp::new(t.effective_time.date(), 12, 0, 0, 0).unwrap(),
        100.0,
        0.04,
        0.2,
    );
    let unknown = BarrierOption::new(BarrierOptionTerms {
        calendar: Some(TradingCalendar::all_days()),
        ..t.clone()
    })
    .unwrap();
    assert!(matches!(
        engine.price(&unknown, &context).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let untouched = unknown
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&untouched, &context).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let touched = unknown
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(engine.price(&touched, &context).unwrap(), 0.0);
    assert!(matches!(
        engine
            .price(&touched, &market(t.effective_time, 100.0, 0.04, 0.2))
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    let hit = market(t.effective_time, 120.0, 0.04, 0.2);
    let result = engine
        .price_with_greeks(&unknown, &hit, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.price(), 3.0);
    assert_eq!(result.get(Greek::Delta), None);
    assert_eq!(result.get(Greek::Gamma), None);

    assert_eq!(unknown.touch_state(), None);
    assert_eq!(engine.settings().step_count, 3);

    let curve = RateTermStructure::new(
        t.effective_time,
        vec![t.effective_time.add_days(1).unwrap(), t.expiry_time],
        vec![0.995, 0.99],
    );
    let curve = curve.unwrap();
    let nonflat = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.01, 0.2).unwrap(),
        120.0,
        t.expiry_time,
    )
    .unwrap();
    assert!(matches!(
        engine.price(&unknown, &nonflat).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        engine
            .price_with_greeks(&unknown, &nonflat, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let live = BarrierOption::new(terms(BarrierType::UpAndOut, 10)).unwrap();
    for (rate, sigma) in [(0.04, 1e-200), (0.04, 1e6), (-1e6, 0.2)] {
        assert!(matches!(
            engine
                .price(&live, &market(t.effective_time, 100.0, rate, sigma))
                .unwrap_err(),
            Error::ComputationFailure(_)
        ));
    }
    for time in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        Timestamp::new(t.expiry_time.date(), 0, 0, 0, 1).unwrap(),
    ] {
        assert!(matches!(
            engine
                .price(&live, &market(time, 100.0, 0.04, 0.2))
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
}

#[test]
fn resolved_states_expiry_and_original_fixing_times_match_analytic_settlement() {
    for kind in KINDS {
        let mut t = terms(kind, 10);
        t.barrier_level = 100.0;
        t.rebate = 3.0;
        t.observation_schedule = Some(fixture_schedule(
            vec![Date::new(2025, 1, 3).unwrap().start_of_day()],
            t.calendar.as_ref(),
        ));
        let option = BarrierOption::new(t.clone()).unwrap();
        let engine = CoxRossRubinsteinBarrierEngine::default();
        for time in [
            t.observation_schedule.as_ref().unwrap().times()[0],
            Timestamp::new(
                t.observation_schedule.as_ref().unwrap().times()[0].date(),
                12,
                0,
                0,
                0,
            )
            .unwrap(),
            t.expiry_time,
        ] {
            let option = if time > t.observation_schedule.as_ref().unwrap().times()[0] {
                option
                    .replace(BarrierOptionChanges {
                        touch_state: Some(Some(BarrierTouchState::Untouched)),
                        ..Default::default()
                    })
                    .unwrap()
            } else {
                option.clone()
            };
            let context = market(time, 100.0, 0.04, 0.2);
            let result = engine
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap();
            assert_eq!(
                result.price(),
                AnalyticBarrierEngine.price(&option, &context).unwrap()
            );
            if time == t.expiry_time {
                assert_eq!(result.get(Greek::Theta), None);
            } else if time == t.observation_schedule.as_ref().unwrap().times()[0] {
                assert_eq!(result.get(Greek::Delta), None);
                assert_eq!(result.get(Greek::Gamma), None);
            }
        }
        t.observation_schedule = None;
        for history in [BarrierTouchState::Untouched, BarrierTouchState::Touched] {
            t.touch_state = Some(history);
            for spot in [90.0, 100.0, 110.0] {
                let option = BarrierOption::new(t.clone()).unwrap();
                let context = market(t.expiry_time, spot, 0.04, 0.2);
                let result = engine
                    .price_with_greeks(&option, &context, GreeksRequest::all())
                    .unwrap();
                assert_eq!(
                    result.price(),
                    AnalyticBarrierEngine.price(&option, &context).unwrap()
                );
                for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
                    assert_eq!(result.get(greek), None);
                }
                for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
                    assert_eq!(
                        result.status(greek),
                        GreekStatus::Unsupported,
                        "{greek:?} at expiry"
                    );
                }
                let reference = AnalyticBarrierEngine
                    .price_with_greeks(&option, &context, GreeksRequest::all())
                    .unwrap();
                assert_eq!(result.get(Greek::Delta), reference.get(Greek::Delta));
                assert_eq!(result.get(Greek::Gamma), reference.get(Greek::Gamma));
            }
        }
    }
}

#[test]
fn implied_volatility_preserves_low_bounds_for_knocked_in_calls() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let valuation = start.add_days(1)?;
    let option = BarrierOption::new(BarrierOptionTerms {
        touch_state: Some(BarrierTouchState::Touched),
        ..BarrierOptionTerms::new(
            OptionType::Call,
            100.0 * 0.08_f64.exp(),
            start,
            valuation.add_days(365)?,
            95.0,
            BarrierType::DownAndIn,
        )
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.08, 0.0, 0.002)?,
        100.0,
        valuation,
    )?;
    let engine = CoxRossRubinsteinBarrierEngine::default();
    let quote = engine.price(&option, &context)?;
    for lower_bound in [0.0, 0.001] {
        let recovered = implied_volatility(
            &engine,
            &option,
            &context,
            quote,
            ImpliedVolatilitySettings::new(lower_bound, 0.1),
        )?;
        assert!((recovered - 0.002).abs() < 1e-9, "{recovered}");
    }
    Ok(())
}

#[test]
fn solver_tree_bounds_scalar_sensitivities_and_fixed_cashflows() {
    let mut t = terms(BarrierType::DownAndOut, 10);
    t.barrier_level = 60.0;
    t.expiry_time = Date::new(2026, 1, 1).unwrap().start_of_day();
    t.touch_state = Some(BarrierTouchState::Untouched);
    let context = market(t.effective_time, 100.0, 0.04, 0.2);
    let option = BarrierOption::new(t.clone()).unwrap();
    let engine = CoxRossRubinsteinBarrierEngine::default();
    let quote = engine.price(&option, &context).unwrap();
    let sigma = implied_volatility(
        &engine,
        &option,
        &context,
        quote,
        ImpliedVolatilitySettings::new(1e-8, 0.5),
    )
    .unwrap();
    let shifted = context
        .replace(PricingContextChanges {
            model_parameters: Some(
                context
                    .model_parameters()
                    .as_bsm()
                    .unwrap()
                    .replace(BlackScholesMertonParameterChanges {
                        volatility: Some(sigma),
                        ..Default::default()
                    })
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    assert!((engine.price(&option, &shifted).unwrap() - quote).abs() < 2e-7);
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &context,
            quote,
            ImpliedVolatilitySettings::new(0.0001, 0.0002)
        )
        .unwrap_err(),
        Error::RootNotBracketed(_)
    ));
    let result = numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::new([Greek::Vega, Greek::Rho]),
        Default::default(),
    )
    .unwrap();
    let vanilla =
        EuropeanOption::new(t.option_type, t.strike, t.effective_time, t.expiry_time).unwrap();
    let expected = AnalyticEuropeanEngine
        .price_with_greeks(&vanilla, &context, GreeksRequest::all())
        .unwrap();
    assert!(
        (result.require(Greek::Vega).unwrap() - expected.require(Greek::Vega).unwrap()).abs() < 0.5
    );
    assert!(
        (result.require(Greek::Rho).unwrap() - expected.require(Greek::Rho).unwrap()).abs() < 0.5
    );
    t.touch_state = Some(BarrierTouchState::Touched);
    t.rebate = 7.0;
    let fixed = BarrierOption::new(t.clone()).unwrap();
    let later = market(
        Date::new(2025, 1, 2).unwrap().start_of_day(),
        100.0,
        0.04,
        0.2,
    );
    assert!(matches!(
        implied_volatility(
            &engine,
            &fixed,
            &later,
            engine.price(&fixed, &later).unwrap(),
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert_eq!(engine.price(&option, &context).unwrap(), quote);
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
}

#[test]
fn dense_scheduled_barriers_roll_back_above_the_full_tree_limit() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(360)?;
    let observations = (1..=360)
        .map(|day| start.add_days(day))
        .collect::<Result<Vec<_>>>()?;
    let context = market(start, 100.0, 0.03, 0.2);
    let tree = CoxRossRubinsteinBarrierEngine::new(BinomialSettings { step_count: 18_000 })?;
    for kind in [BarrierType::DownAndOut, BarrierType::DownAndIn] {
        let option = BarrierOption::new(BarrierOptionTerms {
            calendar: Some(TradingCalendar::all_days()),
            observation_schedule: Some(fixture_schedule(
                observations.clone(),
                Some(&TradingCalendar::all_days()),
            )),
            rebate: 2.0,
            ..BarrierOptionTerms::new(OptionType::Call, 100.0, start, end, 80.0, kind)
        })?;
        let reference = QuadratureBarrierEngine::default().price(&option, &context)?;
        let price = tree.price(&option, &context)?;
        assert!(
            (price - reference).abs() < 0.025,
            "{kind:?}: {price} vs {reference}"
        );
    }
    Ok(())
}
