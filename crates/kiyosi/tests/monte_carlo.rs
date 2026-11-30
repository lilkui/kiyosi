use kiyosi::engines::{
    MonteCarloEstimate, MonteCarloGridSettings, MonteCarloSampling, MonteCarloSettings,
    MonteCarloUncertaintyStatus,
};
use kiyosi::*;

fn contract(direction: OptionType) -> EuropeanOption {
    EuropeanOption::new(
        direction,
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

fn market() -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
        100.0,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

#[test]
fn monte_carlo_greek_plans_exclude_unsupported_calendar_rate_bumps() -> Result<()> {
    let european = contract(OptionType::Put);
    let (start, end) = (european.effective_time(), european.expiry_time());
    let american = AmericanOption::new(OptionType::Put, european.strike(), start, end)?;
    let risk = RateTermStructure::bounded_flat_with_calendar(
        0.0,
        start,
        end,
        TradingCalendar::weekdays(),
    )?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, 0.01, 0.2)?,
        100.0,
        start,
    )?;
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1024,
            seed: Some(42),
            ..Default::default()
        }
        .into(),
    )?;
    let request = GreeksRequest::new([Greek::Delta, Greek::Vega, Greek::Rho]);
    for result in [
        engine.price_with_greeks(&european, &context, request)?,
        engine.price_with_greeks(&american, &context, request)?,
    ] {
        assert_eq!(result.status(Greek::Rho), GreekStatus::StencilUnavailable);
        assert_eq!(result.status(Greek::Delta), GreekStatus::Available);
        assert_eq!(result.status(Greek::Vega), GreekStatus::Available);
        assert_eq!(result.seed(), Some(42));
    }
    Ok(())
}

#[test]
fn vanilla_sampling_preserves_time_value_below_normal_widths() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let spot = 1e300;
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 65_536,
            seed: Some(42),
            antithetic: true,
            ..Default::default()
        }
        .into(),
    )?;
    for (expiry, sigma) in [
        (start.add_days(1)?, f64::from_bits(2)),
        (start.add_micros(1)?, 1e-316),
    ] {
        let root = start.years_until(expiry).sqrt();
        // At these widths the leading ATM time value is accurate to f64 precision.
        let expected = (spot * sigma) * root / std::f64::consts::TAU.sqrt();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, sigma)?,
            spot,
            start,
        )?;
        for direction in [OptionType::Call, OptionType::Put] {
            let option = EuropeanOption::new(direction, spot, start, expiry)?;
            let estimate = engine.price_with_statistics(&option, &context)?;
            let price = engine.price(&option, &context)?;
            assert!(
                (price / expected - 1.0).abs() < 0.02,
                "{price} vs {expected}"
            );
            assert_eq!(estimate.price().to_bits(), price.to_bits());
            assert!(estimate.standard_error().is_some_and(|error| error > 0.0));
        }
    }
    Ok(())
}

#[test]
fn vanilla_sampling_discounts_before_the_terminal_growth_overflows() -> Result<()> {
    let option = contract(OptionType::Call).replace(VanillaOptionChanges {
        strike: Some(0.5),
        ..Default::default()
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(720.0, 0.0, 0.2)?,
        1e-305,
        option.effective_time(),
    )?;
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 16_384,
            seed: Some(42),
            antithetic: true,
            ..Default::default()
        }
        .into(),
    )?;
    let estimate = engine.price_with_statistics(&option, &context)?;
    let reference = AnalyticEuropeanEngine.price(&option, &context)?;
    assert!((estimate.price() / reference - 1.0).abs() < 0.001);
    assert_eq!(
        estimate.price().to_bits(),
        engine.price(&option, &context)?.to_bits()
    );
    assert!(estimate.standard_error().is_some_and(|error| error > 0.0));
    Ok(())
}

#[test]
fn high_variance_sampling_preserves_the_discounted_tail_value() -> Result<()> {
    let option = contract(OptionType::Call).replace(VanillaOptionChanges {
        strike: Some(1.0),
        ..Default::default()
    })?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(800.0, 0.0, 40.0)?,
        1e308,
        option.effective_time(),
    )?;
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1,
            seed: Some(42),
            sampling: MonteCarloSampling::Sobol,
            ..Default::default()
        }
        .into(),
    )?;
    let price = engine.price(&option, &context)?;
    assert!((price / 5.805_502_904_230_645e-42 - 1.0).abs() < 1e-12);
    assert_eq!(
        price.to_bits(),
        engine
            .price_with_statistics(&option, &context)?
            .price()
            .to_bits()
    );
    Ok(())
}

#[test]
fn solver_seed_policy_covers_every_monte_carlo_contract_family() -> Result<()> {
    for seed in [None, Some(0), Some(u64::MAX)] {
        let settings = MonteCarloSettings {
            seed,
            ..Default::default()
        };
        for result in [
            PricingEngine::<EuropeanOption>::validate_solver_seed(&MonteCarloVanillaEngine::new(
                settings.into(),
            )?),
            PricingEngine::<AmericanOption>::validate_solver_seed(&MonteCarloVanillaEngine::new(
                settings.into(),
            )?),
            PricingEngine::<DigitalOption>::validate_solver_seed(&MonteCarloDigitalEngine::new(
                settings,
            )?),
            PricingEngine::<GeometricAveragePriceOption>::validate_solver_seed(
                &MonteCarloAsianEngine::new(settings.into())?,
            ),
            PricingEngine::<ArithmeticAveragePriceOption>::validate_solver_seed(
                &MonteCarloAsianEngine::new(settings.into())?,
            ),
            PricingEngine::<BarrierOption>::validate_solver_seed(&MonteCarloBarrierEngine::new(
                settings,
            )?),
            PricingEngine::<DoubleBarrierOption>::validate_solver_seed(
                &MonteCarloBarrierEngine::new(settings)?,
            ),
            PricingEngine::<Accumulator>::validate_solver_seed(&MonteCarloAccumulatorEngine::new(
                settings,
            )?),
            PricingEngine::<SnowballOption>::validate_solver_seed(
                &MonteCarloAutocallableEngine::new(settings)?,
            ),
        ] {
            if seed.is_some() {
                result?;
            } else {
                assert!(matches!(result, Err(Error::InvalidInput(_))));
            }
        }
    }
    Ok(())
}

