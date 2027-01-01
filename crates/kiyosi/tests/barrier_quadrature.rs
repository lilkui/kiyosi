#[path = "support/observation_schedule.rs"]
mod schedule_fixture;
use schedule_fixture::schedule as fixture_schedule;

use kiyosi::engines::QuadratureSettings;
use kiyosi::*;

fn day(month: u32, date: u32) -> Timestamp {
    Date::new(2025, month, date).unwrap().start_of_day()
}
fn terms(kind: BarrierType, direction: OptionType) -> BarrierOptionTerms {
    BarrierOptionTerms::new(
        direction,
        100.0,
        day(1, 1),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
        if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
            120.0
        } else {
            80.0
        },
        kind,
    )
}
fn market(rate: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, 0.01, 0.2).unwrap(),
        100.0,
        day(1, 1),
    )
    .unwrap()
}
const KINDS: [BarrierType; 4] = [
    BarrierType::UpAndIn,
    BarrierType::UpAndOut,
    BarrierType::DownAndIn,
    BarrierType::DownAndOut,
];

#[test]
fn barrier_quadrature_skips_redundant_flat_curve_quotes() -> Result<()> {
    let start = day(1, 1);
    let quote = Date::new(2525, 1, 1)?.start_of_day();
    let expiry = quote.add_days(365)?;
    let curve = RateTermStructure::new(
        start,
        vec![quote, quote.add_micros(1)?, expiry],
        vec![1.0; 3],
    )?;
    let market = |rate| {
        PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.01)?,
            100.0,
            start,
        )
    };
    let quoted = market(curve)?;
    let flat = market(RateTermStructure::bounded_flat(0.0, start, expiry)?)?;
    let mut terms = terms(BarrierType::DownAndOut, OptionType::Call);
    terms.expiry_time = expiry;
    let engine = QuadratureBarrierEngine::default();
    let option = BarrierOption::new(terms.clone())?;
    assert_eq!(
        engine.price(&option, &quoted)?.to_bits(),
        engine.price(&option, &flat)?.to_bits()
    );
    terms.expiry_time = expiry.add_days(1)?;
    assert!(matches!(
        engine.price(&BarrierOption::new(terms)?, &quoted),
        Err(Error::InvalidInput(message)) if message.contains("outside curve coverage")
    ));
    Ok(())
}

#[test]
fn scheduled_quadrature_keeps_rare_knock_in_values_nonnegative() -> Result<()> {
    let start = day(1, 1);
    let end = start.add_days(30)?;
    let calendar = TradingCalendar::all_days();
    let mut terms = BarrierOptionTerms::new(
        OptionType::Call,
        70.0,
        start,
        end,
        110.0,
        BarrierType::UpAndIn,
    );
    terms.observation_schedule = Some(fixture_schedule(
        (1..=30)
            .map(|day| start.add_days(day))
            .collect::<Result<_>>()?,
        Some(&calendar),
    ));
    terms.calendar = Some(calendar);
    let option = BarrierOption::new(terms)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.03, 0.0, 0.02)?,
        100.0,
        start,
    )?;
    let price = QuadratureBarrierEngine::default().price(&option, &context)?;
    // The discounted asset payoff bounds the call. Summing each fixing's
    // asset-weighted hit probability gives an upper bound of 3.02e-57.
    assert!((0.0..=1e-12).contains(&price), "{price}");
    Ok(())
}

#[test]
fn fine_scheduled_barrier_grid_prices_within_the_rollback_budget() -> Result<()> {
    let start = day(1, 1);
    let mut terms = terms(BarrierType::DownAndOut, OptionType::Call);
    terms.barrier_level = 85.0;
    terms.calendar = Some(TradingCalendar::all_days());
    terms.observation_schedule = Some(fixture_schedule(
        (1..=12)
            .map(|i| start.add_days(28 * i))
            .collect::<Result<_>>()?,
        terms.calendar.as_ref(),
    ));
    let option = BarrierOption::new(terms)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
        100.0,
        start,
    )?;
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 16_384,
        ..Default::default()
    })?;
    let price = engine.price(&option, &context)?;
    // The original 4,096- and 8,192-step prices agree within 3e-10.
    assert!((price - 9.019_429_745_076_414).abs() < 2e-8, "{price}");
    Ok(())
}

