use kiyosi::engines::{
    BinomialVanillaSettings, MonteCarloGridSettings, MonteCarloSampling, MonteCarloSettings,
};
use kiyosi::*;

fn option(direction: OptionType, strike: f64) -> AmericanOption {
    AmericanOption::new(
        direction,
        strike,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

fn market(rate: f64, dividend: f64, volatility: f64, spot: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, volatility).unwrap(),
        spot,
        Date::new(2025, 1, 1).unwrap().start_of_day(),
    )
    .unwrap()
}

#[test]
fn stochastic_american_prices_ignore_unused_flat_curve_knots() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let late = Date::new(2500, 1, 1)?.start_of_day();
    let end = late.add_days(1)?;
    let curve = RateTermStructure::new(start, vec![late, late.add_micros(1)?, end], vec![1.0; 3])?;
    let node_market = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.0, 0.01)?,
        100.0,
        start,
    )?;
    let flat_market = market(0.0, 0.0, 0.01, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 512,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 7,
    })?;

    for direction in [OptionType::Call, OptionType::Put] {
        let option = AmericanOption::new(direction, 100.0, start, end)?;
        let strikes = [100.0, 110.0];
        assert_eq!(
            engine.price(&option, &node_market)?,
            engine.price(&option, &flat_market)?
        );
        assert_eq!(
            engine.price_strikes(&option, &node_market, &strikes)?,
            engine.price_strikes(&option, &flat_market, &strikes)?,
        );
        let uncovered = AmericanOption::new(direction, 100.0, start, end.add_micros(1)?)?;
        assert!(matches!(
            engine.price(&uncovered, &node_market),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            engine.price_strikes(&uncovered, &node_market, &strikes),
            Err(Error::InvalidInput(_))
        ));
    }
    Ok(())
}

#[test]
fn american_strike_batch_caps_combined_exercise_work() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 100_000,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 100,
    })?;
    let strikes: Vec<_> = (50..152).map(f64::from).collect();
    assert!(matches!(
        engine.price_strikes(&put, &market(0.05, 0.02, 0.2, 100.0), &strikes),
        Err(Error::InvalidInput(message)) if message.contains("one billion simulated path steps")
    ));
    assert_eq!(
        engine
            .price_strikes(&put, &market(0.05, 0.02, 0.0, 100.0), &strikes)?
            .len(),
        strikes.len()
    );
    Ok(())
}

#[test]
fn zero_volatility_strike_batch_skips_flat_quote_dates() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let start = put.effective_time();
    let times = (1..16_384)
        .map(|seconds| start.add_micros(seconds * 1_000_000))
        .chain([Ok(put.expiry_time())])
        .collect::<Result<Vec<_>>>()?;
    let rates = RateTermStructure::new(start, times, vec![1.0; 16_384])?;
    let model = BlackScholesMertonParameters::new(rates, 0.0, 0.0)?;
    let context = PricingContext::new(model, 100.0, start)?;
    let engine = MonteCarloVanillaEngine::default();
    let strikes: Vec<_> = (100..64_100).map(f64::from).collect();
    let prices = engine.price_strikes(&put, &context, &strikes)?;
    assert_eq!(prices.len(), strikes.len());
    for (&price, strike) in prices.iter().zip(strikes) {
        assert!((price - (strike - 100.0)).abs() < 1e-9);
    }
    let strikes = [110.0, 90.0, 110.0, 104.0];
    let prices = engine.price_strikes(&put, &context, &strikes)?;
    let expected = strikes.map(|strike| (strike - 100.0).max(0.0));
    for (&actual, expected) in prices.iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-12, "{actual} vs {expected}");
    }
    assert_eq!(prices.len(), strikes.len());
    Ok(())
}