#[test]
fn uncertainty_status_explains_missing_estimates() -> Result<()> {
    use MonteCarloUncertaintyStatus::{
        Available, IncompleteAntitheticPair, InsufficientObservations, UnsupportedSampling,
    };
    for (paths, antithetic, sampling, expected) in [
        (4, true, MonteCarloSampling::PseudoRandom, Available),
        (
            5,
            true,
            MonteCarloSampling::PseudoRandom,
            IncompleteAntitheticPair,
        ),
        (
            1,
            false,
            MonteCarloSampling::PseudoRandom,
            InsufficientObservations,
        ),
        (
            2,
            true,
            MonteCarloSampling::PseudoRandom,
            InsufficientObservations,
        ),
        (4, false, MonteCarloSampling::Sobol, UnsupportedSampling),
    ] {
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: paths,
                antithetic,
                sampling,
                seed: Some(42),
                max_active_workers: 1,
            }
            .into(),
        )?;
        let result = engine.price_with_statistics(&contract(OptionType::Call), &market())?;
        assert_eq!(result.uncertainty_status(), expected);
        assert_eq!(result.standard_error().is_some(), expected == Available);
    }
    assert!(matches!(
        MonteCarloEstimate::from_statistics(10.0, None, Available, None),
        Err(Error::ComputationFailure(_))
    ));
    assert!(matches!(
        MonteCarloEstimate::from_statistics(10.0, Some(0.0), UnsupportedSampling, None),
        Err(Error::ComputationFailure(_))
    ));
    Ok(())
}

#[test]
fn prepared_vanilla_request_replays_prices_without_mutating_engine() {
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 256,
            max_active_workers: 1,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let prepared = <MonteCarloVanillaEngine as PricingEngine>::prepare_request(&engine)
        .unwrap()
        .unwrap();
    let option = contract(OptionType::Call);
    let context = market();
    let price = prepared.price(&option, &context).unwrap();
    assert_eq!(prepared.price(&option, &context).unwrap(), price);
    assert!(prepared.prepare_request().unwrap().is_none());
    assert_eq!(engine.settings().sampling.seed, None);
}

#[test]
fn terminal_prices_match_analytic_references_and_ignore_validated_steps() {
    let defaults = MonteCarloVanillaEngine::default().settings().sampling;
    assert_eq!(defaults.path_count, 131_072);
    assert_eq!(MonteCarloVanillaEngine::default().settings().step_count, 50);
    assert_eq!(defaults.max_active_workers, 0);
    assert_eq!(defaults.seed, None);
    for (direction, expected) in [
        (OptionType::Call, 9.227_005_508_154_036),
        (OptionType::Put, 6.330_080_627_549_918),
    ] {
        let option = contract(direction);
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                seed: Some(42),
                max_active_workers: 1,
                ..Default::default()
            }
            .into(),
        )
        .unwrap();
        let price = engine.price(&option, &market()).unwrap();
        assert!((price - expected).abs() < 0.2, "{price} != {expected}");
        for steps in [2, 7, 10_000] {
            let other = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: engine.settings().sampling,
                step_count: steps,
            })
            .unwrap();
            assert_eq!(other.price(&option, &market()).unwrap(), price);
        }
        let other = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                seed: Some(43),
                ..engine.settings().sampling
            }
            .into(),
        )
        .unwrap();
        assert_ne!(other.price(&option, &market()).unwrap(), price);
    }
}

