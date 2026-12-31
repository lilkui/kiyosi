use kiyosi::*;

fn dates() -> (Timestamp, Timestamp) {
    (
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
}

fn market(spot: f64, rate: f64, dividend: f64, volatility: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, volatility).unwrap(),
        spot,
        dates().0,
    )
    .unwrap()
}

#[test]
fn analytic_cash_digital_rounds_the_discounted_probability_once() -> Result<()> {
    let (start, end) = dates();
    let unit = f64::from_bits(1);
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 2.0 * unit, start, end)?;
    let rate = -0.7_f64.ln();
    let price = AnalyticDigitalEngine.price(&option, &market(100.0, rate, rate, 0.2))?;
    // The normal probability at -0.1 is about 0.46017, giving 0.64424 units.
    assert_eq!(price.to_bits(), unit.to_bits());
    Ok(())
}

#[test]
fn deterministic_digital_rate_stencils_must_not_cross_the_strike() -> Result<()> {
    let (start, end) = dates();
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.005, 1.0, start, end)?;
    let context = market(100.0, 0.0, 0.0, 0.0);
    let measures = [Greek::Rho, Greek::DividendRho];
    let request = GreeksRequest::new(measures);
    let engine = AnalyticDigitalEngine;
    let default = engine.price_with_greeks(&option, &context, request)?;
    let narrow = engine.price_with_greeks_with_settings(
        &option,
        &context,
        request,
        NumericalShiftSettings {
            rate_shift: 1e-5,
            ..Default::default()
        },
    )?;
    for greek in measures {
        assert_eq!(default.status(greek), GreekStatus::StencilUnavailable);
        assert_eq!(narrow.get(greek), Some(0.0));
    }
    Ok(())
}

#[test]
fn digital_rate_stencils_respect_zero_accumulated_weekend_variance() -> Result<()> {
    let start = Date::new(2025, 1, 4)?.start_of_day();
    let end = start.add_days(1)?;
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, start, end)?;
    let model = BlackScholesMertonParameters::new_with_variance_time_convention(
        0.05,
        0.0,
        0.2,
        VarianceTimeConvention::Business(TradingCalendar::weekdays()),
    )?;
    let context = PricingContext::new(model, 100.0 * (-0.050_05_f64 / 365.0).exp(), start)?;
    let measures = [Greek::Rho, Greek::DividendRho];
    let request = GreeksRequest::new(measures);
    let engine = FiniteDifferenceDigitalEngine::default();
    let default = engine.price_with_greeks(&option, &context, request)?;
    let narrow = engine.price_with_greeks_with_settings(
        &option,
        &context,
        request,
        NumericalShiftSettings {
            rate_shift: 1e-5,
            ..Default::default()
        },
    )?;
    for greek in measures {
        assert_eq!(default.status(greek), GreekStatus::StencilUnavailable);
        assert_eq!(narrow.get(greek), Some(0.0));
    }
    Ok(())
}

#[test]
fn deterministic_digital_time_stencils_stay_on_one_payoff_branch() -> Result<()> {
    use std::time::Duration;

    let time = Date::new(2025, 7, 1)?.start_of_day();
    let end = time.add_days(365)?;
    let option =
        DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, time.add_days(-30)?, end)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.0, 0.0)?,
        100.0 * (-0.05_f64 * 0.999).exp(),
        time,
    )?;
    let request = GreeksRequest::new([Greek::Theta]);
    let price = |time_shift| {
        AnalyticDigitalEngine.price_with_greeks_with_settings(
            &option,
            &context,
            request,
            NumericalShiftSettings {
                time_shift,
                ..Default::default()
            },
        )
    };
    let wide = price(Some(Duration::from_secs(7 * 86_400)))?;
    assert_eq!(wide.status(Greek::Theta), GreekStatus::StencilUnavailable);
    let expected = 0.05 * (-0.05_f64).exp();
    for theta in [
        price(None)?.require(Greek::Theta)?,
        price(Some(Duration::from_secs(3600)))?.require(Greek::Theta)?,
    ] {
        assert!((theta - expected).abs() < 1e-9, "{theta} vs {expected}");
    }
    Ok(())
}