#[test]
fn scheduled_quadrature_rejects_excessive_rollback_work() -> Result<()> {
    let start = day(1, 1);
    let end = start.add_days(365)?;
    let clock = start.time_of_day();
    let calendar = TradingCalendar::all_days();
    let settings = QuadratureSettings {
        asset_step_count: 32_768,
        ..Default::default()
    };
    let context = market(0.03);
    let mut barrier = terms(BarrierType::UpAndOut, OptionType::Call);
    barrier.barrier_level = 140.0;
    barrier.calendar = Some(calendar.clone());
    barrier.observation_schedule = Some(fixture_schedule(
        (1..=365)
            .map(|i| start.add_days(i))
            .collect::<Result<_>>()?,
        barrier.calendar.as_ref(),
    ));
    let accumulator = Accumulator::new(AccumulatorTerms {
        calendar: Some(calendar.clone()),
        ..AccumulatorTerms::new(100.0, 140.0, 1.0, 2.0, start, end, clock)
    })?;
    let snowball = SnowballOption::new(SnowballTerms::new(
        0.06,
        100.0,
        80.0,
        100.0,
        0.0,
        start,
        end,
        vec![SnowballObservation::new(end, 140.0, 0.08)?],
        KnockInObservation::EveryTradingDay {
            observation_clock_time: clock,
        },
        calendar,
    ))?;
    for price in [
        QuadratureBarrierEngine::new(settings)?.price(&BarrierOption::new(barrier)?, &context),
        QuadratureAccumulatorEngine::new(settings)?.price(&accumulator, &context),
        QuadratureAutocallableEngine::new(settings)?.price(&snowball, &context),
    ] {
        assert!(matches!(price, Err(Error::InvalidInput(msg)) if msg.contains("rollback")));
    }
    Ok(())
}

#[test]
fn prepared_scheduled_prices_match_scalar_after_spot_and_model_changes() {
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 128,
        ..Default::default()
    })
    .unwrap();
    for kind in KINDS {
        let mut terms = terms(kind, OptionType::Call);
        terms.observation_schedule = Some(fixture_schedule(
            vec![day(2, 3), day(5, 1), terms.expiry_time],
            terms.calendar.as_ref(),
        ));
        let option = BarrierOption::new(terms).unwrap();
        let context = market(0.04);
        let spot = context
            .replace(PricingContextChanges {
                spot_price: Some(
                    if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
                        105.0
                    } else {
                        95.0
                    },
                ),
                ..Default::default()
            })
            .unwrap();
        let model = spot
            .replace(PricingContextChanges {
                model_parameters: Some(
                    BlackScholesMertonParameters::new(-0.02, 0.01, 0.35)
                        .unwrap()
                        .into(),
                ),
                ..Default::default()
            })
            .unwrap();
        let prepared = engine.prepare_request().unwrap().unwrap();
        for context in [&context, &spot, &model, &context] {
            assert_eq!(
                prepared.price(&option, context).unwrap(),
                engine.price(&option, context).unwrap(),
                "{kind:?} {context:?}"
            );
        }
    }
}