#[test]
fn mixed_american_greeks_replay_individual_stencils() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let snapshot = market(0.05, 0.02, 0.2, 100.0).replace(PricingContextChanges {
        valuation_time: Some(put.effective_time().add_days(30)?),
        ..Default::default()
    })?;
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                path_count: 4096,
                seed: Some(42),
                antithetic: true,
                sampling,
                max_active_workers: 2,
            },
            step_count: 50,
        })?;
        let combined = engine.price_with_greeks(&put, &snapshot, GreeksRequest::all())?;
        assert_eq!(
            combined.price().to_bits(),
            engine.price(&put, &snapshot)?.to_bits()
        );
        assert_eq!(combined.seed(), Some(42));
        for greek in Greek::ALL {
            let single = engine.price_with_greeks(&put, &snapshot, GreeksRequest::new([greek]))?;
            assert_eq!(
                combined.require(greek)?.to_bits(),
                single.require(greek)?.to_bits(),
                "{greek:?}"
            );
        }
        let time_greeks = [Greek::Theta, Greek::Charm, Greek::Color];
        let scalar = numerical_greeks(
            &engine,
            &put,
            &snapshot,
            GreeksRequest::new(time_greeks),
            Default::default(),
        )?;
        for greek in time_greeks {
            assert_eq!(
                combined.require(greek)?.to_bits(),
                scalar.require(greek)?.to_bits()
            );
        }
    }
    Ok(())
}

#[test]
fn american_work_limit_rejects_large_grids_before_sampling() {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.0, 0.2, 100.0);
    for antithetic in [false, true] {
        let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                path_count: 100_001,
                seed: Some(42),
                antithetic,
                ..Default::default()
            },
            step_count: 10_000,
        })
        .unwrap();
        assert!(matches!(
            engine.price(&put, &context),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            engine.price_with_greeks(&put, &context, GreeksRequest::new([Greek::Delta])),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            implied_volatility(
                &engine,
                &put,
                &context,
                1.0,
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            ),
            Err(Error::InvalidInput(_))
        ));
        let expiry = context
            .replace(PricingContextChanges {
                valuation_time: Some(put.expiry_time()),
                spot_price: Some(90.0),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(engine.price(&put, &expiry).unwrap(), 10.0);
        let european = EuropeanOption::new(
            OptionType::Call,
            100.0,
            put.effective_time(),
            put.expiry_time(),
        )
        .unwrap();
        let expected = engine.price(&european, &context).unwrap();
        assert!(expected > 0.0);
        assert_eq!(
            engine
                .price(&option(OptionType::Call, 100.0), &context)
                .unwrap(),
            expected
        );
        assert_eq!(engine.settings().sampling.seed, Some(42));
    }
}

#[test]
fn reverse_training_accepts_paths_beyond_the_full_matrix_limit() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.02, 0.2, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 1_000_000,
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        },
        step_count: 150,
    })?;
    let reference = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 2000,
        ..Default::default()
    })?
    .price(&put, &context)?;
    let price = engine.price(&put, &context)?;
    assert!((price - reference).abs() < 0.04, "{price} != {reference}");
    Ok(())
}

#[test]
fn nonfinite_continuation_regressions_fail_without_changing_the_engine() {
    let context = market(-0.1, 0.0, 0.2, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 128,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 4,
    })
    .unwrap();
    let ordinary = option(OptionType::Call, 100.0);
    let before = engine.price(&ordinary, &context).unwrap();
    for strike in [1e-100, 1e-300] {
        let extreme = option(OptionType::Call, strike);
        assert!(matches!(
            engine.price(&extreme, &context),
            Err(Error::ComputationFailure(_))
        ));
        assert!(matches!(
            engine.price_with_greeks(&extreme, &context, GreeksRequest::new([Greek::Delta])),
            Err(Error::ComputationFailure(_))
        ));
    }
    assert_eq!(engine.price(&ordinary, &context).unwrap(), before);
    assert_eq!(engine.settings().sampling.seed, Some(42));
}