#[test]
fn finite_difference_digitals_resolve_low_volatility_with_carry() -> Result<()> {
    let (start, end) = dates();
    let sigma = 0.001;
    let context = market(110.0, 0.05, 0.15, sigma);
    let surface =
        LocalVolatilitySurface::new(vec![start, end], vec![80.0, 120.0], vec![vec![sigma; 2]; 2])?;
    let local = PricingContext::new(
        LocalVolatilityParameters::new(0.05, 0.15, surface)?,
        110.0,
        start,
    )?;
    let engine = FiniteDifferenceDigitalEngine::default();
    for option in [
        DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, start, end)?,
        DigitalOption::asset_or_nothing(OptionType::Call, 100.0, start, end)?,
    ] {
        let expected = AnalyticDigitalEngine.price(&option, &context)?;
        for market in [&context, &local] {
            let price = engine.price(&option, market)?;
            assert!(
                (price / expected - 1.0).abs() < 0.10,
                "{price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn low_volatility_preserves_nearby_quoted_forward_moneyness() -> Result<()> {
    let (start, end) = dates();
    let risk = RateTermStructure::new(start, vec![end], vec![0.9])?;
    let dividend = RateTermStructure::new(start, vec![end], vec![1.01])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, dividend, 1e-17)?,
        89.108_910_891_089_11,
        start,
    )?;
    let call = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 100.0, start, end)?;
    // BSM reference using the exact binary64 quotes and high-precision arithmetic.
    assert!((AnalyticDigitalEngine.price(&call, &context)? - 28.325_637_390_317_11).abs() < 1e-12);
    Ok(())
}

#[test]
fn deterministic_cash_call_excludes_strike_at_intraday_curve_node() -> Result<()> {
    let start = Date::new(2025, 1, 2)?.start_of_day();
    let expiry = Timestamp::new(start.date(), 2, 39, 0, 0)?;
    let curve = RateTermStructure::new(start, vec![expiry], vec![0.5])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.0, 0.0)?,
        50.0,
        start,
    )?;
    let call = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, expiry)?;

    assert_eq!(
        AnalyticDigitalEngine.price(&call, &context)?,
        0.0,
        "the deterministic expiry spot equals strike, not above it"
    );
    Ok(())
}

#[test]
fn configured_fallback_greeks_preserve_analytic_delta_and_gamma() -> Result<()> {
    let (start, end) = dates();
    let context = market(100.0, 0.0, 0.0, 0.000_05);
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Vega]);
    for direction in [OptionType::Call, OptionType::Put] {
        for (option, weight) in [
            (
                DigitalOption::cash_or_nothing(direction, 100.0, 10.0, start, end)?,
                -5.0,
            ),
            (
                DigitalOption::asset_or_nothing(direction, 100.0, start, end)?,
                50.0,
            ),
        ] {
            let native = AnalyticDigitalEngine.price_with_greeks(&option, &context, request)?;
            assert_eq!(native.status(Greek::Vega), GreekStatus::Available);
            let result = AnalyticDigitalEngine.price_with_greeks_with_settings(
                &option,
                &context,
                request,
                NumericalShiftSettings {
                    volatility_shift: Some(0.000_01),
                    ..Default::default()
                },
            )?;
            assert_eq!(result.price(), native.price());
            for greek in [Greek::Delta, Greek::Gamma] {
                assert_eq!(result.require(greek)?, native.require(greek)?);
            }
            let sign = if direction == OptionType::Call {
                1.0
            } else {
                -1.0
            };
            let expected = sign * weight * (-0.5 * 0.000_025_f64.powi(2)).exp()
                / (2.0 * std::f64::consts::PI).sqrt();
            assert!((result.require(Greek::Vega)? - expected).abs() < 1e-7);
            assert_eq!(result.status(Greek::Rho), GreekStatus::NotRequested);
        }
    }
    Ok(())
}

#[test]
fn digital_fallback_controls_validate_even_for_native_and_terminal_requests() -> Result<()> {
    let (start, end) = dates();
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end)?;
    for at in [start, end] {
        let context = market(110.0, 0.0, 0.0, 0.2).replace(PricingContextChanges {
            valuation_time: Some(at),
            ..Default::default()
        })?;
        for shifts in [
            NumericalShiftSettings {
                spot_shift: Some(0.0),
                ..Default::default()
            },
            NumericalShiftSettings {
                volatility_shift: Some(f64::NAN),
                ..Default::default()
            },
            NumericalShiftSettings {
                rate_shift: -0.1,
                ..Default::default()
            },
            NumericalShiftSettings {
                time_shift: Some(std::time::Duration::from_nanos(1)),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                AnalyticDigitalEngine.price_with_greeks_with_settings(
                    &option,
                    &context,
                    GreeksRequest::new([Greek::Delta]),
                    shifts,
                ),
                Err(Error::InvalidInput(_))
            ));
        }
    }
    Ok(())
}