#[test]
fn terminal_prices_preserve_tiny_positive_volatility() {
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        for antithetic in [false, true] {
            let engine = MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    path_count: 65_536,
                    seed: Some(42),
                    max_active_workers: 1,
                    sampling,
                    antithetic,
                }
                .into(),
            )
            .unwrap();
            for amount in [100.0, 1e18] {
                for sigma in [1e-17, 1e-200] {
                    let context = PricingContext::new(
                        BlackScholesMertonParameters::new(0.0, 0.0, sigma).unwrap(),
                        amount,
                        market().valuation_time(),
                    )
                    .unwrap();
                    for direction in [OptionType::Call, OptionType::Put] {
                        let option = EuropeanOption::new(
                            direction,
                            amount,
                            contract(direction).effective_time(),
                            contract(direction).expiry_time(),
                        )
                        .unwrap();
                        // At the money, the small-volatility price is S * sigma / sqrt(2*pi).
                        let expected = amount * sigma / std::f64::consts::TAU.sqrt();
                        let estimate = engine.price_with_statistics(&option, &context).unwrap();
                        assert_eq!(estimate.price(), engine.price(&option, &context).unwrap());
                        assert!((estimate.price() / expected - 1.0).abs() < 0.02);
                        if sampling == MonteCarloSampling::PseudoRandom {
                            let error = estimate.standard_error().unwrap();
                            assert!(error > 0.0 && error < 0.02 * expected);
                            assert!((estimate.price() - expected).abs() < 6.0 * error);
                            let (lower, upper) = estimate.confidence_interval().unwrap();
                            assert!(lower < estimate.price() && estimate.price() < upper);
                        } else {
                            assert_eq!(estimate.standard_error(), None);
                            assert_eq!(estimate.confidence_interval(), None);
                        }
                        if direction == OptionType::Call {
                            let american = AmericanOption::new(
                                direction,
                                amount,
                                option.effective_time(),
                                option.expiry_time(),
                            )
                            .unwrap();
                            assert_eq!(
                                engine.price(&american, &context).unwrap(),
                                estimate.price()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn sampling_statistics_report_uncertainty_and_single_path_unavailability() {
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 100_000,
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let option = contract(OptionType::Call);
    let estimate = engine.price_with_statistics(&option, &market()).unwrap();
    assert_eq!(estimate.price(), engine.price(&option, &market()).unwrap());
    let error = estimate.standard_error().unwrap();
    assert!(error > 0.04 && error < 0.05, "{error}");
    let (lower, upper) = estimate.confidence_interval().unwrap();
    assert!(lower < estimate.price() && upper > estimate.price());
    assert!((upper - lower - 2.0 * 1.959_963_984_540_054 * error).abs() < 1e-12);
    let one = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1,
            ..engine.settings().sampling
        }
        .into(),
    )
    .unwrap();
    let estimate = one.price_with_statistics(&option, &market()).unwrap();
    assert_eq!(estimate.standard_error(), None);
    assert_eq!(estimate.confidence_interval(), None);
    let option = EuropeanOption::new(
        OptionType::Call,
        1.0,
        option.effective_time(),
        option.expiry_time(),
    )
    .unwrap();
    let pair = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 2,
            ..engine.settings().sampling
        }
        .into(),
    )
    .unwrap();
    let pair = pair.price_with_statistics(&option, &market()).unwrap();
    let first = one.price(&option, &market()).unwrap();
    assert!((pair.standard_error().unwrap() - (first - pair.price()).abs()).abs() < 1e-12);
    let mut previous = None;
    for paths in 1..=5 {
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: paths,
                ..engine.settings().sampling
            }
            .into(),
        )
        .unwrap();
        let price = engine.price(&option, &market()).unwrap();
        assert_ne!(
            Some(price),
            previous,
            "adjacent counts must not round to the same sample budget"
        );
        previous = Some(price);
    }
}

#[test]
fn analyses_share_one_seed_and_solvers_recover_seeded_quotes() {
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 4097,
            max_active_workers: 2,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let option = EuropeanOption::new(
        OptionType::Call,
        1e-100,
        contract(OptionType::Call).effective_time(),
        contract(OptionType::Call).expiry_time(),
    )
    .unwrap();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    for result in [
        engine
            .price_with_greeks(&option, &market(), request)
            .unwrap(),
        numerical_greeks(&engine, &option, &market(), request, Default::default()).unwrap(),
    ] {
        assert!((result.require(Greek::Delta).unwrap() - result.price() / 100.0).abs() < 1e-9);
        assert!(result.require(Greek::Gamma).unwrap().abs() < 1e-7);
    }
    assert_eq!(engine.settings().sampling.seed, None);
    let option = contract(OptionType::Call);
    let settings = ImpliedVolatilitySettings::new(0.1, 0.4);
    for seed in [Some(42), Some(u64::MAX), None] {
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                seed,
                ..engine.settings().sampling
            }
            .into(),
        )
        .unwrap();
        let replay = engine.with_resolved_seed().unwrap();
        let quote = replay.price(&option, &market()).unwrap();
        if seed.is_none() {
            assert!(matches!(
                implied_volatility(&engine, &option, &market(), quote, settings),
                Err(Error::InvalidInput(_))
            ));
        }
        let volatility = implied_volatility(&replay, &option, &market(), quote, settings).unwrap();
        assert!(
            (volatility - 0.2).abs() < 1e-8,
            "seed {seed:?}: {volatility}"
        );
        let repriced = market()
            .replace(PricingContextChanges {
                model_parameters: Some(
                    BlackScholesMertonParameters::new(0.05, 0.02, volatility)
                        .unwrap()
                        .into(),
                ),
                ..Default::default()
            })
            .unwrap();
        assert!(
            (replay.price(&option, &repriced).unwrap() - quote).abs() <= settings.price_tolerance
        );
        assert_eq!(engine.settings().sampling.seed, seed);
    }
}

#[test]
fn settings_validate_boundaries_before_committing_an_engine() {
    for paths in [i32::MIN, -1, 0, 10_000_001, i32::MAX] {
        assert!(matches!(
            MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    path_count: paths,
                    ..Default::default()
                }
                .into()
            )
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for steps in [i32::MIN, 0, 10_001, i32::MAX] {
        assert!(matches!(
            MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: Default::default(),
                step_count: steps
            })
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            MonteCarloAsianEngine::new(MonteCarloGridSettings {
                sampling: Default::default(),
                step_count: steps
            })
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    assert!(matches!(
        MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                max_active_workers: -1,
                ..Default::default()
            }
            .into()
        )
        .unwrap_err(),
        Error::InvalidInput(_)
    ));
    for paths in [1, 10_000_000] {
        for steps in [2, 10_000] {
            let settings = MonteCarloSettings {
                path_count: paths,
                seed: Some(u64::MAX),
                max_active_workers: i32::MAX,
                ..Default::default()
            };
            let vanilla = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: settings,
                step_count: steps,
            })
            .unwrap();
            let asian = MonteCarloAsianEngine::new(MonteCarloGridSettings {
                sampling: settings,
                step_count: steps,
            })
            .unwrap();
            assert_eq!(vanilla.settings().sampling, settings);
            assert_eq!(asian.settings().sampling, settings);
            assert_eq!(vanilla.settings().step_count, steps);
            assert_eq!(asian.settings().step_count, steps);
        }
    }
}