#[test]
fn american_put_includes_immediate_exercise_and_validates_steps_after_expiry() {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.1, 0.0, 0.1, 50.0);
    let engine = MonteCarloVanillaEngine::new(
        MonteCarloSettings {
            path_count: 4096,
            seed: Some(42),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    assert!((engine.price(&put, &context).unwrap() - 50.0).abs() < 1e-10);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: engine.settings().sampling,
        step_count: 1,
    })
    .unwrap();
    assert!(matches!(
        engine.price(&put, &context).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let expiry = context
        .replace(PricingContextChanges {
            valuation_time: Some(put.expiry_time()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(engine.price(&put, &expiry).unwrap(), 50.0);
}

#[test]
fn sparse_and_rank_deficient_paths_preserve_exercise_and_currency_scaling() {
    for paths in [1, 3, 4, 127] {
        for antithetic in [false, true] {
            let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: paths,
                    seed: Some(42),
                    antithetic,
                    ..Default::default()
                },
                step_count: 4,
            })
            .unwrap();
            // Deterministic decreasing spots leave a constant regression basis.
            let price = engine
                .price(
                    &option(OptionType::Put, 100.0),
                    &market(0.0, 0.1, f64::MIN_POSITIVE, 50.0),
                )
                .unwrap();
            assert!((price - (100.0 - 50.0 * (-0.1_f64).exp())).abs() < 1e-12);
            for scale in [0.01, 100.0] {
                let scaled = engine
                    .price(
                        &option(OptionType::Put, 100.0 * scale),
                        &market(0.0, 0.1, f64::MIN_POSITIVE, 50.0 * scale),
                    )
                    .unwrap();
                assert!((scaled / scale - price).abs() < 1e-11);
            }
        }
    }
    // The constant fit selects exercise when intrinsic value exceeds continuation.
    for direction in [OptionType::Call, OptionType::Put] {
        let (rate, dividend, spot) = if direction == OptionType::Call {
            (-0.1, 0.0, 200.0)
        } else {
            (0.1, 0.0, 50.0)
        };
        let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                path_count: 4,
                seed: Some(42),
                ..Default::default()
            },
            step_count: 4,
        })
        .unwrap();
        assert!(
            (engine
                .price(
                    &option(direction, 100.0),
                    &market(rate, dividend, 1e-12, spot)
                )
                .unwrap()
                - (spot - 100.0_f64).abs())
            .abs()
                < 1e-10
        );
    }
}

#[test]
fn sampling_combinations_preserve_threads_seeds_and_exact_odd_paths() {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.02, 0.2, 100.0);
    let reference = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 2000,
        ..Default::default()
    })
    .unwrap()
    .price(&put, &context)
    .unwrap();
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        for antithetic in [false, true] {
            let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: 32768,
                    seed: Some(42),
                    max_active_workers: 1,
                    sampling,
                    antithetic,
                },
                step_count: 49,
            })
            .unwrap();
            let price = engine.price(&put, &context).unwrap();
            assert!(
                (price - reference).abs() < 0.3,
                "{sampling:?}, {antithetic}: {price} != {reference}"
            );
            for threads in [0, 2, 4] {
                let parallel = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                    sampling: MonteCarloSettings {
                        max_active_workers: threads,
                        ..engine.settings().sampling
                    },
                    step_count: engine.settings().step_count,
                })
                .unwrap();
                assert_eq!(parallel.price(&put, &context).unwrap(), price);
            }
            let changed = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    seed: Some(u64::MAX),
                    ..engine.settings().sampling
                },
                step_count: engine.settings().step_count,
            })
            .unwrap();
            assert_ne!(changed.price(&put, &context).unwrap(), price);
        }
    }
    for steps in [3, 7, 50] {
        for paths in [1, 3, 511, 513, 19999] {
            let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: paths,
                    seed: Some(42),
                    antithetic: true,
                    ..Default::default()
                },
                step_count: steps,
            })
            .unwrap();
            let odd = engine.price(&put, &context).unwrap();
            let even = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: paths + 1,
                    ..engine.settings().sampling
                },
                step_count: engine.settings().step_count,
            })
            .unwrap()
            .price(&put, &context)
            .unwrap();
            assert!(odd.is_finite());
            if paths >= 511 {
                assert_ne!(odd, even);
            }
        }
    }
}