#[test]
fn cash_and_asset_prices_match_independent_quantlib_values() {
    let (start, end) = dates();
    let context = market(100.0, 0.05, 0.02, 0.2);
    for (direction, cash, asset) in [
        (
            OptionType::Call,
            4.945_810_910_532_236,
            58.685_114_613_476_4,
        ),
        (
            OptionType::Put,
            4.566_483_334_474_903,
            39.334_752_717_199_13,
        ),
    ] {
        let options = [
            (
                DigitalOption::cash_or_nothing(direction, 100.0, 10.0, start, end).unwrap(),
                cash,
            ),
            (
                DigitalOption::asset_or_nothing(direction, 100.0, start, end).unwrap(),
                asset,
            ),
        ];
        for (option, expected) in options {
            assert!(
                (AnalyticDigitalEngine.price(&option, &context).unwrap() - expected).abs() < 1e-12
            );
        }
    }
}

#[test]
fn analytic_delta_gamma_and_completed_greeks_preserve_selections() {
    let (start, end) = dates();
    let context = market(100.0, 0.05, 0.02, 0.2);
    for option in [
        DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end).unwrap(),
        DigitalOption::asset_or_nothing(OptionType::Put, 100.0, start, end).unwrap(),
    ] {
        let full = AnalyticDigitalEngine
            .price_with_greeks(&option, &context, GreeksRequest::all())
            .unwrap();
        for greek in Greek::ALL {
            let selected = AnalyticDigitalEngine
                .price_with_greeks(&option, &context, GreeksRequest::new([greek]))
                .unwrap();
            assert_eq!(
                selected.require(greek).unwrap(),
                full.require(greek).unwrap()
            );
            assert_eq!(selected.values().iter().flatten().count(), 1);
        }
        let numeric = numerical_greeks(
            &AnalyticDigitalEngine,
            &option,
            &context,
            GreeksRequest::all(),
            Default::default(),
        )
        .unwrap();
        for greek in Greek::ALL {
            assert!(
                (numeric.require(greek).unwrap() - full.require(greek).unwrap()).abs() < 1e-4,
                "{greek:?}"
            );
        }
        let sigma = implied_volatility(
            &AnalyticDigitalEngine,
            &option,
            &context,
            full.price(),
            ImpliedVolatilitySettings::new(0.1, 0.22),
        )
        .unwrap();
        assert!((sigma - 0.2).abs() < 1e-7);
    }
}

#[test]
fn expiry_is_strict_and_valuation_life_is_inclusive_to_the_microsecond() {
    let (start, end) = dates();
    for direction in [OptionType::Call, OptionType::Put] {
        for spot in [
            99.0,
            f64::from_bits(100.0_f64.to_bits() - 1),
            100.0,
            f64::from_bits(100.0_f64.to_bits() + 1),
            101.0,
        ] {
            let context = market(spot, 0.05, 0.02, 0.2)
                .replace(PricingContextChanges {
                    valuation_time: Some(end),
                    ..Default::default()
                })
                .unwrap();
            let cash_payout = 7.0;
            for (option, payout) in [
                (
                    DigitalOption::cash_or_nothing(direction, 100.0, cash_payout, start, end)
                        .unwrap(),
                    Some(cash_payout),
                ),
                (
                    DigitalOption::asset_or_nothing(direction, 100.0, start, end).unwrap(),
                    None,
                ),
            ] {
                let pays = if direction == OptionType::Call {
                    spot > 100.0
                } else {
                    spot < 100.0
                };
                let expected = if pays { payout.unwrap_or(spot) } else { 0.0 };
                for result in [
                    AnalyticDigitalEngine
                        .price_with_greeks(&option, &context, GreeksRequest::all())
                        .unwrap(),
                    numerical_greeks(
                        &AnalyticDigitalEngine,
                        &option,
                        &context,
                        GreeksRequest::all(),
                        Default::default(),
                    )
                    .unwrap(),
                ] {
                    assert_eq!(result.price(), expected);
                    assert_eq!(result.get(Greek::Theta), None);
                    assert_eq!(result.require(Greek::Vega).unwrap(), 0.0);
                    if (spot - 100.0).abs() <= 0.01 {
                        assert_eq!(result.get(Greek::Delta), None);
                    } else {
                        let delta = f64::from(pays && payout.is_none());
                        assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-10);
                    }
                }
                assert!(matches!(
                    implied_volatility(
                        &AnalyticDigitalEngine,
                        &option,
                        &context,
                        expected,
                        kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                    )
                    .unwrap_err(),
                    Error::UnsupportedOperation(_)
                ));
                let outside = context
                    .replace(PricingContextChanges {
                        valuation_time: Some(Timestamp::new(end.date(), 0, 0, 0, 1).unwrap()),
                        ..Default::default()
                    })
                    .unwrap();
                assert!(matches!(
                    AnalyticDigitalEngine.price(&option, &outside).unwrap_err(),
                    Error::InvalidInput(_)
                ));
                assert!(matches!(
                    AnalyticDigitalEngine
                        .price_with_greeks(&option, &outside, GreeksRequest::new([]))
                        .unwrap_err(),
                    Error::InvalidInput(_)
                ));
            }
        }
    }
}