#[test]
fn sample_block_boundaries_and_shared_instances_are_thread_invariant() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<MonteCarloVanillaEngine>();
    send_sync::<MonteCarloEstimate>();
    // Exact multiples and single-block cases are covered for every sampling mode below.
    for paths in [255, 257, 511, 513, 769, 1025, 3073, 4097] {
        for seed in [0, 42, u64::MAX] {
            let engine = MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    path_count: paths,
                    seed: Some(seed),
                    max_active_workers: 1,
                    ..Default::default()
                }
                .into(),
            )
            .unwrap();
            for direction in [OptionType::Call, OptionType::Put] {
                let option = contract(direction);
                let expected = engine.price_with_statistics(&option, &market()).unwrap();
                for threads in [0, 2, 4, i32::MAX] {
                    let parallel = MonteCarloVanillaEngine::new(
                        MonteCarloSettings {
                            max_active_workers: threads,
                            ..engine.settings().sampling
                        }
                        .into(),
                    )
                    .unwrap();
                    assert_eq!(
                        parallel.price_with_statistics(&option, &market()).unwrap(),
                        expected
                    );
                }
            }
        }
    }
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1025,
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let option = contract(OptionType::Put);
    let context = market();
    let expected = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let quote = expected.price();
    let bounds = ImpliedVolatilitySettings::new(0.1, 0.4);
    let volatility = implied_volatility(&engine, &option, &context, quote, bounds).unwrap();
    for threads in [0, 1, 2, 4] {
        let other = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                max_active_workers: threads,
                ..engine.settings().sampling
            }
            .into(),
        )
        .unwrap();
        assert_eq!(
            other
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap(),
            expected
        );
        assert_eq!(
            implied_volatility(&other, &option, &context, quote, bounds).unwrap(),
            volatility
        );
    }
    std::thread::scope(|scope| {
        let tasks: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    engine
                        .price_with_greeks(&option, &context, GreeksRequest::all())
                        .unwrap()
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.join().unwrap(), expected);
        }
    });
}