#[test]
fn terminal_only_call_preserves_price_and_immediate_exercise_floor() {
    let call = option(OptionType::Call, 100.0);
    let european = EuropeanOption::new(
        OptionType::Call,
        100.0,
        call.effective_time(),
        call.expiry_time(),
    )
    .unwrap();
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        for antithetic in [false, true] {
            for (rate, dividend) in [(0.0, 0.0), (0.05, -0.02)] {
                let context = market(rate, dividend, 0.2, 100.0);
                let engine = MonteCarloVanillaEngine::new(
                    MonteCarloSettings {
                        path_count: 1024,
                        seed: Some(42),
                        sampling,
                        antithetic,
                        ..Default::default()
                    }
                    .into(),
                )
                .unwrap();
                let price = engine.price(&european, &context).unwrap();
                for steps in [3, 50, 10000] {
                    let other = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                        sampling: engine.settings().sampling,
                        step_count: steps,
                    })
                    .unwrap();
                    assert_eq!(other.price(&call, &context).unwrap(), price);
                }
                let deep = market(0.0, 0.0, 0.2, 2000.0);
                let one = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                    sampling: MonteCarloSettings {
                        path_count: 1,
                        ..engine.settings().sampling
                    },
                    step_count: engine.settings().step_count,
                })
                .unwrap();
                assert_eq!(
                    one.price(&call, &deep).unwrap(),
                    one.price(&european, &deep).unwrap().max(1900.0)
                );
            }
        }
    }
}

#[test]
fn shared_sample_greeks_and_implied_volatility_preserve_inputs() {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.02, 0.2, 100.0);
    let shifts = NumericalShiftSettings {
        spot_shift: Some(MonteCarloVanillaEngine::default().default_spot_shift(&put, &context)),
        volatility_shift: Some(0.02),
        rate_shift: 0.01,
        time_shift: Some(std::time::Duration::from_secs(172_800)),
    };
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        for antithetic in [false, true] {
            let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: 1024,
                    seed: Some(42),
                    sampling,
                    antithetic,
                    ..Default::default()
                },
                step_count: 6,
            })
            .unwrap();
            let all =
                kiyosi::numerical_greeks(&engine, &put, &context, GreeksRequest::all(), shifts)
                    .unwrap();
            let scalar =
                numerical_greeks(&engine, &put, &context, GreeksRequest::all(), shifts).unwrap();
            assert_eq!(all.values(), scalar.values());
            assert_eq!(all.price(), engine.price(&put, &context).unwrap());
            for greek in Greek::ALL {
                let selected = kiyosi::numerical_greeks(
                    &engine,
                    &put,
                    &context,
                    GreeksRequest::new([greek]),
                    shifts,
                )
                .unwrap();
                assert_eq!(selected.get(greek), all.get(greek));
            }
            let solved = implied_volatility(
                &engine,
                &put,
                &context,
                all.price(),
                ImpliedVolatilitySettings::new(0.15, 0.25),
            )
            .unwrap();
            assert!((solved - 0.2).abs() < 1e-7, "{solved}");
            assert!(matches!(
                implied_volatility(
                    &engine,
                    &put,
                    &context,
                    -1.0,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                )
                .unwrap_err(),
                Error::RootNotBracketed(_)
            ));
            let unavailable = kiyosi::numerical_greeks(
                &engine,
                &put,
                &context,
                GreeksRequest::new([Greek::Gamma]),
                NumericalShiftSettings {
                    spot_shift: Some(200.0),
                    ..shifts
                },
            )
            .unwrap();
            assert_eq!(unavailable.get(Greek::Gamma), None);
            assert_eq!(unavailable.price(), all.price());
            assert_eq!(engine.price(&put, &context).unwrap(), all.price());
            assert_eq!(
                context.model_parameters().as_bsm().unwrap().volatility(),
                0.2
            );
        }
    }
    let unseeded = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 1024,
            ..Default::default()
        },
        step_count: 6,
    })
    .unwrap();
    assert!(
        kiyosi::numerical_greeks(&unseeded, &put, &context, GreeksRequest::all(), shifts).is_ok()
    );
    assert_eq!(unseeded.settings().sampling.seed, None);
}