#[test]
fn constructors_and_replacements_validate_before_returning_owned_values() {
    let (start, end) = dates();
    let cash = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end).unwrap();
    let asset = DigitalOption::asset_or_nothing(OptionType::Put, 100.0, start, end).unwrap();
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            DigitalOption::cash_or_nothing(OptionType::Call, 100.0, bad, start, end),
            Err(Error::InvalidInput(message)) if message == "payout must be finite and positive"
        ));
        assert!(matches!(
            DigitalOption::asset_or_nothing(OptionType::Call, bad, start, end).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            cash.replace(DigitalOptionChanges {
                payout: Some(bad),
                ..Default::default()
            })
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
        for option in [&cash, &asset] {
            assert!(matches!(
                option
                    .replace(DigitalOptionChanges {
                        strike: Some(bad),
                        ..Default::default()
                    })
                    .unwrap_err(),
                Error::InvalidInput(_)
            ));
        }
    }
    for option in [&cash, &asset] {
        assert_eq!(option.replace(Default::default()).unwrap(), *option);
        assert!(matches!(
            option
                .replace(DigitalOptionChanges {
                    effective_time: Some(end),
                    expiry_time: Some(start),
                    ..Default::default()
                })
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
        let updated = option
            .replace(DigitalOptionChanges {
                option_type: Some(OptionType::Put),
                strike: Some(105.0),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.option_type(), OptionType::Put);
        assert_eq!(updated.strike(), 105.0);
        assert_eq!(updated.payout(), option.payout());
        assert_eq!(option.strike(), 100.0);
        assert_eq!(option.effective_time(), start);
        assert_eq!(option.expiry_time(), end);
    }
    assert_eq!(cash.payout(), Some(10.0));
    assert!(matches!(
        asset
            .replace(DigitalOptionChanges {
                payout: Some(10.0),
                ..Default::default()
            })
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
}

#[test]
fn log_scaled_prices_survive_discount_and_settlement_overflow_and_underflow() {
    let (start, end) = dates();
    for rate in [710.0, 740.0, 750.0, -710.0, -750.0] {
        let amount = if rate > 0.0 { 1e300_f64 } else { 1e-300_f64 };
        let context = market(amount, rate, rate, 0.2);
        let scale = (amount.ln() - rate).exp();
        for (direction, cash_probability, asset_probability) in [
            (
                OptionType::Call,
                0.460_172_162_722_971,
                0.539_827_837_277_029,
            ),
            (
                OptionType::Put,
                0.539_827_837_277_029,
                0.460_172_162_722_971,
            ),
        ] {
            for (option, probability) in [
                (
                    DigitalOption::cash_or_nothing(direction, amount, amount, start, end).unwrap(),
                    cash_probability,
                ),
                (
                    DigitalOption::asset_or_nothing(direction, amount, start, end).unwrap(),
                    asset_probability,
                ),
            ] {
                let actual = AnalyticDigitalEngine.price(&option, &context).unwrap();
                assert!((actual / (scale * probability) - 1.0).abs() < 2e-12);
            }
        }
    }
    for direction in [OptionType::Call, OptionType::Put] {
        let strike = if direction == OptionType::Call {
            1e-304
        } else {
            1e-296
        };
        let context = market(1e-300, -710.0, -710.0, 0.2);
        for option in [
            DigitalOption::cash_or_nothing(direction, strike, 1e-300, start, end).unwrap(),
            DigitalOption::asset_or_nothing(direction, strike, start, end).unwrap(),
        ] {
            let price = AnalyticDigitalEngine.price(&option, &context).unwrap();
            assert!((price / (1e-300_f64.ln() + 710.0).exp() - 1.0).abs() < 1e-12);
        }
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "Exact comparisons select fixed test cases and payoff boundaries."
)]
fn selected_greeks_preserve_finite_results_and_tiny_volatility_gamma() {
    let (start, end) = dates();
    let option =
        DigitalOption::cash_or_nothing(OptionType::Call, 1e-200, 1e100, start, end).unwrap();
    let context = market(1e-200, 0.0, 0.0, 0.2);
    let selected = AnalyticDigitalEngine
        .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Delta]))
        .unwrap();
    assert!(
        (selected.require(Greek::Delta).unwrap() / 1.984_762_737_385_059e300 - 1.0).abs() < 1e-12
    );
    assert_eq!(selected.get(Greek::Gamma), None);
    assert!(matches!(
        AnalyticDigitalEngine
            .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Gamma]))
            .unwrap_err(),
        Error::ComputationFailure(_)
    ));
    for sigma in [1e-200, f64::from_bits(1)] {
        let context = market(100.0, 0.0, 0.0, sigma)
            .replace(PricingContextChanges {
                valuation_time: Some(
                    Timestamp::new(Date::new(2025, 12, 31).unwrap(), 23, 59, 59, 999_999).unwrap(),
                ),
                ..Default::default()
            })
            .unwrap();
        for (option, expected, sign) in [
            (
                DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end).unwrap(),
                5.0,
                -1.0,
            ),
            (
                DigitalOption::asset_or_nothing(OptionType::Call, 100.0, start, end).unwrap(),
                50.0,
                1.0,
            ),
        ] {
            assert_eq!(
                AnalyticDigitalEngine.price(&option, &context).unwrap(),
                expected
            );
            let gamma = AnalyticDigitalEngine.price_with_greeks(
                &option,
                &context,
                GreeksRequest::new([Greek::Gamma]),
            );
            if sigma == 1e-200 {
                let value = gamma.unwrap().require(Greek::Gamma).unwrap();
                assert!(value.is_finite() && value.signum() == sign && value.abs() > 1e200);
            } else {
                assert!(matches!(gamma.unwrap_err(), Error::ComputationFailure(_)));
            }
        }
    }
}