#[test]
fn expiry_life_applicability_and_failed_requests_leave_inputs_unchanged() {
    let option = contract(OptionType::Call);
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 257,
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let context = market();
    let at = |time| {
        context
            .replace(PricingContextChanges {
                valuation_time: Some(time),
                ..Default::default()
            })
            .unwrap()
    };
    let expiry = option.expiry_time();
    let estimate = engine.price_with_statistics(&option, &at(expiry)).unwrap();
    assert_eq!(estimate.price(), 0.0);
    assert_eq!(estimate.standard_error(), Some(0.0));
    assert_eq!(estimate.confidence_interval(), Some((0.0, 0.0)));
    let result = engine
        .price_with_greeks(&option, &at(expiry), GreeksRequest::all())
        .unwrap();
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        assert_eq!(result.get(greek), None);
    }
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
    }
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &at(expiry),
            0.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    for time in [
        Timestamp::new(Date::new(2024, 12, 31).unwrap(), 23, 59, 59, 999_999).unwrap(),
        Timestamp::new(option.expiry_time().date(), 0, 0, 0, 1).unwrap(),
    ] {
        if time <= option.expiry_time() {
            assert!(engine.price(&option, &at(time)).unwrap().is_finite());
        } else {
            assert!(matches!(
                engine.price(&option, &at(time)),
                Err(Error::InvalidInput(_))
            ));
        }
    }
    assert!(
        engine
            .price(
                &option,
                &at(Timestamp::new(Date::new(2025, 12, 31).unwrap(), 23, 59, 59, 999_999).unwrap())
            )
            .is_ok()
    );
    let curve = RateTermStructure::new(
        option.effective_time(),
        vec![expiry, (expiry).add_days(1).unwrap()],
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
    let node_context = context
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            valuation_time: Some(expiry),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &node_context).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        engine
            .price_with_greeks(&option, &node_context, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        numerical_greeks(
            &engine,
            &option,
            &node_context,
            GreeksRequest::new([]),
            Default::default()
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    for quote in [0.0, f64::NAN] {
        assert!(matches!(
            implied_volatility(
                &engine,
                &option,
                &node_context,
                quote,
                ImpliedVolatilitySettings {
                    max_iterations: 0,
                    ..ImpliedVolatilitySettings::new(0.0, 4.0)
                }
            )
            .unwrap_err(),
            Error::UnsupportedOperation(_)
        ));
    }

    let baseline = engine.price(&option, &context).unwrap();
    assert!(matches!(
        kiyosi::numerical_greeks(
            &engine,
            &contract(OptionType::Put),
            &context,
            GreeksRequest::new([Greek::Rho]),
            NumericalShiftSettings {
                rate_shift: 1000.0,
                ..Default::default()
            }
        )
        .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    let missing = kiyosi::numerical_greeks(
        &engine,
        &option,
        &context,
        GreeksRequest::new([Greek::Delta, Greek::Vega]),
        NumericalShiftSettings {
            spot_shift: Some(100.0),
            volatility_shift: Some(0.2),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(missing.get(Greek::Delta).is_none() && missing.get(Greek::Vega).is_none());
    assert_eq!(missing.price(), baseline);
    assert_eq!(engine.price(&option, &context).unwrap(), baseline);
    assert_eq!(context, market());
    assert_eq!(engine.settings().sampling.seed, Some(42));
}

#[test]
fn confidence_intervals_and_standard_errors_agree_with_independent_distribution() {
    for antithetic in [false, true] {
        let option = contract(OptionType::Call);
        let mut covered = 0;
        let mut estimates = Vec::new();
        for seed in 0..32 {
            let engine = MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    path_count: 8192,
                    antithetic,
                    seed: Some(seed),
                    max_active_workers: 1,
                    ..Default::default()
                }
                .into(),
            )
            .unwrap();
            let result = engine.price_with_statistics(&option, &market()).unwrap();
            // Independent BSM moments (plain) and normal-density quadrature (paired).
            let (observations, deviation) = if antithetic {
                (4096.0_f64, 7.286_842_354)
            } else {
                (8192.0_f64, 13.831_466_750_894_657)
            };
            let standard_error = result.standard_error().unwrap();
            assert!((standard_error * observations.sqrt() / deviation - 1.0).abs() < 0.12);
            let (lower, upper) = result.confidence_interval().unwrap();
            covered +=
                usize::from(lower <= 9.227_005_508_154_036 && upper >= 9.227_005_508_154_036);
            estimates.push(result.price());
        }
        assert!(
            covered >= 26,
            "only {covered} of 32 intervals cover the analytic price"
        );
        let mean = estimates.iter().sum::<f64>() / 32.0;
        assert!((mean - 9.227_005_508_154_036).abs() < 0.1);
    }
}

#[test]
fn scaled_statistics_preserve_finite_prices_when_sums_squares_or_discounts_overflow() {
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    for (amount, rate, sigma) in [
        (1e304, -10.0, 0.5),
        (1e300, 750.0, 0.2),
        (1e-300, -750.0, 0.2),
        (1e-310, 0.0, 0.2),
    ] {
        let option = EuropeanOption::new(
            OptionType::Call,
            amount,
            contract(OptionType::Call).effective_time(),
            contract(OptionType::Call).expiry_time(),
        )
        .unwrap();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, rate, sigma).unwrap(),
            amount,
            option.effective_time(),
        )
        .unwrap();
        let reference = AnalyticEuropeanEngine.price(&option, &context).unwrap();
        let estimate = engine.price_with_statistics(&option, &context).unwrap();
        assert!(estimate.price() > 0.0 && estimate.standard_error().unwrap() > 0.0);
        assert!(
            (estimate.price() - reference).abs()
                <= 6.0 * estimate.standard_error().unwrap() + 1e-320,
            "{amount} {rate}: {} != {reference}",
            estimate.price()
        );
        assert_eq!(engine.price(&option, &context).unwrap(), estimate.price());
    }
}

#[test]
fn sobol_prices_match_analytic_and_never_claim_sampling_uncertainty() {
    for antithetic in [false, true] {
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: 65_536,
                sampling: MonteCarloSampling::Sobol,
                antithetic,
                seed: Some(42),
                ..Default::default()
            }
            .into(),
        )
        .unwrap();
        for direction in [OptionType::Call, OptionType::Put] {
            let option = contract(direction);
            let reference = AnalyticEuropeanEngine
                .price_with_greeks(&option, &market(), GreeksRequest::all())
                .unwrap();
            let estimate = engine.price_with_statistics(&option, &market()).unwrap();
            assert!((estimate.price() - reference.price()).abs() < 0.005);
            assert_eq!(estimate.standard_error(), None);
            assert_eq!(estimate.confidence_interval(), None);
            let analysis = kiyosi::numerical_greeks(
                &engine,
                &option,
                &market(),
                GreeksRequest::all(),
                NumericalShiftSettings {
                    spot_shift: Some(1.0),
                    volatility_shift: Some(0.001),
                    rate_shift: 0.001,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(estimate.price(), analysis.price());
            for (greek, tolerance) in [
                (Greek::Delta, 2e-4),
                (Greek::Gamma, 1e-5),
                (Greek::Speed, 5e-6),
                (Greek::Vega, 0.005),
                (Greek::Vanna, 0.001),
                (Greek::Zomma, 0.0005),
                (Greek::Rho, 0.002),
                (Greek::Theta, 0.0073),
                (Greek::Charm, 0.000_182_5),
                (Greek::Color, 0.000_073),
            ] {
                assert!(
                    (analysis.require(greek).unwrap() - reference.require(greek).unwrap()).abs()
                        < tolerance,
                    "{antithetic} {direction:?} {greek:?}"
                );
            }
            let expiry = market()
                .replace(PricingContextChanges {
                    valuation_time: Some(option.expiry_time()),
                    ..Default::default()
                })
                .unwrap();
            let known = engine.price_with_statistics(&option, &expiry).unwrap();
            assert_eq!(known.price(), 0.0);
            assert_eq!(known.standard_error(), None);
            assert_eq!(known.confidence_interval(), None);
        }
    }
}

#[test]
fn sobol_path_validation_and_seeded_single_point_preserve_existing_contract() {
    let defaults = MonteCarloSettings::default();
    assert_eq!(defaults.sampling, MonteCarloSampling::PseudoRandom);
    assert!(!defaults.antithetic);
    for antithetic in [false, true] {
        for paths in [1, 2, 1024, 8_388_608] {
            let settings = MonteCarloSettings {
                path_count: paths,
                sampling: MonteCarloSampling::Sobol,
                antithetic,
                seed: Some(u64::MAX),
                ..defaults
            };
            assert_eq!(
                MonteCarloVanillaEngine::new(settings.into())
                    .unwrap()
                    .settings()
                    .sampling,
                settings
            );
        }
        for paths in [0, 3, 100_000, 8_388_609, 16_777_216] {
            assert!(matches!(
                MonteCarloVanillaEngine::new(
                    MonteCarloSettings {
                        path_count: paths,
                        sampling: MonteCarloSampling::Sobol,
                        antithetic,
                        ..defaults
                    }
                    .into()
                )
                .unwrap_err(),
                Error::InvalidInput(_)
            ));
        }
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: 1,
                sampling: MonteCarloSampling::Sobol,
                antithetic,
                seed: Some(42),
                ..defaults
            }
            .into(),
        )
        .unwrap();
        let option = EuropeanOption::new(
            OptionType::Call,
            90.0,
            contract(OptionType::Call).effective_time(),
            contract(OptionType::Call).expiry_time(),
        )
        .unwrap();
        // Independent SciPy ndtri reference.
        let first = -0.103_649_407_589_402_44_f64;
        let expected = (-0.05_f64).exp() * (100.0 * (0.01 + 0.2 * first).exp() - 90.0);
        assert!((engine.price(&option, &market()).unwrap() - expected).abs() < 1e-11);
        let pair = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: 2,
                antithetic: true,
                ..engine.settings().sampling
            }
            .into(),
        )
        .unwrap();
        let expected = (-0.05_f64).exp()
            * (50.0 * ((0.01 + 0.2 * first).exp() + (0.01 - 0.2 * first).exp()) - 90.0);
        assert!((pair.price(&option, &market()).unwrap() - expected).abs() < 1e-11);
    }
}