#[test]
fn reverse_training_spot_greeks_match_scalar_price_stencils() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 680_000,
            seed: Some(42),
            max_active_workers: 4,
            ..Default::default()
        },
        step_count: 50,
    })?;
    let price = |spot| engine.price(&put, &market(0.05, 0.02, 0.2, spot));
    let result = engine.price_with_greeks(
        &put,
        &market(0.05, 0.02, 0.2, 100.0),
        GreeksRequest::new([Greek::Delta, Greek::Gamma]),
    )?;
    let (center, up, down) = (price(100.0)?, price(108.0)?, price(92.0)?);
    assert_eq!(result.seed(), Some(42));
    assert_eq!(result.price(), center);
    assert_eq!(result.require(Greek::Delta)?, (up - down) / 16.0);
    assert_eq!(
        result.require(Greek::Gamma)?,
        ((up - center) - (center - down)) / 64.0
    );
    Ok(())
}

#[test]
fn rate_stencils_crossing_zero_keep_one_exercise_estimator() {
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 2048,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 6,
    })
    .unwrap();
    let requested = NumericalShiftSettings::default().rate_shift;
    let tiny = f64::from_bits(1);
    for (direction, dividend) in [(OptionType::Call, tiny), (OptionType::Put, -tiny)] {
        let contract = option(direction, 100.0);
        for (rate, bump) in [
            (-requested / 2.0, libm::nextafter(requested, 0.0)),
            (0.0, requested),
            (requested / 2.0, requested),
        ] {
            let context = market(rate, 0.0, 0.2, 100.0);
            let result = engine
                .price_with_greeks(&contract, &context, GreeksRequest::new([Greek::Rho]))
                .unwrap();
            let shift = (rate + bump) - rate;
            assert_eq!(rate - (rate - shift), shift);
            // A subnormal dividend of the opposite sign forces the grid without changing BSM coefficients.
            let up = engine
                .price(&contract, &market(rate + shift, dividend, 0.2, 100.0))
                .unwrap();
            let down = engine
                .price(&contract, &market(rate - shift, dividend, 0.2, 100.0))
                .unwrap();
            assert!(
                (result.require(Greek::Rho).unwrap() - (up - down) / (2.0 * shift)).abs() < 1e-10
            );
            assert_eq!(result.price(), engine.price(&contract, &context).unwrap());
        }
    }
}