#[test]
fn speed_uses_native_gamma_at_large_price_scales() {
    let (start, end) = dates();
    let context = market(100_000.0, 0.05, 0.02, 0.2);
    for (option, expected) in [
        (
            DigitalOption::cash_or_nothing(OptionType::Call, 100_000.0, 1e8, start, end).unwrap(),
            -4.204_659_661_267_558e-6,
        ),
        (
            DigitalOption::asset_or_nothing(OptionType::Call, 100_000.0, start, end).unwrap(),
            -4.631_047_683_255_255e-9,
        ),
    ] {
        let result = AnalyticDigitalEngine
            .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Speed]))
            .unwrap();
        assert!((result.require(Greek::Speed).unwrap() / expected - 1.0).abs() < 1e-7);
    }
}

#[test]
fn native_gamma_speed_needs_only_a_single_positive_spot_bump() {
    let (start, end) = dates();
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 1.5, 1.0, start, end).unwrap();
    let context = market(1.5, 0.05, 0.02, 0.2);
    let settings = NumericalShiftSettings {
        spot_shift: Some(1.0),
        ..Default::default()
    };
    let result = AnalyticDigitalEngine
        .price_with_greeks(&option, &context, GreeksRequest::new([Greek::Speed]))
        .unwrap();
    assert!(result.require(Greek::Speed).unwrap().is_finite());
    assert_eq!(
        numerical_greeks(
            &AnalyticDigitalEngine,
            &option,
            &context,
            GreeksRequest::new([Greek::Speed]),
            settings
        )
        .unwrap()
        .get(Greek::Speed),
        None
    );
}