#[test]
fn antithetic_counts_keep_the_unpaired_path_and_use_pair_uncertainty() {
    let option = EuropeanOption::new(
        OptionType::Call,
        1e-100,
        contract(OptionType::Call).effective_time(),
        contract(OptionType::Call).expiry_time(),
    )
    .unwrap();
    let engine = |paths, antithetic| {
        MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                path_count: paths,
                antithetic,
                seed: Some(42),
                max_active_workers: 1,
                ..Default::default()
            }
            .into(),
        )
        .unwrap()
    };
    assert_eq!(
        engine(1, true).price(&option, &market()).unwrap(),
        engine(1, false).price(&option, &market()).unwrap()
    );
    for samples in [1, 2, 3, 128, 129, 256, 257, 513] {
        let positive = f64::from(samples)
            * engine(samples, false).price(&option, &market()).unwrap()
            - if samples == 1 {
                0.0
            } else {
                f64::from(samples - 1)
                    * engine(samples - 1, false)
                        .price(&option, &market())
                        .unwrap()
            };
        // Opposite terminal log-prices sum to twice the drift (including discount).
        let opposite = 10_000.0 * (-0.08_f64).exp() / positive;
        let paired = engine(2 * samples, true)
            .price_with_statistics(&option, &market())
            .unwrap();
        let odd = engine(2 * samples - 1, true)
            .price_with_statistics(&option, &market())
            .unwrap();
        assert!(
            (f64::from(2 * samples) * paired.price()
                - f64::from(2 * samples - 1) * odd.price()
                - opposite)
                .abs()
                < 1e-7
        );
        assert_eq!(odd.standard_error(), None);
        assert_eq!(odd.confidence_interval(), None);
        assert_eq!(paired.standard_error().is_some(), samples > 1);
    }
    let first_pair = engine(2, true).price(&option, &market()).unwrap();
    let two_pairs = engine(4, true)
        .price_with_statistics(&option, &market())
        .unwrap();
    assert!(
        (two_pairs.standard_error().unwrap() - (first_pair - two_pairs.price()).abs()).abs()
            < 1e-12
    );
}