#[test]
fn validation_order_expiry_and_failed_bumps_preserve_valid_inputs() {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.02, 0.2, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 127,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 6,
    })
    .unwrap();
    let price = engine.price(&put, &context).unwrap();
    let expiry = put.expiry_time();
    let at_expiry = context
        .replace(PricingContextChanges {
            valuation_time: Some(expiry),
            ..Default::default()
        })
        .unwrap();
    let result = engine
        .price_with_greeks(&put, &at_expiry, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.price(), 0.0);
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        assert_eq!(result.get(greek), None);
    }
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
    }
    assert!(matches!(
        implied_volatility(
            &engine,
            &put,
            &at_expiry,
            0.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    for time in [
        Date::new(2024, 12, 31).unwrap().start_of_day(),
        Timestamp::new(put.expiry_time().date(), 0, 0, 0, 1).unwrap(),
    ] {
        let shifted = context
            .replace(PricingContextChanges {
                valuation_time: Some(time),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            engine.price(&put, &shifted).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let curve = RateTermStructure::new(
        put.effective_time(),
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
    let node = context
        .replace(PricingContextChanges {
            model_parameters: Some(model.into()),
            valuation_time: Some(expiry),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&put, &node).unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        engine
            .price_with_greeks(&put, &node, GreeksRequest::new([]))
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    assert!(matches!(
        implied_volatility(
            &engine,
            &put,
            &node,
            f64::NAN,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));

    assert!(matches!(
        kiyosi::numerical_greeks(
            &engine,
            &put,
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
    assert!(matches!(
        engine
            .price(&put, &market(0.05, 0.02, 1000.0, 100.0))
            .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    assert_eq!(engine.price(&put, &context).unwrap(), price);
    assert_eq!(
        context.model_parameters().as_bsm().unwrap().volatility(),
        0.2
    );
}

#[test]
fn automatic_spot_bumps_match_explicit_product_defaults() {
    let context = market(0.05, 0.03, 0.2, 100.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 8192,
            seed: Some(42),
            max_active_workers: 1,
            ..Default::default()
        },
        step_count: 19,
    })
    .unwrap();
    let put = option(OptionType::Put, 100.0);
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let automatic = engine.price_with_greeks(&put, &context, request).unwrap();
    let explicit = kiyosi::numerical_greeks(
        &engine,
        &put,
        &context,
        request,
        NumericalShiftSettings {
            spot_shift: Some(8.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(automatic, explicit);
    let generic = numerical_greeks(&engine, &put, &context, request, Default::default()).unwrap();
    assert_eq!(automatic, generic);
    let european = EuropeanOption::new(
        OptionType::Put,
        100.0,
        put.effective_time(),
        put.expiry_time(),
    )
    .unwrap();
    assert_eq!(
        engine
            .price_with_greeks(&european, &context, request)
            .unwrap(),
        kiyosi::numerical_greeks(
            &engine,
            &european,
            &context,
            request,
            NumericalShiftSettings {
                spot_shift: Some(0.01),
                ..Default::default()
            }
        )
        .unwrap()
    );
}

#[test]
fn monte_carlo_step_counts_are_intervals_with_two_required_for_american_exercise() {
    let context = market(0.05, 0.02, 0.2, 100.0);
    let put = option(OptionType::Put, 100.0);
    let settings = MonteCarloSettings {
        path_count: 64,
        seed: Some(42),
        ..Default::default()
    };
    let two = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: settings,
        step_count: 2,
    })
    .unwrap();
    let price = two.price(&put, &context).unwrap();
    assert!(price > 0.0 && price < 100.0);
    assert_eq!(two.settings().step_count, 2);
    assert_eq!(
        MonteCarloAsianEngine::new(MonteCarloGridSettings {
            sampling: settings,
            step_count: 2
        })
        .unwrap()
        .settings()
        .step_count,
        2
    );
    let one = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: settings,
        step_count: 1,
    })
    .unwrap();
    assert!(matches!(
        one.price(&put, &context),
        Err(Error::InvalidInput(_))
    ));
    let expiry = context
        .replace(PricingContextChanges {
            valuation_time: Some(put.expiry_time()),
            spot_price: Some(90.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(one.price(&put, &expiry).unwrap(), 10.0);
}

#[test]
fn batched_volatility_scenarios_replay_scalar_exercise_paths() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let sigma = 0.25;
    let shift = 0.03125;
    let context = |volatility| market(0.05, 0.02, volatility, 100.0);
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                path_count: 16_384,
                seed: Some(42),
                max_active_workers: 4,
                sampling,
                ..Default::default()
            },
            step_count: 360,
        })?;
        let result = engine.price_with_greeks_with_settings(
            &put,
            &context(sigma),
            GreeksRequest::new([Greek::Vega, Greek::Volga]),
            NumericalShiftSettings {
                volatility_shift: Some(shift),
                ..Default::default()
            },
        )?;
        let center = engine.price(&put, &context(sigma))?;
        let up = engine.price(&put, &context(sigma + shift))?;
        let down = engine.price(&put, &context(sigma - shift))?;
        assert_eq!(result.seed(), Some(42));
        assert_eq!(result.price(), center);
        assert_eq!(result.require(Greek::Vega)?, (up - down) / (2.0 * shift));
        assert_eq!(
            result.require(Greek::Volga)?,
            ((up - center) - (center - down)) / (shift * shift)
        );
    }
    Ok(())
}

#[test]
fn equal_volatility_rate_stencils_match_scalar_exercise_paths() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let shift = 0.015_625;
    let rate = 0.0625;
    let dividend = 0.03125;
    let context = |r, q| market(r, q, 0.25, 100.0);
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                path_count: 4096,
                seed: Some(42),
                sampling,
                ..Default::default()
            },
            step_count: 100,
        })?;
        let result = engine.price_with_greeks_with_settings(
            &put,
            &context(rate, dividend),
            GreeksRequest::new([Greek::Rho, Greek::DividendRho]),
            NumericalShiftSettings {
                rate_shift: shift,
                ..Default::default()
            },
        )?;
        for (greek, high, low) in [
            (
                Greek::Rho,
                context(rate + shift, dividend),
                context(rate - shift, dividend),
            ),
            (
                Greek::DividendRho,
                context(rate, dividend + shift),
                context(rate, dividend - shift),
            ),
        ] {
            let expected = (engine.price(&put, &high)? - engine.price(&put, &low)?) / (2.0 * shift);
            assert!((result.require(greek)? - expected).abs() < 1e-9);
        }
    }
    Ok(())
}

#[test]
fn out_of_sample_american_skips_unused_exercise_budget() -> Result<()> {
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 100_001,
            seed: Some(42),
            max_active_workers: 1,
            ..Default::default()
        },
        step_count: 10_000,
    })?;
    let put = option(OptionType::Put, 100.0);
    let call = option(OptionType::Call, 100.0);
    let live = market(0.05, 0.0, 0.2, 95.0);
    let expiry = live.replace(PricingContextChanges {
        valuation_time: Some(put.expiry_time()),
        ..Default::default()
    })?;
    assert_eq!(
        engine.price_american_out_of_sample(&put, &expiry, 4096)?,
        5.0
    );
    let deterministic = market(0.05, 0.0, 0.0, 95.0);
    assert_eq!(
        engine.price_american_out_of_sample(&put, &deterministic, 4096)?,
        5.0
    );
    assert_eq!(
        engine.price_american_out_of_sample(&call, &live, 4096)?,
        engine.price(&call, &live)?
    );
    assert!(matches!(
        engine.price_american_out_of_sample(&put, &live, 4096),
        Err(Error::InvalidInput(message)) if message.contains("one billion path steps")
    ));
    assert!(matches!(
        engine.price_american_out_of_sample(&put, &expiry, 0),
        Err(Error::InvalidInput(message)) if message.contains("path_count")
    ));
    Ok(())
}