#[test]
fn itm_and_otm_native_greeks_match_quantlib() {
    let (start, end) = dates();
    // QuantLib 1.43 AnalyticEuropeanEngine, Actual/365 Fixed, same market as Python.
    for (spot, asset, direction, price, delta, gamma) in [
        (
            80.0,
            false,
            OptionType::Call,
            1.362_879_895_367_026_3,
            0.134_415_526_799_228_02,
            0.007_272_869_269_308_953,
        ),
        (
            80.0,
            false,
            OptionType::Put,
            8.149_414_349_640_113,
            -0.134_415_526_799_228_02,
            -0.007_272_869_269_308_953,
        ),
        (
            80.0,
            true,
            OptionType::Call,
            15.159_555_075_504_228,
            1.533_649_706_436_083_2,
            0.089_530_633_542_993_04,
        ),
        (
            80.0,
            true,
            OptionType::Put,
            63.256_338_789_036_21,
            -0.553_451_033_129_327_8,
            -0.089_530_633_542_993_04,
        ),
        (
            120.0,
            false,
            OptionType::Call,
            7.913_055_660_794_069,
            0.099_584_172_699_923_91,
            -0.004_819_906_257_017_575,
        ),
        (
            120.0,
            false,
            OptionType::Put,
            1.599_238_584_213_070_3,
            -0.099_584_172_699_923_91,
            0.004_819_906_257_017_575,
        ),
        (
            120.0,
            true,
            OptionType::Call,
            103.191_700_247_521_52,
            1.855_772_562_395_251_7,
            -0.039_900_381_511_848_74,
        ),
        (
            120.0,
            true,
            OptionType::Put,
            14.432_140_549_289_11,
            -0.875_573_889_088_496_3,
            0.039_900_381_511_848_74,
        ),
    ] {
        let option = if asset {
            DigitalOption::asset_or_nothing(direction, 100.0, start, end).unwrap()
        } else {
            DigitalOption::cash_or_nothing(direction, 100.0, 10.0, start, end).unwrap()
        };
        let result = AnalyticDigitalEngine
            .price_with_greeks(
                &option,
                &market(spot, 0.05, 0.02, 0.2),
                GreeksRequest::new([Greek::Delta, Greek::Gamma]),
            )
            .unwrap();
        assert!((result.price() - price).abs() < 1e-12);
        assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-12);
        assert!((result.require(Greek::Gamma).unwrap() - gamma).abs() < 1e-12);
    }
}

#[test]
fn asset_delta_retains_independent_high_precision_tail_values() {
    let (start, end) = dates();
    for (direction, log_strike, expected) in [
        (OptionType::Call, 8.0_f64, 8.923_870_780_328_184e-38),
        (OptionType::Put, -8.0_f64, -2.963_856_503_069_675_6e-41),
    ] {
        for rate in [-710.0_f64, -700.0] {
            for spot in [1.0, 1e-200] {
                let option =
                    DigitalOption::asset_or_nothing(direction, spot * log_strike.exp(), start, end)
                        .unwrap();
                let result = AnalyticDigitalEngine
                    .price_with_greeks(
                        &option,
                        &market(spot, rate, rate, 0.2),
                        GreeksRequest::new([Greek::Delta]),
                    )
                    .unwrap();
                assert!(
                    (result.require(Greek::Delta).unwrap() / (expected * (-rate - 710.0).exp())
                        - 1.0)
                        .abs()
                        < 1e-10
                );
            }
        }
    }
}