#[test]
fn continuous_quadrature_matches_analytic_for_all_payoffs_and_rebates() {
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        integration_standard_deviations: 10.0,
    })
    .unwrap();
    for kind in KINDS {
        for direction in [OptionType::Call, OptionType::Put] {
            for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
                if matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn)
                    && timing == RebateTiming::AtHit
                {
                    continue;
                }
                for rebate in [0.0, 3.0] {
                    let mut t = terms(kind, direction);
                    t.rebate = rebate;
                    t.rebate_timing = timing;
                    let option = BarrierOption::new(t).unwrap();
                    for rate in [-0.02, 0.04] {
                        let context = market(rate);
                        let actual = engine.price(&option, &context).unwrap();
                        let expected = AnalyticBarrierEngine.price(&option, &context).unwrap();
                        assert!(
                            (actual - expected).abs() < 3e-8,
                            "{kind:?} {direction:?} {timing:?} {rebate} {rate}: {actual} != {expected}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn expiry_only_observations_use_exact_digital_moments_independent_of_grid() {
    let context = market(0.04);
    let normal = |z: f64| 0.5 * libm::erfc(-z / std::f64::consts::SQRT_2);
    let above = |strike: f64| {
        let d2 = ((100.0 / strike).ln() + 0.01) / 0.2;
        [
            (-0.04_f64).exp() * normal(d2),
            100.0 * (-0.01_f64).exp() * normal(d2 + 0.2),
        ]
    };
    let strike = above(100.0);
    let barrier = above(120.0);
    let out = strike[1] - barrier[1] - 100.0 * (strike[0] - barrier[0]) + 3.0 * barrier[0];
    let inside = barrier[1] - 100.0 * barrier[0] + 3.0 * ((-0.04_f64).exp() - barrier[0]);
    for (kind, expected) in [(BarrierType::UpAndOut, out), (BarrierType::UpAndIn, inside)] {
        let mut t = terms(kind, OptionType::Call);
        t.observation_schedule = Some(fixture_schedule(vec![t.expiry_time], t.calendar.as_ref()));
        t.rebate = 3.0;
        let option = BarrierOption::new(t).unwrap();
        for (steps, extent) in [(4, 0.1), (512, 8.0)] {
            let engine = QuadratureBarrierEngine::new(QuadratureSettings {
                asset_step_count: steps,
                integration_standard_deviations: extent,
            })
            .unwrap();
            assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-11);
        }
    }
}

#[test]
fn early_observation_rebates_discount_at_the_contractual_payment_time() {
    let engine = QuadratureBarrierEngine::default();
    for rate in [-0.02, 0.04] {
        for timing in [RebateTiming::AtHit, RebateTiming::AtExpiry] {
            let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
            t.strike = 1e9;
            t.observation_schedule = Some(fixture_schedule(vec![day(4, 1)], t.calendar.as_ref()));
            t.rebate = 7.0;
            t.rebate_timing = timing;
            let context = market(rate);
            let time: f64 = 90.0 / 365.0;
            let z = ((1.2_f64).ln() - (rate - 0.03) * time) / (0.2 * time.sqrt());
            let expected = 7.0
                * (-rate
                    * if timing == RebateTiming::AtHit {
                        time
                    } else {
                        1.0
                    })
                .exp()
                * 0.5
                * libm::erfc(z / std::f64::consts::SQRT_2);
            let actual = engine
                .price(&BarrierOption::new(t).unwrap(), &context)
                .unwrap();
            assert!(
                (actual - expected).abs() < 2e-11,
                "{timing:?} {rate}: {actual} != {expected}"
            );
        }
    }
}

#[test]
fn scheduled_space_and_extent_converge_independently() {
    let mut t = terms(BarrierType::DownAndOut, OptionType::Put);
    t.rebate = 1.0;
    t.observation_schedule = Some(fixture_schedule(
        vec![day(4, 1), day(7, 1), day(10, 1)],
        t.calendar.as_ref(),
    ));
    let option = BarrierOption::new(t).unwrap();
    let context = market(0.04);
    let price = |steps, extent| {
        QuadratureBarrierEngine::new(QuadratureSettings {
            asset_step_count: steps,
            integration_standard_deviations: extent,
        })
        .unwrap()
        .price(&option, &context)
        .unwrap()
    };
    let reference = price(1024, 12.0);
    let medium = price(512, 12.0);
    let coarse = price(128, 12.0);
    assert!(
        (medium - reference).abs() < 2e-5,
        "{coarse} {medium} {reference}"
    );
    assert!((medium - reference).abs() < (coarse - reference).abs());
    assert!((price(1024, 8.0) - reference).abs() < 2e-5);
}

#[test]
fn history_current_observations_and_expiry_preserve_settlement_order() {
    let engine = QuadratureBarrierEngine::default();
    let context = market(0.04);
    let observed = day(4, 1);
    let boundary = context
        .replace(PricingContextChanges {
            spot_price: Some(120.0),
            valuation_time: Some(observed),
            ..Default::default()
        })
        .unwrap();
    let past = boundary
        .replace(PricingContextChanges {
            spot_price: Some(110.0),
            valuation_time: Some(Timestamp::new(observed.date(), 1, 0, 0, 0).unwrap()),
            ..Default::default()
        })
        .unwrap();
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    t.rebate = 3.0;
    t.rebate_timing = RebateTiming::AtHit;
    t.observation_schedule = Some(fixture_schedule(
        vec![observed, t.expiry_time],
        t.calendar.as_ref(),
    ));
    let option = BarrierOption::new(t.clone()).unwrap();
    assert_eq!(engine.price(&option, &boundary).unwrap(), 3.0);
    let result = engine
        .price_with_greeks(&option, &boundary, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.get(Greek::Delta), None);
    assert_eq!(result.get(Greek::Vega), Some(0.0));
    assert_eq!(result.get(Greek::Rho), Some(0.0));
    assert!(matches!(
        engine.price(&option, &past).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let paid = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(engine.price(&paid, &past).unwrap(), 0.0);
    let untouched = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    assert!(engine.price(&untouched, &past).unwrap() > 0.0);
    assert!(matches!(
        engine.price(&paid, &context).unwrap_err(),
        Error::InvalidInput(_)
    ));
    t.observation_schedule = Some(fixture_schedule(vec![observed], t.calendar.as_ref()));
    t.rebate_timing = RebateTiming::AtExpiry;
    t.touch_state = Some(BarrierTouchState::Untouched);
    for kind in KINDS {
        t.barrier_type = kind;
        t.barrier_level = if matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut) {
            120.0
        } else {
            80.0
        };
        let stopped = BarrierOption::new(t.clone()).unwrap();
        let expiry = past
            .replace(PricingContextChanges {
                valuation_time: Some(t.expiry_time),
                ..Default::default()
            })
            .unwrap();
        let result = engine
            .price_with_greeks(&stopped, &expiry, GreeksRequest::all())
            .unwrap();
        assert_eq!(
            result.price(),
            if matches!(kind, BarrierType::UpAndIn | BarrierType::DownAndIn) {
                3.0
            } else {
                10.0
            }
        );
        for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
            assert_eq!(result.get(greek), None);
        }
        for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
            assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
        }
        assert!(matches!(
            implied_volatility(
                &engine,
                &stopped,
                &expiry,
                result.price(),
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }
    t.observation_schedule = Some(fixture_schedule(
        vec![day(1, 4)],
        Some(&TradingCalendar::all_days()),
    ));
    t.calendar = Some(TradingCalendar::weekdays());
    t.touch_state = Some(BarrierTouchState::Touched);
    assert!(matches!(BarrierOption::new(t), Err(Error::InvalidInput(_))));
}

#[test]
fn settings_applicability_and_numerical_failures_leave_inputs_unchanged() {
    let engine = QuadratureBarrierEngine::default();
    assert_eq!(
        engine.settings(),
        QuadratureSettings {
            asset_step_count: 512,
            integration_standard_deviations: 8.0
        }
    );
    for (steps, extent) in [(3, 8.0), (512, 0.0), (512, f64::INFINITY), (512, f64::NAN)] {
        assert!(matches!(
            QuadratureBarrierEngine::new(QuadratureSettings {
                asset_step_count: steps,
                integration_standard_deviations: extent
            })
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let option = BarrierOption::new(terms(BarrierType::DownAndOut, OptionType::Call)).unwrap();
    let context = market(0.04);
    let quote = engine.price(&option, &context).unwrap();
    for shifts in [
        NumericalShiftSettings {
            spot_shift: Some(0.0),
            ..Default::default()
        },
        NumericalShiftSettings {
            time_shift: Some(std::time::Duration::ZERO),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            kiyosi::numerical_greeks(&engine, &option, &context, GreeksRequest::all(), shifts)
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }

    for sigma in [f64::MAX, 1e200] {
        let model = BlackScholesMertonParameters::new(0.04, 0.01, sigma).unwrap();
        let invalid = context
            .replace(PricingContextChanges {
                model_parameters: Some(model.into()),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&option, &invalid).unwrap_err(),
            Error::ComputationFailure(_)
        ));
    }
    for date in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        Date::new(2026, 1, 2).unwrap().start_of_day(),
    ] {
        let invalid = context
            .replace(PricingContextChanges {
                valuation_time: Some(date),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&option, &invalid).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let curve = RateTermStructure::new(
        day(1, 1),
        vec![
            option.expiry_time(),
            (option.expiry_time()).add_days(1).unwrap(),
        ],
        vec![(-0.04_f64).exp(), ((-0.04_f64).exp()) * 0.99],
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
    let nodes = context
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &nodes).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        engine
            .price_with_greeks(&option, &nodes, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert_eq!(engine.price(&option, &context).unwrap(), quote);
}

#[test]
fn scheduled_volga_is_stable_when_a_grid_point_crosses_the_barrier() -> Result<()> {
    let mut t = terms(BarrierType::UpAndOut, OptionType::Call);
    let dates = (1..=250)
        .map(|i| t.effective_time.add_days(365 * i / 250))
        .collect::<Result<Vec<_>>>()?;
    t.calendar = Some(TradingCalendar::all_days());
    t.observation_schedule = Some(fixture_schedule(dates, t.calendar.as_ref()));
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
        100.0,
        t.effective_time,
    )?;
    let option = BarrierOption::new(t)?;
    // Independent Simpson integration on log(S/100) up to ln(1.2) at each fixing,
    // with spacing ln(1.2)/192 and a symmetric volatility shift of 0.0001.
    for asset_step_count in [511, 512, 513] {
        let engine = QuadratureBarrierEngine::new(QuadratureSettings {
            asset_step_count,
            ..Default::default()
        })?;
        let result = engine.price_with_greeks(
            &option,
            &context,
            GreeksRequest::new([Greek::Vega, Greek::Volga]),
        )?;
        let volga = result.require(Greek::Volga)?;
        let vega = result.require(Greek::Vega)?;
        assert!(
            (volga - 154.624_247).abs() < 0.5,
            "{asset_step_count}: {volga}"
        );
        assert!(
            (vega + 12.900_995).abs() < 0.02,
            "{asset_step_count}: {vega}"
        );
    }
    Ok(())
}

#[test]
fn greeks_sensitivities_and_solving_share_scalar_semantics() {
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        integration_standard_deviations: 10.0,
    })
    .unwrap();
    let option = BarrierOption::new(terms(BarrierType::DownAndOut, OptionType::Call))
        .unwrap()
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Untouched)),
            ..Default::default()
        })
        .unwrap();
    let context = market(0.04);
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega, Greek::Rho]);
    let actual = engine
        .price_with_greeks(&option, &context, request)
        .unwrap();
    let expected = AnalyticBarrierEngine
        .price_with_greeks(&option, &context, request)
        .unwrap();
    let scalar = numerical_greeks(&engine, &option, &context, request, Default::default()).unwrap();
    for greek in [Greek::Delta, Greek::Gamma, Greek::Vega, Greek::Rho] {
        assert!(
            (actual.require(greek).unwrap() - expected.require(greek).unwrap()).abs() < 3e-6,
            "{greek:?}"
        );
        assert_eq!(
            actual.require(greek).unwrap(),
            scalar.require(greek).unwrap()
        );
    }
    assert!(actual.get(Greek::Speed).is_none());
    let all = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    assert!(Greek::ALL.into_iter().all(|g| all.get(g).is_some()));
    let solve = |option: &BarrierOption, context: &PricingContext, quote| {
        implied_volatility(
            &engine,
            option,
            context,
            quote,
            ImpliedVolatilitySettings {
                price_tolerance: 1e-9,
                parameter_tolerance: 1e-9,
                ..ImpliedVolatilitySettings::new(0.15, 0.25)
            },
        )
    };
    assert!((solve(&option, &context, actual.price()).unwrap() - 0.2).abs() < 1e-8);
    let fixed = option
        .replace(BarrierOptionChanges {
            touch_state: Some(Some(BarrierTouchState::Touched)),
            ..Default::default()
        })
        .unwrap();
    let later = context
        .replace(PricingContextChanges {
            valuation_time: Some(day(2, 3)),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        solve(&fixed, &later, 0.0).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        solve(&option, &context, -1.0).unwrap_err(),
        Error::RootNotBracketed(_)
    ));
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
}