#[test]
fn every_sampling_combination_replays_analytics_across_threads_and_failures() {
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        for antithetic in [false, true] {
            for paths in [1, 2, 256, 512, 1024] {
                for seed in [0, 42, u64::MAX] {
                    let engine = MonteCarloVanillaEngine::new(
                        MonteCarloSettings {
                            path_count: paths,
                            seed: Some(seed),
                            sampling,
                            antithetic,
                            max_active_workers: 1,
                        }
                        .into(),
                    )
                    .unwrap();
                    for direction in [OptionType::Call, OptionType::Put] {
                        let option = contract(direction);
                        let expected = engine.price_with_statistics(&option, &market()).unwrap();
                        for max_active_workers in [0, 2, 4, i32::MAX] {
                            let parallel = MonteCarloVanillaEngine::new(
                                MonteCarloSettings {
                                    max_active_workers,
                                    ..engine.settings().sampling
                                }
                                .into(),
                            )
                            .unwrap();
                            assert_eq!(
                                parallel.price_with_statistics(&option, &market()).unwrap(),
                                expected
                            );
                        }
                    }
                }
            }
            let engine = MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    path_count: 1024,
                    seed: Some(42),
                    sampling,
                    antithetic,
                    max_active_workers: 1,
                }
                .into(),
            )
            .unwrap();
            let option = contract(OptionType::Call);
            let context = market();
            let expected = engine
                .price_with_greeks(&option, &context, GreeksRequest::all())
                .unwrap();
            assert_eq!(
                expected,
                numerical_greeks(
                    &engine,
                    &option,
                    &context,
                    GreeksRequest::all(),
                    Default::default(),
                )
                .unwrap(),
            );
            let bounds = ImpliedVolatilitySettings::new(0.1, 0.4);
            let sigma =
                implied_volatility(&engine, &option, &context, expected.price(), bounds).unwrap();
            assert!((sigma - 0.2).abs() < 1e-8);
            for max_active_workers in [0, 2, 4] {
                let parallel = MonteCarloVanillaEngine::new(
                    MonteCarloSettings {
                        max_active_workers,
                        ..engine.settings().sampling
                    }
                    .into(),
                )
                .unwrap();
                assert_eq!(
                    parallel
                        .price_with_greeks(&option, &context, GreeksRequest::all())
                        .unwrap(),
                    expected
                );
                assert_eq!(
                    implied_volatility(&parallel, &option, &context, expected.price(), bounds)
                        .unwrap(),
                    sigma
                );
            }
            let shifted = context
                .replace(PricingContextChanges {
                    spot_price: Some(101.0),
                    ..Default::default()
                })
                .unwrap();
            let down = context
                .replace(PricingContextChanges {
                    spot_price: Some(99.0),
                    ..Default::default()
                })
                .unwrap();
            let analysis = kiyosi::numerical_greeks(
                &engine,
                &option,
                &context,
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                NumericalShiftSettings {
                    spot_shift: Some(1.0),
                    ..Default::default()
                },
            )
            .unwrap();
            let up_price = engine.price(&option, &shifted).unwrap();
            let down_price = engine.price(&option, &down).unwrap();
            assert!(
                (analysis.require(Greek::Delta).unwrap() - (up_price - down_price) / 2.0).abs()
                    < 1e-10
            );
            assert!(
                (analysis.require(Greek::Gamma).unwrap()
                    - (up_price - 2.0 * analysis.price() + down_price))
                    .abs()
                    < 1e-10
            );
            assert!(matches!(
                kiyosi::numerical_greeks(
                    &engine,
                    &contract(OptionType::Put),
                    &context,
                    GreeksRequest::new([Greek::Rho]),
                    NumericalShiftSettings {
                        rate_shift: 1000.0,
                        ..Default::default()
                    }
                )
                .unwrap_err(),
                Error::ComputationFailure(_)
            ));
            assert_eq!(engine.price(&option, &context).unwrap(), expected.price());
            let unseeded = MonteCarloVanillaEngine::new(
                MonteCarloSettings {
                    seed: None,
                    ..engine.settings().sampling
                }
                .into(),
            )
            .unwrap();
            let linear = EuropeanOption::new(
                OptionType::Call,
                1e-100,
                option.effective_time(),
                option.expiry_time(),
            )
            .unwrap();
            let analysis = unseeded
                .price_with_greeks(
                    &linear,
                    &context,
                    GreeksRequest::new([Greek::Delta, Greek::Gamma]),
                )
                .unwrap();
            assert!(
                (analysis.require(Greek::Delta).unwrap() - analysis.price() / 100.0).abs() < 1e-9
            );
            assert!(analysis.require(Greek::Gamma).unwrap().abs() < 1e-7);
            assert_eq!(unseeded.settings().sampling.seed, None);
            std::thread::scope(|scope| {
                let tasks: Vec<_> = (0..3)
                    .map(|_| scope.spawn(|| engine.price(&option, &context).unwrap()))
                    .collect();
                for task in tasks {
                    assert_eq!(task.join().unwrap(), expected.price());
                }
            });
        }
    }
}

#[test]
fn antithetic_companion_failures_preserve_engine_and_inputs() {
    let option = contract(OptionType::Call);
    let context = market()
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(0.5, -0.6, 1.0)
                    .unwrap()
                    .into(),
            ),
            spot_price: Some(1.7e308),
            ..Default::default()
        })
        .unwrap();
    let one = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 1,
            seed: Some(42),
            sampling: MonteCarloSampling::Sobol,
            antithetic: true,
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    assert!(one.price(&option, &context).unwrap().is_finite());
    let pair = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 2,
            ..one.settings().sampling
        },
        step_count: one.settings().step_count,
    })
    .unwrap();
    let baseline = pair.price(&option, &market()).unwrap();
    assert!(matches!(
        pair.price(&option, &context).unwrap_err(),
        Error::ComputationFailure(_)
    ));
    assert_eq!(pair.price(&option, &market()).unwrap(), baseline);
    assert!(pair.settings().sampling.antithetic);
}

#[test]
fn default_path_count_supports_both_sampling_methods() {
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                sampling,
                ..Default::default()
            }
            .into(),
        )
        .unwrap();
        assert_eq!(engine.settings().sampling.sampling, sampling);
    }
}