#[test]
fn digital_analysis_preserves_settings_solver_and_curve_horizon_failures() {
    let (start, end) = dates();
    let context = market(100.0, 0.05, 0.02, 0.2);
    for option in [
        DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0, start, end).unwrap(),
        DigitalOption::asset_or_nothing(OptionType::Put, 100.0, start, end).unwrap(),
    ] {
        let quote = AnalyticDigitalEngine.price(&option, &context).unwrap();
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            for settings in [
                NumericalShiftSettings {
                    spot_shift: Some(bad),
                    ..Default::default()
                },
                NumericalShiftSettings {
                    volatility_shift: Some(bad),
                    ..Default::default()
                },
                NumericalShiftSettings {
                    rate_shift: bad,
                    ..Default::default()
                },
            ] {
                assert!(matches!(
                    kiyosi::numerical_greeks(
                        &AnalyticDigitalEngine,
                        &option,
                        &context,
                        GreeksRequest::all(),
                        settings
                    )
                    .unwrap_err(),
                    Error::InvalidInput(_)
                ));
            }
        }
        for quote in [-1.0, 1000.0] {
            assert!(matches!(
                implied_volatility(
                    &AnalyticDigitalEngine,
                    &option,
                    &context,
                    quote,
                    kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                )
                .unwrap_err(),
                Error::RootNotBracketed(_)
            ));
        }
        assert!(matches!(
            implied_volatility(
                &AnalyticDigitalEngine,
                &option,
                &context,
                f64::NAN,
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            )
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
        let curve = RateTermStructure::new(
            start,
            vec![Date::new(2025, 6, 1).unwrap().start_of_day()],
            vec![0.99],
        )
        .unwrap();
        let short = context
            .replace(PricingContextChanges {
                model_parameters: Some(
                    context
                        .model_parameters()
                        .as_bsm()
                        .unwrap()
                        .replace(BlackScholesMertonParameterChanges {
                            dividend_yield: Some(curve.into()),
                            ..Default::default()
                        })
                        .unwrap()
                        .into(),
                ),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            AnalyticDigitalEngine.price(&option, &short).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            implied_volatility(
                &AnalyticDigitalEngine,
                &option,
                &short,
                quote,
                kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
            )
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert_eq!(
            context.model_parameters().as_bsm().unwrap().volatility(),
            0.2
        );
        assert_eq!(
            AnalyticDigitalEngine.price(&option, &context).unwrap(),
            quote
        );
    }
}

#[test]
fn automatic_time_greeks_do_not_sample_the_expiry_jump() -> Result<()> {
    let (start, _) = dates();
    let end = start.add_micros(1)?;
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, start, end)?;
    let context = market(100.0, 0.0, 0.0, 0.2);
    let measures = [Greek::Theta, Greek::Charm, Greek::Color];
    let result =
        AnalyticDigitalEngine.price_with_greeks(&option, &context, GreeksRequest::new(measures))?;
    for greek in measures {
        assert_eq!(result.status(greek), GreekStatus::StencilUnavailable);
    }
    Ok(())
}

#[test]
fn expiry_reaching_time_stencils_require_smooth_terminal_spot_samples() -> Result<()> {
    let (start, end) = dates();
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 1.0, 10.0, start, end)?;
    let valuation = end.add_days(-1)?;
    let before = end.add_days(-2)?;
    let context = market(1.0, 0.05, 0.02, 0.2).replace(PricingContextChanges {
        valuation_time: Some(valuation),
        ..Default::default()
    })?;
    let request = GreeksRequest::new([Greek::Theta, Greek::Charm, Greek::Color]);
    let h = 0.015_625;
    let shifts = NumericalShiftSettings {
        spot_shift: Some(h),
        time_shift: Some(std::time::Duration::from_secs(86_400)),
        ..Default::default()
    };
    let years = before.years_until(end);
    let width = 0.2 * years.sqrt();
    let early_price = |spot: f64| {
        let d2 = (spot.ln() + (0.05 - 0.02) * years) / width - width / 2.0;
        5.0 * (-0.05 * years).exp() * libm::erfc(-d2 / std::f64::consts::SQRT_2)
    };
    let engine = AnalyticDigitalEngine;
    let evaluate = |context: &PricingContext| {
        Ok::<_, Error>([
            engine.price_with_greeks_with_settings(&option, context, request, shifts)?,
            numerical_greeks(&engine, &option, context, request, shifts)?,
        ])
    };
    for result in evaluate(&context)? {
        for greek in [Greek::Charm, Greek::Color] {
            assert_eq!(result.status(greek), GreekStatus::StencilUnavailable);
        }
        assert!((result.require(Greek::Theta)? + early_price(1.0) / years).abs() < 1e-10);
    }
    let spot = 0.968_75;
    let smooth = context.replace(PricingContextChanges {
        spot_price: Some(spot),
        ..Default::default()
    })?;
    // All three terminal prices are zero. Both time legs use scalar spot differences.
    let [up, center, down] = [spot + h, spot, spot - h].map(early_price);
    let charm = -(up - down) / (2.0 * h * years);
    let color = -(up - 2.0 * center + down) / (h * h * years);
    for result in evaluate(&smooth)? {
        assert!((result.require(Greek::Charm)? - charm).abs() < 1e-8);
        assert!((result.require(Greek::Color)? - color).abs() < 1e-7);
    }
    Ok(())
}