#[test]
fn out_of_sample_american_keeps_the_training_exercise_decision() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.0, 0.2, 60.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 256,
            seed: Some(32),
            max_active_workers: 1,
            ..Default::default()
        },
        step_count: 50,
    })?;
    assert_eq!(
        engine.price_american_out_of_sample(&put, &context, 4096)?,
        40.0
    );
    let out_of_money = market(0.05, 0.0, 0.2, 160.0);
    let price = engine.price_american_out_of_sample(&put, &out_of_money, 1)?;
    assert!(price > 0.0, "valuation paths give a positive payoff");
    Ok(())
}

#[test]
fn out_of_sample_american_call_keeps_the_terminal_sampling_decision() -> Result<()> {
    let call = option(OptionType::Call, 100.0);
    let context = market(0.0, 0.0, 0.2, 160.0);
    let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 256,
            seed: Some(0),
            max_active_workers: 1,
            ..Default::default()
        },
        step_count: 50,
    })?;
    let european = EuropeanOption::new(
        OptionType::Call,
        100.0,
        call.effective_time(),
        call.expiry_time(),
    )?;
    let terminal_sample = engine.price(&european, &context)?;
    assert!(
        terminal_sample < 60.0,
        "terminal sample was {terminal_sample}"
    );
    assert_eq!(
        engine.price_american_out_of_sample(&call, &context, 4096)?,
        terminal_sample
    );
    Ok(())
}

#[test]
fn out_of_sample_american_policy_replays_and_converges() -> Result<()> {
    let put = option(OptionType::Put, 100.0);
    let context = market(0.05, 0.02, 0.2, 100.0);
    let reference = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 2000,
        ..Default::default()
    })?
    .price(&put, &context)?;
    for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
        let mut squared_error = 0.0;
        for seed in [42, 111, 1729, 1999, 2111] {
            let settings = MonteCarloGridSettings {
                sampling: MonteCarloSettings {
                    path_count: 32_768,
                    seed: Some(seed),
                    max_active_workers: 1,
                    sampling,
                    antithetic: true,
                },
                step_count: 100,
            };
            let engine = MonteCarloVanillaEngine::new(settings)?;
            let actual = engine.price_american_out_of_sample(&put, &context, 8192)?;
            squared_error += (actual - reference).powi(2);
            if seed == 42 {
                let parallel = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
                    sampling: MonteCarloSettings {
                        max_active_workers: 4,
                        ..settings.sampling
                    },
                    ..settings
                })?;
                assert_eq!(
                    actual.to_bits(),
                    parallel
                        .price_american_out_of_sample(&put, &context, 8192)?
                        .to_bits()
                );
                assert!(matches!(
                    engine.price_american_out_of_sample(&put, &context, 0),
                    Err(Error::InvalidInput(_))
                ));
            }
        }
        assert!(
            (squared_error / 5.0).sqrt() < 0.055,
            "{sampling:?}: {squared_error}"
        );
    }
    Ok(())
}