#[test]
fn short_maturity_near_barrier_and_continuous_refinement_retain_accuracy() {
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 2048,
        integration_standard_deviations: 10.0,
    })
    .unwrap();
    for kind in KINDS {
        for direction in [OptionType::Call, OptionType::Put] {
            let mut t = terms(kind, direction);
            t.rebate = 1.0;
            t.touch_state = Some(BarrierTouchState::Untouched);
            let expiry = t.expiry_time;
            let barrier = t.barrier_level;
            let up = matches!(kind, BarrierType::UpAndIn | BarrierType::UpAndOut);
            let option = BarrierOption::new(t).unwrap();
            for (time, spot) in [
                (
                    Timestamp::new(Date::new(2025, 12, 31).unwrap(), 23, 59, 59, 0).unwrap(),
                    100.0,
                ),
                (
                    Date::new(2025, 12, 2).unwrap().start_of_day(),
                    barrier + if up { -1e-7 } else { 1e-7 },
                ),
            ] {
                let context = market(0.04)
                    .replace(PricingContextChanges {
                        valuation_time: Some(time),
                        spot_price: Some(spot),
                        ..Default::default()
                    })
                    .unwrap();
                assert!(time < expiry);
                assert!(
                    (engine.price(&option, &context).unwrap()
                        - AnalyticBarrierEngine.price(&option, &context).unwrap())
                    .abs()
                        < 2e-8
                );
            }
        }
    }
    let option = BarrierOption::new(terms(BarrierType::DownAndIn, OptionType::Call)).unwrap();
    let context = market(0.04);
    let reference = AnalyticBarrierEngine.price(&option, &context).unwrap();
    let price = |steps, extent| {
        QuadratureBarrierEngine::new(QuadratureSettings {
            asset_step_count: steps,
            integration_standard_deviations: extent,
        })
        .unwrap()
        .price(&option, &context)
        .unwrap()
    };
    let refined = price(1024, 10.0);
    assert!((refined - reference).abs() < 3e-8);
    assert!((refined - reference).abs() < (price(8, 10.0) - reference).abs());
    assert!((refined - reference).abs() < (price(1024, 1.0) - reference).abs());
}