#[test]
fn tiny_positive_volatility_preserves_exact_quoted_moneyness() -> Result<()> {
    let (start, end) = dates();
    let quote = |factor| RateTermStructure::new(start, vec![end], vec![factor]);
    let model = BlackScholesMertonParameters::new(quote(95.0 / 128.0)?, quote(0.75)?, 1e-19)?;
    let context = PricingContext::new(model.clone(), 95.0, start)?;
    let digital = DigitalOption::cash_or_nothing(OptionType::Call, 96.0, 100.0, start, end)?;
    let expected = 50.0 * 95.0 / 128.0;
    let result = AnalyticDigitalEngine.price_with_greeks(
        &digital,
        &context,
        GreeksRequest::new([Greek::Delta]),
    )?;
    assert!((result.price() - expected).abs() < 1e-12);
    let expected_delta = expected * 2.0 / (95.0e-19 * (2.0 * std::f64::consts::PI).sqrt());
    assert!((result.require(Greek::Delta)? / expected_delta - 1.0).abs() < 1e-12);
    let deterministic = PricingContext::new(
        model.replace(BlackScholesMertonParameterChanges {
            volatility: Some(0.0),
            ..Default::default()
        })?,
        95.0,
        start,
    )?;
    let vanilla = EuropeanOption::new(OptionType::Call, 96.0, start, end)?;
    assert_eq!(
        AnalyticEuropeanEngine
            .price(&vanilla, &deterministic)?
            .to_bits(),
        0
    );
    Ok(())
}

#[test]
fn automatic_grid_resolves_a_short_dated_digital() -> Result<()> {
    let (start, _) = dates();
    let end = start.add_micros(3_600_000_000)?;
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.2, 1.0, start, end)?;
    let context = market(100.0, 0.03, 0.01, 0.08);
    let expected = AnalyticDigitalEngine.price(&option, &context)?;
    let actual = FiniteDifferenceDigitalEngine::default().price(&option, &context)?;
    assert!((actual - expected).abs() < 1e-5, "{actual} vs {expected}");
    Ok(())
}

#[test]
fn narrow_digital_transition_preserves_tail_prices_in_scalar_and_saved_quotes() -> Result<()> {
    use kiyosi::engines::FiniteDifferenceEngine;

    let (start, _) = dates();
    let end = start.add_micros(1)?;
    let strike = 100.000_000_000_1;
    let engine = FiniteDifferenceDigitalEngine::default();
    let context = market(100.0, 0.0, 0.0, 1e-6);
    let range = 100.0..=100.000_000_000_2;
    let width = 1e-6 * start.years_until(end).sqrt();
    let d2 = -((strike - 100.0_f64) / 100.0).ln_1p() / width - width / 2.0;
    let probability = 0.5 * libm::erfc(-d2 * std::f64::consts::FRAC_1_SQRT_2);
    for (option, expected) in [
        (
            DigitalOption::cash_or_nothing(OptionType::Call, strike, 10.0, start, end)?,
            10.0 * probability,
        ),
        (
            DigitalOption::asset_or_nothing(OptionType::Call, strike, start, end)?,
            50.0 * libm::erfc(-(d2 + width) * std::f64::consts::FRAC_1_SQRT_2),
        ),
    ] {
        let saved = engine.solve(&option, &context, range.clone())?;
        for actual in [engine.price(&option, &context)?, saved.price(100.0)?] {
            assert!((actual - expected).abs() < 1e-10, "{actual} vs {expected}");
        }
    }
    Ok(())
}

#[test]
fn automatic_digital_vega_stays_stable_across_cell_width() -> Result<()> {
    let (start, end) = dates();
    let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 1.0, start, end)?;
    let context = market(100.2, 0.0, 0.0, 0.005);
    let request = GreeksRequest::new([Greek::Vega]);
    let shifts = NumericalShiftSettings {
        volatility_shift: Some(1e-5),
        ..Default::default()
    };
    let expected = AnalyticDigitalEngine
        .price_with_greeks_with_settings(&option, &context, request, shifts)?
        .require(Greek::Vega)?;
    let actual = FiniteDifferenceDigitalEngine::default()
        .price_with_greeks_with_settings(&option, &context, request, shifts)?
        .require(Greek::Vega)?;
    assert!(
        (actual / expected - 1.0).abs() < 1e-3,
        "{actual} vs {expected}"
    );
    Ok(())
}