#[test]
fn american_monte_carlo_strike_batch_replays_scalar_paths() -> Result<()> {
    let template = option(OptionType::Put, 100.0);
    let snapshot = market(0.05, 0.02, 0.25, 100.0);
    let strikes = [100.0, 70.0, 110.0, 85.0, 100.0, 75.0, 140.0];
    for (sampling, path_count) in [
        (MonteCarloSampling::PseudoRandom, 4095),
        (MonteCarloSampling::Sobol, 4096),
    ] {
        let settings = MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                sampling,
                path_count,
                antithetic: true,
                seed: Some(42),
                max_active_workers: 2,
            },
            step_count: 32,
        };
        let engine = MonteCarloVanillaEngine::new(settings)?;
        for (kind, terminal) in [
            (OptionType::Call, market(0.05, 0.0, 0.25, 100.0)),
            (OptionType::Put, market(0.0, 0.02, 0.25, 100.0)),
        ] {
            let prices = engine.price_strikes(&option(kind, 100.0), &terminal, &strikes)?;
            for (&strike, price) in strikes.iter().zip(prices) {
                assert_eq!(price, engine.price(&option(kind, strike), &terminal)?);
            }
        }
        let prices = engine.price_strikes(&template, &snapshot, &strikes)?;
        let expected = strikes
            .iter()
            .map(|&strike| engine.price(&option(OptionType::Put, strike), &snapshot))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(prices, expected);
        assert_eq!(
            engine.price_strikes(&template, &snapshot, &[100.0; 64])?,
            vec![expected[0]; 64]
        );
        let serial = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
            sampling: MonteCarloSettings {
                max_active_workers: 1,
                ..settings.sampling
            },
            ..settings
        })?;
        assert_eq!(
            prices,
            serial.price_strikes(&template, &snapshot, &strikes)?
        );
        assert_eq!(
            engine.price_strikes(&template, &snapshot, &[])?,
            Vec::<f64>::new()
        );
        assert!(matches!(
            engine.price_strikes(&template, &snapshot, &[100.0, -1.0]),
            Err(Error::InvalidInput(_))
        ));
    }
    Ok(())
}

#[test]
fn american_monte_carlo_spot_greeks_scale_with_currency_units() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(360)?;
    let put = |strike| AmericanOption::new(OptionType::Put, strike, start, end);
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let reference = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 3200,
        ..Default::default()
    })?
    .price_with_greeks(&put(100.0)?, &market(0.05, 0.02, 0.2, 100.0), request)?;

    for (scale, seed) in [(0.01, 1), (1.0, 7), (100.0, 42)] {
        let option = put(100.0 * scale)?;
        let context = market(0.05, 0.02, 0.2, 100.0 * scale);
        let engine = MonteCarloVanillaEngine::new(
            MonteCarloSettings {
                seed: Some(seed),
                max_active_workers: 1,
                ..Default::default()
            }
            .into(),
        )?;
        let automatic = engine.price_with_greeks(&option, &context, request)?;
        let explicit = kiyosi::numerical_greeks(
            &engine,
            &option,
            &context,
            request,
            NumericalShiftSettings {
                spot_shift: Some(8.0 * scale),
                ..Default::default()
            },
        )?;
        for (greek, normalize, tolerance) in
            [(Greek::Delta, 1.0, 0.02), (Greek::Gamma, scale, 0.004)]
        {
            assert_eq!(automatic.require(greek)?, explicit.require(greek)?);
            assert!(
                (automatic.require(greek)? * normalize - reference.require(greek)?).abs()
                    < tolerance,
                "{scale} {seed} {greek:?}"
            );
        }
    }
    Ok(())
}