#[test]
fn estimate_reconstruction_validates_statistics_and_preserves_reporting() {
    let estimate = MonteCarloEstimate::from_statistics(
        10.0,
        Some(2.0),
        kiyosi::engines::MonteCarloUncertaintyStatus::Available,
        Some(u64::MAX),
    )
    .unwrap();
    assert_eq!(estimate.price(), 10.0);
    assert_eq!(estimate.seed(), Some(u64::MAX));
    assert_eq!(estimate.standard_error(), Some(2.0));
    assert_eq!(
        estimate.confidence_interval(),
        Some((6.080_072_030_919_892, 13.919_927_969_080_108))
    );
    assert_eq!(
        MonteCarloEstimate::from_statistics(
            10.0,
            None,
            kiyosi::engines::MonteCarloUncertaintyStatus::InsufficientObservations,
            None,
        )
        .unwrap()
        .confidence_interval(),
        None
    );
    for (price, error) in [
        (f64::NAN, None),
        (10.0, Some(-1.0)),
        (10.0, Some(f64::INFINITY)),
        (f64::MAX, Some(f64::MAX)),
    ] {
        assert!(matches!(
            MonteCarloEstimate::from_statistics(
                price,
                error,
                kiyosi::engines::MonteCarloUncertaintyStatus::Available,
                None,
            ),
            Err(Error::ComputationFailure(_))
        ));
    }
}

#[test]
fn resolved_seed_engines_preserve_configuration_and_replay() -> Result<()> {
    let settings = MonteCarloSettings {
        path_count: 64,
        max_active_workers: 1,
        antithetic: true,
        sampling: MonteCarloSampling::Sobol,
        ..Default::default()
    };
    macro_rules! check {
        ($engine:expr) => {{
            let original = $engine;
            let seeded = original.with_resolved_seed()?;
            assert_eq!(original.settings().seed, None);
            let seed = seeded.settings().seed.expect("resolved seed");
            assert_eq!(
                seeded.settings(),
                MonteCarloSettings {
                    seed: Some(seed),
                    ..settings
                }
            );
            assert_eq!(seeded.with_resolved_seed()?, seeded);
        }};
    }
    check!(MonteCarloDigitalEngine::new(settings)?);
    check!(MonteCarloBarrierEngine::new(settings)?);
    check!(MonteCarloAutocallableEngine::new(settings)?);
    check!(MonteCarloAccumulatorEngine::new(settings)?);
    let vanilla = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: settings,
        step_count: 100,
    })?
    .with_resolved_seed()?;
    let asian = MonteCarloAsianEngine::new(MonteCarloGridSettings {
        sampling: settings,
        step_count: 100,
    })?
    .with_resolved_seed()?;
    assert_eq!(vanilla.settings().step_count, 100);
    assert_eq!(asian.settings().step_count, 100);
    assert_eq!(vanilla.with_resolved_seed()?, vanilla);
    assert_eq!(asian.with_resolved_seed()?, asian);
    let price = vanilla.price(&contract(OptionType::Call), &market())?;
    assert_eq!(
        vanilla.price(&contract(OptionType::Call), &market())?,
        price
    );
    Ok(())
}

#[test]
fn grid_settings_roundtrip_and_changes_preserve_unmodified_controls() -> Result<()> {
    let sampling = MonteCarloSettings {
        path_count: 64,
        max_active_workers: 1,
        seed: Some(42),
        sampling: MonteCarloSampling::Sobol,
        antithetic: true,
    };
    let settings = MonteCarloGridSettings {
        sampling,
        step_count: 100,
    };
    let vanilla = MonteCarloVanillaEngine::new(settings)?;
    let asian = MonteCarloAsianEngine::new(settings)?;
    assert_eq!(vanilla.settings(), settings);
    assert_eq!(asian.settings(), settings);
    assert_eq!(MonteCarloVanillaEngine::new(vanilla.settings())?, vanilla);
    assert_eq!(MonteCarloAsianEngine::new(asian.settings())?, asian);
    let changed = MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 128,
            ..sampling
        },
        ..settings
    };
    for actual in [
        MonteCarloVanillaEngine::new(changed)?.settings(),
        MonteCarloAsianEngine::new(changed)?.settings(),
    ] {
        assert_eq!(actual.step_count, 100);
        assert_eq!(actual.sampling.path_count, 128);
        assert_eq!(actual.sampling.seed, Some(42));
        assert!(actual.sampling.antithetic);
    }
    assert!(
        MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            step_count: 1,
            ..settings
        })
        .is_ok()
    );
    assert!(matches!(
        MonteCarloAsianEngine::new(MonteCarloGridSettings {
            step_count: 1,
            ..settings
        }),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            step_count: 0,
            ..settings
        }),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn vanilla_sampling_stays_within_price_error_across_fixed_seeds() -> Result<()> {
    let option = contract(OptionType::Call);
    let context = market();
    // QuantLib analytic European reference for this market and contract.
    let expected = 9.227_005_508_154_036;
    for antithetic in [false, true] {
        for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
            let mut bias = 0.0;
            let mut squared_error = 0.0;
            for seed in 0..16 {
                let engine = MonteCarloVanillaEngine::new(
                    MonteCarloSettings {
                        path_count: 131_072,
                        seed: Some(seed),
                        sampling,
                        antithetic,
                        max_active_workers: 1,
                    }
                    .into(),
                )?;
                let error = engine.price(&option, &context)? - expected;
                bias += error / 16.0;
                squared_error += error.powi(2) / 16.0;
            }
            assert!(bias.abs() <= 0.05, "{sampling:?} {antithetic}: {bias}");
            let rmse = squared_error.sqrt();
            assert!(rmse <= 0.05, "{sampling:?} {antithetic}: {rmse}");
        }
    }
    Ok(())
}