#[test]
fn early_ending_barrier_schedules_match_independent_joint_normal_prices() -> Result<()> {
    use BarrierType::{DownAndIn, DownAndOut, UpAndIn, UpAndOut};
    use OptionType::{Call, Put};
    use RebateTiming::{AtExpiry, AtHit};
    use kiyosi::engines::FiniteDifferenceSettings;

    let quadrature = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 1024,
        integration_standard_deviations: 10.0,
    })?;
    let finite_difference = FiniteDifferenceBarrierEngine::new(FiniteDifferenceSettings {
        asset_step_count: 1600,
        time_step_count: 800,
        ..Default::default()
    })?;
    let start = day(1, 1);
    let end = start.add_days(360)?;
    let context = market(0.03);
    let calendar = TradingCalendar::all_days();
    let schedule = fixture_schedule(vec![start.add_days(91)?], Some(&calendar));
    // QuantLib bivariate normal probabilities for the joint fixing and terminal payoff.
    for (kind, direction, timing, reference) in [
        (UpAndIn, Call, AtExpiry, 3.721_444_139_466_480_6),
        (UpAndIn, Put, AtExpiry, 2.839_839_426_386_975),
        (UpAndOut, Call, AtHit, 7.955_300_619_864_428),
        (UpAndOut, Call, AtExpiry, 7.953_090_302_684_912),
        (UpAndOut, Put, AtHit, 6.902_801_576_631_004),
        (UpAndOut, Put, AtExpiry, 6.900_591_259_451_488),
        (DownAndIn, Call, AtExpiry, 2.882_549_670_241_798_5),
        (DownAndIn, Put, AtExpiry, 3.148_729_899_521_381_7),
        (DownAndOut, Call, AtHit, 8.792_813_332_229_187),
        (DownAndOut, Call, AtExpiry, 8.791_984_771_909_593),
        (DownAndOut, Put, AtHit, 6.592_529_346_636_675),
        (DownAndOut, Put, AtExpiry, 6.591_700_786_317_082),
    ] {
        let option = BarrierOption::new(BarrierOptionTerms {
            expiry_time: end,
            rebate: 3.0,
            rebate_timing: timing,
            calendar: Some(calendar.clone()),
            observation_schedule: Some(schedule.clone()),
            ..terms(kind, direction)
        })?;
        for (actual, tolerance) in [
            (quadrature.price(&option, &context)?, 2e-6),
            (finite_difference.price(&option, &context)?, 0.003),
        ] {
            assert!(
                (actual - reference).abs() < tolerance,
                "{kind:?} {direction:?} {timing:?}: {actual} != {reference}"
            );
        }
    }
    Ok(())
}

#[test]
fn two_fixing_rebates_match_independent_joint_survival_probabilities() -> Result<()> {
    let engine = QuadratureBarrierEngine::new(QuadratureSettings {
        asset_step_count: 2048,
        integration_standard_deviations: 10.0,
    })?;
    let start = day(1, 1);
    let calendar = TradingCalendar::all_days();
    let schedule = fixture_schedule(
        vec![start.add_days(91)?, start.add_days(273)?],
        Some(&calendar),
    );
    // Discounted rebates from QuantLib bivariate normal survival probabilities.
    for (kind, expected) in [
        (BarrierType::UpAndOut, 1.082_712_977_693_061_5),
        (BarrierType::DownAndOut, 0.704_580_720_535_427_8),
    ] {
        let option = BarrierOption::new(BarrierOptionTerms {
            expiry_time: start.add_days(360)?,
            strike: 1e9,
            rebate: 7.0,
            calendar: Some(calendar.clone()),
            observation_schedule: Some(schedule.clone()),
            ..terms(kind, OptionType::Call)
        })?;
        let actual = engine.price(&option, &market(0.03))?;
        assert!(
            (actual - expected).abs() < 2e-6,
            "{kind:?}: {actual} != {expected}"
        );
    }
    Ok(())
}
