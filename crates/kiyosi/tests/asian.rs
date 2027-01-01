use kiyosi::engines::{MonteCarloGridSettings, MonteCarloSettings};
use kiyosi::*;

fn dates() -> (Timestamp, Timestamp) {
    (
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
}
fn market(at: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.2).unwrap(),
        100.0,
        at,
    )
    .unwrap()
}

#[test]
fn arithmetic_asian_prices_when_raw_moments_overflow() -> Result<()> {
    let (start, expiry) = dates();
    // References combine independently evaluated 100-digit moments
    // with the normal CDF of the fitted lognormal distribution.
    for (spot, strike, rate, volatility, expected) in [
        (1e-155, 0.06162, 360.0, 0.2, 2.207_743_379_674_291e-159),
        (1e-155, 0.06162, 360.0, 0.001, 1.071_963_094_225_523e-161),
        (100.0, 100.0, 400.0, 1e-6, 0.25),
        (100.0, 100.0, 400.0, 0.001, 0.25),
        (100.0, 100.0, 720.0, 0.2, 100.0 / 720.0),
        (100.0, 100.0, 1e250, 0.2, 1e-248),
        (100.0, 100.0, 0.0, 30.0, 100.0),
    ] {
        let option = ArithmeticAveragePriceOption::new(
            OptionType::Call,
            strike,
            start,
            start,
            expiry,
            None,
        )?;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, volatility)?,
            spot,
            start,
        )?;
        let price = TurnbullWakemanArithmeticAveragePriceEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-9,
            "spot {spot}, rate {rate}, volatility {volatility}: {price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn arithmetic_asian_discounts_forward_start_carry_before_rounding() -> Result<()> {
    let (start, expiry) = dates();
    let averaging_start = expiry.add_micros(-1)?;
    let option = ArithmeticAveragePriceOption::new(
        OptionType::Call,
        100.0,
        start,
        averaging_start,
        expiry,
        None,
    )?;
    let rate = 1e15;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    // Discounted expected average, with the discounted strike below rounding precision.
    let carry_over_window = rate / 31_536_000_000_000.0;
    let expected = -100.0 * (-carry_over_window).exp_m1() / carry_over_window;
    let price = TurnbullWakemanArithmeticAveragePriceEngine.price(&option, &context)?;
    assert!((price - expected).abs() < 1e-12, "{price} vs {expected}");
    Ok(())
}

#[test]
fn accrued_arithmetic_call_preserves_surplus_for_equivalent_curves() -> Result<()> {
    let (start, _) = dates();
    let valuation = start.add_days(270)?;
    let expiry = start.add_days(360)?;
    let option = ArithmeticAveragePriceOption::new(
        OptionType::Call,
        3_377_699_720_527_872.5,
        start,
        start,
        expiry,
        Some(4_503_599_627_370_497.0),
    )?;
    let dated = RateTermStructure::new(valuation, vec![expiry], vec![1.0])?;
    for curve in [RateTermStructure::flat(0.0, None)?, dated] {
        let model = BlackScholesMertonParameters::new(curve, 0.0, 0.2)?;
        let context = PricingContext::new(model, 1.0, valuation)?;
        // Three quarters of the realized average exceed the strike by 0.25.
        // The remaining quarter contributes another 0.25 at zero carry.
        for price in [
            TurnbullWakemanArithmeticAveragePriceEngine.price(&option, &context)?,
            MonteCarloAsianEngine::default().price(&option, &context)?,
        ] {
            assert!((price - 0.5).abs() < 1e-14, "price {price}");
        }
    }
    Ok(())
}

#[test]
fn accrued_arithmetic_put_preserves_remaining_strike() -> Result<()> {
    let (start, _) = dates();
    let valuation = start.add_days(1)?;
    let expiry = start.add_days(6)?;
    let strike = 750_599_937_895_082.0 + 0.875;
    let option = ArithmeticAveragePriceOption::new(
        OptionType::Put,
        strike,
        start,
        start,
        expiry,
        Some(4_503_599_627_370_497.0),
    )?;
    let analytic = TurnbullWakemanArithmeticAveragePriceEngine;
    let simulation = MonteCarloAsianEngine::new(
        MonteCarloSettings {
            seed: Some(42),
            path_count: 4096,
            ..Default::default()
        }
        .into(),
    )?;
    // Exactly one sixth of the realized average leaves a strike of 1/24.
    let expected = 1.0 / 24.0 - 0.001 * (5.0 / 6.0);
    for volatility in [0.0, 0.2] {
        let model = BlackScholesMertonParameters::new(0.0, 0.0, volatility)?;
        let context = PricingContext::new(model, 0.001, valuation)?;
        let estimate = simulation.price_with_statistics(&option, &context)?;
        assert!((analytic.price(&option, &context)? - expected).abs() < 1e-14);
        let sampling_error = estimate.standard_error().unwrap_or(0.0);
        assert!((estimate.price() - expected).abs() < 6.0 * sampling_error + 1e-14);
        assert!(
            (simulation.price_strikes(&option, &context, &[strike])?[0] - estimate.price()).abs()
                < 1e-14
        );
    }
    Ok(())
}

#[test]
fn continuous_asian_prices_match_existing_independent_references() {
    let (start, end) = dates();
    let geometric =
        GeometricAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None).unwrap();
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None)
            .unwrap();
    assert!(
        (AnalyticGeometricAveragePriceEngine
            .price(&geometric, &market(start))
            .unwrap()
            - 5.035_867_546_515_384)
            .abs()
            < 1e-12
    );
    assert!(
        (TurnbullWakemanArithmeticAveragePriceEngine
            .price(&arithmetic, &market(start))
            .unwrap()
            - 5.246_501_860_362_777)
            .abs()
            < 1e-12
    );
}

#[test]
fn deterministic_asians_preserve_carry_below_a_spot_ulp() -> Result<()> {
    let (start, _) = dates();
    let spot = 1e12;
    let simulation = MonteCarloAsianEngine::default();
    for (direction, rate) in [(OptionType::Call, 0.005_f64), (OptionType::Put, -0.005)] {
        for elapsed in [0, 1] {
            let valuation = start.add_micros(elapsed)?;
            let end = valuation.add_micros(1)?;
            let realized = (elapsed > 0).then_some(spot);
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(rate, 0.0, 0.0)?,
                spot,
                valuation,
            )?;
            let arithmetic =
                ArithmeticAveragePriceOption::new(direction, spot, start, start, end, realized)?;
            let geometric =
                GeometricAveragePriceOption::new(direction, spot, start, start, end, realized)?;
            // At this tenor the quadratic drift terms are below the test tolerance.
            let weight = if elapsed == 0 { 1.0 } else { 0.5 };
            let expected = spot * (0.5 * rate.abs() * valuation.years_until(end)) * weight;
            for price in [
                TurnbullWakemanArithmeticAveragePriceEngine.price(&arithmetic, &context)?,
                AnalyticGeometricAveragePriceEngine.price(&geometric, &context)?,
                simulation.price(&arithmetic, &context)?,
                simulation.price(&geometric, &context)?,
                simulation.price_strikes(&arithmetic, &context, &[spot])?[0],
            ] {
                assert!((price - expected).abs() < 1e-16, "{price} vs {expected}");
            }
        }
    }
    Ok(())
}

#[test]
fn positive_volatility_arithmetic_asian_parity_preserves_small_carry() -> Result<()> {
    let (start, _) = dates();
    let end = start.add_micros(1)?;
    let spot = 1e12;
    let call = ArithmeticAveragePriceOption::new(OptionType::Call, spot, start, start, end, None)?;
    let put = ArithmeticAveragePriceOption::new(OptionType::Put, spot, start, start, end, None)?;
    let engine = TurnbullWakemanArithmeticAveragePriceEngine;
    for rate in [-0.005, 0.005] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 1e-9)?,
            spot,
            start,
        )?;
        // Higher-order carry and discount terms are below the tolerance at this tenor.
        let expected = spot * rate * start.years_until(end) / 2.0;
        let actual = engine.price(&call, &context)? - engine.price(&put, &context)?;
        assert!((actual - expected).abs() < 1e-16, "{actual} vs {expected}");
    }
    Ok(())
}

#[test]
fn deterministic_asian_discounts_an_overflowing_average() -> Result<()> {
    let (start, end) = dates();
    let arithmetic_market = PricingContext::new(
        BlackScholesMertonParameters::new(720.0, 0.0, 0.0)?,
        100.0,
        start,
    )?;
    let geometric_market = PricingContext::new(
        BlackScholesMertonParameters::new(720.0, -880.0, 0.0)?,
        100.0,
        start,
    )?;
    let simulation = MonteCarloAsianEngine::default();
    for direction in [OptionType::Call, OptionType::Put] {
        let arithmetic =
            ArithmeticAveragePriceOption::new(direction, 100.0, start, start, end, None)?;
        let geometric =
            GeometricAveragePriceOption::new(direction, 100.0, start, start, end, None)?;
        // The strike's discounted value is negligible at this rate.
        for (price, expected) in [
            (
                TurnbullWakemanArithmeticAveragePriceEngine
                    .price(&arithmetic, &arithmetic_market)?,
                100.0 / 720.0,
            ),
            (
                simulation.price(&arithmetic, &arithmetic_market)?,
                100.0 / 720.0,
            ),
            (
                AnalyticGeometricAveragePriceEngine.price(&geometric, &geometric_market)?,
                100.0 * 80.0_f64.exp(),
            ),
            (
                simulation.price(&geometric, &geometric_market)?,
                100.0 * 80.0_f64.exp(),
            ),
        ] {
            if direction == OptionType::Call {
                assert!(
                    (price / expected - 1.0).abs() < 1e-12,
                    "{price} vs {expected}"
                );
            } else {
                assert_eq!(price, 0.0);
            }
        }
    }
    Ok(())
}

#[test]
fn deterministic_asian_preserves_subnormal_intrinsic_value() -> Result<()> {
    let (start, end) = dates();
    let spot = f64::from_bits(f64::MIN_POSITIVE.to_bits() - 1);
    let strike = f64::from_bits(spot.to_bits() - 1);
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        spot,
        start,
    )?;
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, strike, start, start, end, None)?;
    let geometric =
        GeometricAveragePriceOption::new(OptionType::Call, strike, start, start, end, None)?;
    for price in [
        TurnbullWakemanArithmeticAveragePriceEngine.price(&arithmetic, &context)?,
        AnalyticGeometricAveragePriceEngine.price(&geometric, &context)?,
    ] {
        assert_eq!(price.to_bits(), 1);
    }
    Ok(())
}

#[test]
fn deterministic_asian_discounts_subnormal_growth_before_rounding() -> Result<()> {
    let (start, end) = dates();
    let spot = f64::from_bits(1);
    let rate = -750.0_f64;
    let dividend = -750.01;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, 0.0)?,
        spot,
        start,
    )?;
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, spot, start, start, end, None)?;
    let geometric =
        GeometricAveragePriceOption::new(OptionType::Call, spot, start, start, end, None)?;
    let simulation = MonteCarloAsianEngine::default();
    let carry = rate - dividend;
    let discounted_spot = (spot.ln() - rate).exp();
    // The one-year average multipliers are expm1(carry) / carry and exp(carry / 2).
    let arithmetic_price = discounted_spot * (carry.exp_m1() / carry - 1.0);
    let geometric_price = discounted_spot * (0.5 * carry).exp_m1();
    let batch = simulation.price_strikes(&arithmetic, &context, &[spot + spot, spot, spot])?;
    assert_eq!(batch[0], 0.0);
    for (price, expected) in [
        (
            TurnbullWakemanArithmeticAveragePriceEngine.price(&arithmetic, &context)?,
            arithmetic_price,
        ),
        (simulation.price(&arithmetic, &context)?, arithmetic_price),
        (batch[1], arithmetic_price),
        (batch[2], arithmetic_price),
        (
            AnalyticGeometricAveragePriceEngine.price(&geometric, &context)?,
            geometric_price,
        ),
        (simulation.price(&geometric, &context)?, geometric_price),
    ] {
        assert!((price - expected).abs() < 1e-12, "{price} vs {expected}");
    }
    Ok(())
}

#[test]
fn arithmetic_asian_preserves_one_microsecond_of_history() -> Result<()> {
    let (start, _) = dates();
    let at = start.add_micros(1)?;
    let simulation = MonteCarloAsianEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 16,
            seed: Some(42),
            ..Default::default()
        },
        step_count: 4,
    })?;
    for years in [10, 300] {
        let end = start.add_days(365 * i64::from(years))?;
        let option = ArithmeticAveragePriceOption::new(
            OptionType::Call,
            100.0,
            start,
            start,
            end,
            Some(1e16),
        )?;
        let expected = (1e16 - 100.0) * 1e-6 / (365.0 * 86400.0 * f64::from(years));
        for volatility in [0.0, 1e-20] {
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, volatility)?,
                100.0,
                at,
            )?;
            for price in [
                TurnbullWakemanArithmeticAveragePriceEngine.price(&option, &context)?,
                simulation.price(&option, &context)?,
            ] {
                assert!(
                    (price - expected).abs() < 1e-12,
                    "{years} years: {price} vs {expected}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn geometric_average_preserves_moneyness_in_the_last_microsecond() -> Result<()> {
    let (start, _) = dates();
    let end = start.add_days(20 * 365)?;
    let valuation = end.add_micros(-1)?;
    let realized = libm::nextafter(100.0, 0.0);
    let weight = valuation.years_until(end) / start.years_until(end);
    let expected = 100.0
        * (weight * 0.1_f64.ln_1p() + (1.0 - weight) * ((realized - 100.0) / 100.0).ln_1p())
            .exp_m1();
    let option = GeometricAveragePriceOption::new(
        OptionType::Call,
        100.0,
        start,
        start,
        end,
        Some(realized),
    )?;
    for volatility in [0.0, 0.2] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, volatility)?,
            110.0,
            valuation,
        )?;
        let price = AnalyticGeometricAveragePriceEngine.price(&option, &context)?;
        assert!(
            (price / expected - 1.0).abs() < 1e-12,
            "{price} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn geometric_microsecond_window_preserves_carry() -> Result<()> {
    let (start, end) = dates();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?,
        100.0,
        start,
    )?;
    for (expiry, expected) in [
        (end, 9.227_005_508_153_953),
        (start.add_days(3650)?, 30.166_761_281_088_156),
    ] {
        let option = GeometricAveragePriceOption::new(
            OptionType::Call,
            100.0,
            start,
            expiry.add_micros(-1)?,
            expiry,
            None,
        )?;
        let price = AnalyticGeometricAveragePriceEngine.price(&option, &context)?;
        assert!((price - expected).abs() < 1e-12, "{price} vs {expected}");
    }
    Ok(())
}

macro_rules! contract_tests {
    ($module:ident, $option:ident, $engine:ident, $refreshed_price:expr) => {
        mod $module {
            use super::*;
            #[test]
            fn realized_average_replacement_is_atomic_and_preserves_omitted_fields() -> Result<()> {
                let start = Date::new(2025, 1, 2)?.start_of_day();
                let at = start.add_days(4)?;
                let end = start.add_days(10)?;
                let original =
                    $option::new(OptionType::Call, 100.0, start, start, end, Some(100.0))?;
                let market = PricingContext::new(
                    BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
                    100.0,
                    at,
                )?;
                let later = market.replace(PricingContextChanges {
                    valuation_time: Some(at.add_days(1)?),
                    ..Default::default()
                })?;
                let refreshed = original.replace(AveragePriceOptionChanges {
                    realized_average: Some(Some(104.0)),
                    ..Default::default()
                })?;
                assert_eq!(refreshed.realized_average(), Some(104.0));
                assert!(($engine.price(&refreshed, &later)? - $refreshed_price).abs() < 1e-12);
                let moved = refreshed.replace(AveragePriceOptionChanges {
                    averaging_start_time: Some(start.add_days(1)?),
                    ..Default::default()
                })?;
                assert_eq!(moved.realized_average(), Some(104.0));
                let combined = original.replace(AveragePriceOptionChanges {
                    strike: Some(101.0),
                    realized_average: Some(Some(105.0)),
                    ..Default::default()
                })?;
                assert_eq!(combined.strike(), 101.0);
                assert_eq!(combined.realized_average(), Some(105.0));
                assert!(matches!(
                    original.replace(AveragePriceOptionChanges {
                        strike: Some(101.0),
                        realized_average: Some(Some(-1.0)),
                        ..Default::default()
                    }),
                    Err(Error::InvalidInput(_))
                ));
                assert_eq!(original.realized_average(), Some(100.0));
                assert_eq!(original.strike(), 100.0);
                assert_eq!($engine.price(&original, &market)?, 0.0);
                Ok(())
            }
            #[test]
            fn construction_replacement_and_validation() {
                let (start, end) = dates();
                for strike in [0.0, -1.0, f64::NAN, f64::INFINITY] {
                    assert!(matches!(
                        $option::new(OptionType::Call, strike, start, start, end, None)
                            .unwrap_err(),
                        Error::InvalidInput(_)
                    ));
                }
                for (strike, average) in [(0.0, -1.0), (100.0, -1.0), (100.0, 0.0)] {
                    assert!(matches!(
                        $option::new(OptionType::Call, strike, end, start, start, average)
                            .unwrap_err(),
                        Error::InvalidInput(_)
                    ));
                }
                for average in [-1.0, f64::NAN, f64::INFINITY] {
                    assert!(matches!(
                        $option::new(OptionType::Call, 100.0, start, start, end, average)
                            .unwrap_err(),
                        Error::InvalidInput(_)
                    ));
                }
                assert!(matches!(
                    $option::new(
                        OptionType::Call,
                        100.0,
                        start,
                        Date::new(2026, 1, 2).unwrap().start_of_day(),
                        end,
                        None
                    )
                    .unwrap_err(),
                    Error::InvalidInput(_)
                ));
                let original =
                    $option::new(OptionType::Put, 100.0, start, start, end, None).unwrap();
                let updated = original
                    .replace(AveragePriceOptionChanges {
                        realized_average: Some(Some(110.0)),
                        ..Default::default()
                    })
                    .unwrap();
                assert_eq!(updated.option_type(), OptionType::Put);
                assert_eq!(updated.strike(), 100.0);
                assert_eq!(updated.effective_time(), start);
                assert_eq!(updated.averaging_start_time(), start);
                assert_eq!(updated.expiry_time(), end);
                assert_eq!(updated.realized_average(), Some(110.0));
                assert_eq!(
                    updated
                        .replace(AveragePriceOptionChanges {
                            realized_average: Some(None),
                            ..Default::default()
                        })
                        .unwrap(),
                    original
                );
                for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY] {
                    assert!(matches!(
                        updated.replace(AveragePriceOptionChanges {
                            realized_average: Some(Some(invalid)),
                            ..Default::default()
                        }),
                        Err(Error::InvalidInput(_))
                    ));
                }
                assert_eq!(updated.realized_average(), Some(110.0));
                assert_eq!(original.realized_average(), None);
            }
            #[test]
            fn history_life_single_fixing_and_expiry_boundaries() {
                let (start, end) = dates();
                let averaging = Date::new(2025, 2, 1).unwrap().start_of_day();
                let original =
                    $option::new(OptionType::Call, 100.0, start, averaging, end, None).unwrap();
                let seasoned = original
                    .replace(AveragePriceOptionChanges {
                        realized_average: Some(Some(110.0)),
                        ..Default::default()
                    })
                    .unwrap();
                for at in [start, averaging] {
                    assert!($engine.price(&original, &market(at)).is_ok());
                    assert!(matches!(
                        $engine.price(&seasoned, &market(at)).unwrap_err(),
                        Error::InvalidInput(_)
                    ));
                }
                for at in [Date::new(2025, 6, 1).unwrap().start_of_day(), end] {
                    assert!($engine.price(&seasoned, &market(at)).unwrap() > 0.0);
                    assert!(matches!(
                        $engine.price(&original, &market(at)).unwrap_err(),
                        Error::MissingHistory(_)
                    ));
                }
                for at in [
                    Date::new(2024, 12, 31).unwrap().start_of_day(),
                    Date::new(2026, 1, 2).unwrap().start_of_day(),
                ] {
                    assert!(matches!(
                        $engine.price(&seasoned, &market(at)).unwrap_err(),
                        Error::InvalidInput(_)
                    ));
                }
                let after = market(end)
                    .replace(PricingContextChanges {
                        valuation_time: Some(Timestamp::new(end.date(), 0, 0, 0, 1).unwrap()),
                        ..Default::default()
                    })
                    .unwrap();
                assert!(matches!(
                    $engine.price(&seasoned, &after).unwrap_err(),
                    Error::InvalidInput(_)
                ));
                assert_eq!($engine.price(&seasoned, &market(end)).unwrap(), 10.0);
                let settled = $engine
                    .price_with_greeks(&seasoned, &market(end), GreeksRequest::all())
                    .unwrap();
                assert_eq!(settled.get(Greek::Theta), None);
                for greek in [Greek::Delta, Greek::Gamma, Greek::Vega, Greek::Rho] {
                    assert_eq!(settled.require(greek).unwrap(), 0.0);
                }
                assert!(matches!(
                    implied_volatility(
                        &$engine,
                        &seasoned,
                        &market(end),
                        10.0,
                        kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                    )
                    .unwrap_err(),
                    Error::UnsupportedOperation(_)
                ));
                for direction in [OptionType::Call, OptionType::Put] {
                    let single = $option::new(direction, 100.0, start, end, end, None).unwrap();
                    let vanilla = EuropeanOption::new(direction, 100.0, start, end).unwrap();
                    for at in [start, Date::new(2025, 12, 31).unwrap().start_of_day(), end] {
                        assert_eq!(
                            $engine.price(&single, &market(at)).unwrap(),
                            AnalyticEuropeanEngine.price(&vanilla, &market(at)).unwrap()
                        );
                    }
                    assert!(matches!(
                        $engine.price(
                            &single
                                .replace(AveragePriceOptionChanges {
                                    realized_average: Some(Some(110.0)),
                                    ..Default::default()
                                })
                                .unwrap(),
                            &market(end)
                        ),
                        Err(Error::InvalidInput(_))
                    ));
                }
            }
            #[test]
            fn greeks_solver_selection_errors_and_history_stencils() {
                let (start, end) = dates();
                let option =
                    $option::new(OptionType::Call, 100.0, start, start, end, None).unwrap();
                let context = market(start);
                let full = $engine
                    .price_with_greeks(&option, &context, GreeksRequest::all())
                    .unwrap();
                assert!(full.require(Greek::Delta).unwrap() > 0.0);
                assert!(full.require(Greek::Vega).unwrap() > 0.0);
                for g in [Greek::Theta, Greek::Charm, Greek::Color] {
                    assert_eq!(full.get(g), None);
                }
                let scalar = numerical_greeks(
                    &$engine,
                    &option,
                    &context,
                    GreeksRequest::all(),
                    Default::default(),
                )
                .unwrap();
                assert_eq!(full, scalar);
                for greek in Greek::ALL {
                    let selected = $engine
                        .price_with_greeks(&option, &context, GreeksRequest::new([greek, greek]))
                        .unwrap();
                    assert_eq!(selected.get(greek), full.get(greek));
                    assert!(
                        Greek::ALL
                            .into_iter()
                            .filter(|g| *g != greek)
                            .all(|g| selected.get(g).is_none())
                    );
                }
                assert!(
                    (implied_volatility(
                        &$engine,
                        &option,
                        &context,
                        full.price(),
                        kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                    )
                    .unwrap()
                        - 0.2)
                        .abs()
                        < 1e-7
                );

                assert!(matches!(
                    kiyosi::numerical_greeks(
                        &$engine,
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
                assert!(matches!(
                    implied_volatility(
                        &$engine,
                        &option,
                        &context,
                        -1.0,
                        kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
                    )
                    .unwrap_err(),
                    Error::RootNotBracketed(_)
                ));
                let seasoned = option
                    .replace(AveragePriceOptionChanges {
                        realized_average: Some(Some(100.0)),
                        ..Default::default()
                    })
                    .unwrap();
                let middle = market(Date::new(2025, 7, 1).unwrap().start_of_day());
                let result = $engine
                    .price_with_greeks(&seasoned, &middle, GreeksRequest::all())
                    .unwrap();
                assert!(result.values().iter().all(Option::is_some));
                assert_eq!(option.realized_average(), None);
                assert_eq!(
                    context.model_parameters().as_bsm().unwrap().volatility(),
                    0.2
                );
            }
        }
    };
}
contract_tests!(
    geometric,
    GeometricAveragePriceOption,
    AnalyticGeometricAveragePriceEngine,
    (104.0_f64 * 100.0).sqrt() - 100.0
);
contract_tests!(
    arithmetic,
    ArithmeticAveragePriceOption,
    TurnbullWakemanArithmeticAveragePriceEngine,
    2.0
);

#[test]
fn seasoned_and_forward_geometric_prices_match_independent_regressions() {
    let (start, end) = dates();
    let context = market(Date::new(2025, 7, 1).unwrap().start_of_day())
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(0.05, 0.02, 0.2)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    for (averaging, realized, expected) in [
        (start, 80.0, 0.005_141_652_127_146_822),
        (start, 120.0, 9.472_410_353_379_193),
        (
            Date::new(2025, 10, 1).unwrap().start_of_day(),
            0.0,
            5.064_920_706_779_442,
        ),
    ] {
        let option = GeometricAveragePriceOption::new(
            OptionType::Call,
            100.0,
            start,
            averaging,
            end,
            (realized != 0.0).then_some(realized),
        )
        .unwrap();
        assert!(
            (AnalyticGeometricAveragePriceEngine
                .price(&option, &context)
                .unwrap()
                - expected)
                .abs()
                < 1e-10
        );
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "Exact comparisons select fixed test cases and payoff boundaries."
)]
fn arithmetic_solver_rejects_locked_payoffs_and_moments_handle_carry_singularities() {
    let (start, end) = dates();
    let engine = TurnbullWakemanArithmeticAveragePriceEngine;
    let context = market(Date::new(2025, 7, 2).unwrap().start_of_day());
    for direction in [OptionType::Call, OptionType::Put] {
        for realized in [100.0, 201.0, 220.0] {
            let option = ArithmeticAveragePriceOption::new(
                direction,
                100.0,
                start,
                start,
                end,
                (realized != 0.0).then_some(realized),
            )
            .unwrap();
            let quote = engine.price(&option, &context).unwrap();
            let implied = implied_volatility(
                &engine,
                &option,
                &context,
                quote,
                ImpliedVolatilitySettings::new(0.05, 0.4),
            );
            if realized == 100.0 {
                assert!((implied.unwrap() - 0.2).abs() < 1e-6);
            } else {
                assert!(matches!(
                    implied.unwrap_err(),
                    Error::UnsupportedOperation(_)
                ));
            }
        }
    }
    for (dividend, expected) in [
        (0.02, 4.097_769_938_360),
        (0.04, 3.624_512_942_693),
        (0.04 - 1e-6, 3.624_535_605_482),
        (0.04 + 1e-6, 3.624_490_280_002),
    ] {
        let option =
            ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None)
                .unwrap();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, dividend, 0.2).unwrap(),
            100.0,
            start,
        )
        .unwrap();
        assert!((engine.price(&option, &context).unwrap() - expected).abs() < 1e-9);
    }
}

#[test]
fn deterministic_forward_start_average_uses_carry_before_and_between_knots() -> Result<()> {
    let (start, averaging) = dates();
    let knot = averaging.add_days(365)?;
    let end = knot.add_days(365)?;
    let curve = RateTermStructure::new(start, vec![averaging, knot, end], vec![0.5, 0.25, 0.5])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(curve, 0.0, 0.0)?,
        100.0,
        start,
    )?;
    let option =
        GeometricAveragePriceOption::new(OptionType::Call, 100.0, start, averaging, end, None)?;
    // The spot starts averaging at 200, grows to 400, and returns to 200.
    let expected = (200.0 * 2.0_f64.sqrt() - 100.0) * 0.5;
    assert!(
        (AnalyticGeometricAveragePriceEngine.price(&option, &context)? - expected).abs() < 1e-12
    );
    Ok(())
}

#[test]
fn node_curves_use_weighted_geometric_carry_and_arithmetic_expiry_bypasses_applicability() {
    let (start, end) = dates();
    let knot = Date::new(2025, 7, 2).unwrap().start_of_day();
    let rates = RateTermStructure::new(
        start,
        vec![knot, end],
        vec![(-0.02_f64 * 182.0 / 365.0).exp(), (-0.05_f64).exp()],
    )
    .unwrap();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(rates, 0.0, 0.2).unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let option =
        GeometricAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None).unwrap();
    let actual = AnalyticGeometricAveragePriceEngine
        .price(&option, &context)
        .unwrap();
    // Integrate the two piecewise constant carries analytically.
    let h: f64 = 182.0 / 365.0;
    let second_rate = (0.05 - 0.02 * h) / (1.0 - h);
    let drift = 0.02 * (h - h * h / 2.0) + second_rate * (1.0 - h).powi(2) / 2.0 - 0.04 / 4.0;
    let width = (0.04_f64 / 3.0).sqrt();
    let cdf = |x: f64| libm::erfc(-x / 2.0_f64.sqrt()) / 2.0;
    let expected = (-0.05_f64).exp()
        * 100.0
        * ((drift + width * width / 2.0).exp() * cdf(drift / width + width) - cdf(drift / width));
    assert!((actual - expected).abs() < 1e-11);
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None)
            .unwrap();
    assert!(matches!(
        TurnbullWakemanArithmeticAveragePriceEngine
            .price(&arithmetic, &context)
            .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
    let expired = context
        .replace(PricingContextChanges {
            valuation_time: Some(end),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        TurnbullWakemanArithmeticAveragePriceEngine
            .price(
                &arithmetic
                    .replace(AveragePriceOptionChanges {
                        realized_average: Some(Some(110.0)),
                        ..Default::default()
                    })
                    .unwrap(),
                &expired
            )
            .unwrap(),
        10.0
    );
}

#[test]
fn geometric_prices_ignore_unused_flat_curve_knots() -> Result<()> {
    let (start, _) = dates();
    let first = start.add_days(400 * 365)?;
    let second = first.add_micros(1)?;
    let expiry = first.add_days(1)?;
    // The first two knots round to the same pricing year fraction.
    let tabulated = RateTermStructure::new(start, vec![first, second, expiry], vec![1.0; 3])?;
    let bounded = RateTermStructure::bounded_flat(0.0, start, expiry)?;
    let short = RateTermStructure::new(start, vec![first, second], vec![1.0; 2])?;
    let engine = AnalyticGeometricAveragePriceEngine;
    for (valuation, averaging, realized) in [
        (start, start.add_days(30)?, None),
        (start.add_days(30)?, start, Some(95.0)),
        (start, expiry, None),
    ] {
        let option = GeometricAveragePriceOption::new(
            OptionType::Call,
            120.0,
            start,
            averaging,
            expiry,
            realized,
        )?;
        for volatility in [0.0, 0.2] {
            let price = |curve: &RateTermStructure| {
                let model = BlackScholesMertonParameters::new(curve.clone(), -0.003, volatility)?;
                let context = PricingContext::new(model, 100.0, valuation)?;
                engine.price(&option, &context)
            };
            assert!((price(&tabulated)? - price(&bounded)?).abs() < 1e-12);
            assert!(matches!(price(&short), Err(Error::InvalidInput(_))));
        }
    }
    Ok(())
}

#[test]
fn arithmetic_approximation_ignores_unused_flat_curve_knots() -> Result<()> {
    let (start, _) = dates();
    let first = start.add_days(400 * 365)?;
    let second = first.add_micros(1)?;
    let expiry = first.add_days(1)?;
    let option =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, start, expiry, None)?;
    let sigma = 0.2_f64;
    let x = sigma.powi(2) * start.years_until(expiry);
    // At zero carry the fitted lognormal has mean 100 and this relative second moment.
    let second_moment = 2.0 * (x.exp_m1() - x) / x.powi(2);
    let expected = 100.0 * libm::erf((second_moment.ln() / 8.0).sqrt());
    let context = |knots: Vec<Timestamp>| -> Result<_> {
        let factors = vec![1.0; knots.len()];
        let rate = RateTermStructure::new(start, knots, factors)?;
        PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, sigma)?,
            100.0,
            start,
        )
    };
    let engine = TurnbullWakemanArithmeticAveragePriceEngine;
    // The first two knots round to the same pricing year fraction.
    let price = engine.price(&option, &context(vec![first, second, expiry])?)?;
    assert!((price - expected).abs() < 1e-12, "{price} vs {expected}");
    assert!(matches!(
        engine.price(&option, &context(vec![first, second])?),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn deterministic_arithmetic_prices_ignore_unused_flat_curve_knots() -> Result<()> {
    let (start, _) = dates();
    let first = start.add_days(400 * 365)?;
    let second = first.add_micros(1)?;
    let expiry = first.add_days(1)?;
    let tabulated = RateTermStructure::new(start, vec![first, second, expiry], vec![1.0; 3])?;
    let short = RateTermStructure::new(start, vec![first, second], vec![1.0; 2])?;
    let analytic = TurnbullWakemanArithmeticAveragePriceEngine;
    let monte_carlo = MonteCarloAsianEngine::default();
    let engines: [&dyn PricingEngine<ArithmeticAveragePriceOption>; 2] = [&analytic, &monte_carlo];
    for (valuation, averaging, realized) in [
        (start, start.add_days(30)?, None),
        (start.add_days(30)?, start, Some(100.0)),
    ] {
        let option = ArithmeticAveragePriceOption::new(
            OptionType::Call,
            95.0,
            start,
            averaging,
            expiry,
            realized,
        )?;
        let market = |curve: RateTermStructure| {
            PricingContext::new(
                BlackScholesMertonParameters::new(curve, 0.0, 0.0)?,
                100.0,
                valuation,
            )
        };
        let covered = market(tabulated.clone())?;
        let uncovered = market(short.clone())?;
        for engine in engines {
            assert!((engine.price(&option, &covered)? - 5.0).abs() < 1e-12);
            assert!(matches!(
                engine.price(&option, &uncovered),
                Err(Error::InvalidInput(_))
            ));
        }
        let strikes = [95.0, 105.0];
        let prices = monte_carlo.price_strikes(&option, &covered, &strikes)?;
        assert!((prices[0] - 5.0).abs() < 1e-12);
        assert_eq!(prices[1], 0.0);
        assert!(matches!(
            monte_carlo.price_strikes(&option, &uncovered, &strikes),
            Err(Error::InvalidInput(_))
        ));
    }
    Ok(())
}

#[test]
fn arithmetic_solver_prices_only_the_requested_volatility_bracket() {
    let (start, end) = dates();
    let option =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, start, end, None)
            .unwrap();
    let engine = TurnbullWakemanArithmeticAveragePriceEngine;
    let quote = engine.price(&option, &market(start)).unwrap();
    let context = market(start)
        .replace(PricingContextChanges {
            model_parameters: Some(
                BlackScholesMertonParameters::new(0.04, 0.01, 100.0)
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    let sigma = implied_volatility(
        &engine,
        &option,
        &context,
        quote,
        ImpliedVolatilitySettings::new(0.05, 0.4),
    )
    .unwrap();
    assert!((sigma - 0.2).abs() < 1e-7);
}

#[test]
fn seasoned_geometric_asian_retains_subnormal_volatility_time_value() -> Result<()> {
    let (start, end) = dates();
    let at = start.add_days(300)?;
    let remaining = at.years_until(end);
    let spot = 1e308;
    let option =
        GeometricAveragePriceOption::new(OptionType::Call, spot, start, start, end, Some(spot))?;
    for sigma in [f64::from_bits(1), f64::from_bits(3)] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, sigma)?,
            spot,
            at,
        )?;
        // The linear at-the-money term is sufficient as sigma squared is negligible.
        let expected =
            (spot * sigma) * remaining * (remaining / (6.0 * std::f64::consts::PI)).sqrt();
        let actual = AnalyticGeometricAveragePriceEngine.price(&option, &context)?;
        assert!(
            (actual / expected - 1.0).abs() < 1e-12,
            "{actual} vs {expected}"
        );
    }
    Ok(())
}

#[test]
fn tiny_variances_and_scaled_normal_tails_retain_representable_prices() {
    let (start, end) = dates();
    for direction in [OptionType::Call, OptionType::Put] {
        for (spot, sigma) in [(100.0, 1e-170), (1e160, 1e-160), (1e300, 1e-200)] {
            for window in 0..3 {
                let at = if window == 2 {
                    Date::new(2025, 5, 1).unwrap().start_of_day()
                } else {
                    start
                };
                let averaging = if window == 1 {
                    Date::new(2025, 5, 1).unwrap().start_of_day()
                } else {
                    start
                };
                let future: f64 = if window == 0 { 1.0 } else { 245.0 / 365.0 };
                let lead = if window == 1 { 120.0 / 365.0 } else { 0.0 };
                let weight = if window == 2 { future } else { 1.0 };
                let expected = weight
                    * spot
                    * sigma
                    * ((lead + future / 3.0) / (2.0 * std::f64::consts::PI)).sqrt();
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(0.0, 0.0, sigma).unwrap(),
                    spot,
                    at,
                )
                .unwrap();
                let realized = if window == 2 { spot } else { 0.0 };
                let geometric = GeometricAveragePriceOption::new(
                    direction,
                    spot,
                    start,
                    averaging,
                    end,
                    (realized != 0.0).then_some(realized),
                )
                .unwrap();
                let arithmetic = ArithmeticAveragePriceOption::new(
                    direction,
                    spot,
                    start,
                    averaging,
                    end,
                    (realized != 0.0).then_some(realized),
                )
                .unwrap();
                for price in [
                    AnalyticGeometricAveragePriceEngine
                        .price(&geometric, &context)
                        .unwrap(),
                    TurnbullWakemanArithmeticAveragePriceEngine
                        .price(&arithmetic, &context)
                        .unwrap(),
                ] {
                    assert!(
                        (price / expected - 1.0).abs() < 1e-12,
                        "{price} vs {expected}"
                    );
                }
            }
        }
        let call = direction == OptionType::Call;
        for scale in [1.0, 1e-100] {
            let spot = if call { 1e300 } else { 1e304 } * scale;
            let strike = if call { 1e304 } else { 1e300 } * scale;
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.04, 0.01, 0.4).unwrap(),
                spot,
                start,
            )
            .unwrap();
            let geometric =
                GeometricAveragePriceOption::new(direction, strike, start, start, end, None)
                    .unwrap();
            let arithmetic =
                ArithmeticAveragePriceOption::new(direction, strike, start, start, end, None)
                    .unwrap();
            // Independent 90-digit normal-tail references.
            let expected_geo = if call {
                3.016_612_743_105_038e-48
            } else {
                1.695_140_875_059_461_5e-48
            } * scale;
            let expected_arith = if call {
                3.859_991_844_527_151e-40
            } else {
                2.369_019_512_512_863e-42
            } * scale;
            assert!(
                (AnalyticGeometricAveragePriceEngine
                    .price(&geometric, &context)
                    .unwrap()
                    / expected_geo
                    - 1.0)
                    .abs()
                    < 1e-8
            );
            assert!(
                (TurnbullWakemanArithmeticAveragePriceEngine
                    .price(&arithmetic, &context)
                    .unwrap()
                    / expected_arith
                    - 1.0)
                    .abs()
                    < 1e-8
            );
        }
    }
}

#[test]
fn arithmetic_affine_cashflows_and_adjusted_strike_overflow_keep_original_payoff_units() {
    let (start, _) = dates();
    let engine = TurnbullWakemanArithmeticAveragePriceEngine;
    // Independent high-precision discounted affine payoffs.
    for (elapsed, amount, rate, dividend, strike_fraction, expected) in [
        (2, 1e308, 0.0, 0.0, 0.25, 7.5e307),
        (2, 1e308, 0.05, 0.05, 0.25, 7.134_220_683_755_355e307),
        (2, 1e308, 2.0, 0.0, 0.25, 2.005_004_874_758_198_5e307),
        (1, 1e300, 750.0, 750.0, 0.25, 1.426_263_722_606_254_8e-26),
        (1, 1e-300, -750.0, -750.0, 0.25, 3.943_870_906_091_103e25),
        (1, 100.0, 0.04, 0.01, 0.5, 48.767_324_328_074_74),
    ] {
        let at = Date::new(2025 + elapsed, 1, 1).unwrap().start_of_day();
        let end = Date::new(2026 + elapsed, 1, 1).unwrap().start_of_day();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, dividend, 0.2).unwrap(),
            amount,
            at,
        )
        .unwrap();
        for direction in [OptionType::Call, OptionType::Put] {
            let option = ArithmeticAveragePriceOption::new(
                direction,
                amount * strike_fraction,
                start,
                start,
                end,
                amount,
            )
            .unwrap();
            let actual = engine.price(&option, &context).unwrap();
            if direction == OptionType::Call {
                assert!((actual / expected - 1.0).abs() < 1e-12);
            } else {
                assert_eq!(actual, 0.0);
            }
        }
    }
    let end = Date::new(2026, 1, 1).unwrap().start_of_day();
    let effective = Date::new(2023, 1, 1).unwrap().start_of_day();
    for at in [start, Date::new(2025, 12, 31).unwrap().start_of_day()] {
        for sigma in [f64::from_bits(1), 1e-200, 1e-6, 0.2, 1.0] {
            for rate in [-0.05, 0.0, 0.05] {
                for direction in [OptionType::Call, OptionType::Put] {
                    let price = |scale| {
                        let option = ArithmeticAveragePriceOption::new(
                            direction,
                            100.0 * scale,
                            effective,
                            effective,
                            end,
                            50.0 * scale,
                        )
                        .unwrap();
                        let context = PricingContext::new(
                            BlackScholesMertonParameters::new(rate, rate, sigma).unwrap(),
                            50.0 * scale,
                            at,
                        )
                        .unwrap();
                        engine.price(&option, &context).unwrap() / scale
                    };
                    let reference = price(1.0);
                    let scaled = price(1e306);
                    if reference == 0.0 {
                        assert_eq!(scaled, 0.0);
                    } else {
                        assert!((scaled / reference - 1.0).abs() < 1e-10);
                    }
                }
            }
        }
    }
}

#[test]
fn deterministic_single_fixings_match_european_prices() -> Result<()> {
    let (start, end) = dates();
    let vanilla = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let geometric =
        GeometricAveragePriceOption::new(OptionType::Call, 100.0, start, end, end, None)?;
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, end, end, None)?;
    let quoted = RateTermStructure::new(start, vec![end], vec![0.99])?;
    for (rate, spot) in [(Rate::from(710.0), 100.0), (quoted.into(), 99.0)] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.0)?,
            spot,
            start,
        )?;
        let expected = AnalyticEuropeanEngine.price(&vanilla, &context)?;
        assert!(expected > 0.0);
        for actual in [
            AnalyticGeometricAveragePriceEngine.price(&geometric, &context)?,
            TurnbullWakemanArithmeticAveragePriceEngine.price(&arithmetic, &context)?,
            MonteCarloAsianEngine::default().price(&geometric, &context)?,
            MonteCarloAsianEngine::default().price(&arithmetic, &context)?,
        ] {
            assert!((actual / expected - 1.0).abs() < 1e-14);
        }
    }
    Ok(())
}

#[test]
fn single_fixing_preserves_independent_asset_discount_at_extreme_rates() {
    let (start, end) = dates();
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(1e16, 0.02, 0.2).unwrap(),
        100.0,
        start,
    )
    .unwrap();
    let vanilla = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let geometric =
        GeometricAveragePriceOption::new(OptionType::Call, 100.0, start, end, end, None).unwrap();
    let arithmetic =
        ArithmeticAveragePriceOption::new(OptionType::Call, 100.0, start, end, end, None).unwrap();
    let expected = 100.0 * (-0.02_f64).exp();
    for price in [
        AnalyticEuropeanEngine.price(&vanilla, &context).unwrap(),
        AnalyticGeometricAveragePriceEngine
            .price(&geometric, &context)
            .unwrap(),
        TurnbullWakemanArithmeticAveragePriceEngine
            .price(&arithmetic, &context)
            .unwrap(),
    ] {
        assert!((price - expected).abs() < 1e-12);
    }
}

#[test]
fn supplied_average_weights_follow_valuation_without_dating() -> Result<()> {
    let (start, _) = dates();
    let end = start.add_days(10)?;
    macro_rules! check {
        ($kind:ty, $engine:expr, $geometric:expr) => {{
            let option = <$kind>::new(OptionType::Call, 100.0, start, start, end, Some(110.0))?;
            for (days, arithmetic, geometric) in [
                (2, 2.0, 100.0 * 1.1_f64.powf(0.2) - 100.0),
                (5, 5.0, (110.0_f64 * 100.0).sqrt() - 100.0),
                (8, 8.0, 100.0 * 1.1_f64.powf(0.8) - 100.0),
            ] {
                let context = PricingContext::new(
                    BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
                    100.0,
                    start.add_days(days)?,
                )?;
                let expected = if $geometric { geometric } else { arithmetic };
                assert!(($engine.price(&option, &context)? - expected).abs() < 1e-12);
            }
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
                100.0,
                start.add_days(5)?,
            )?;
            let theta = numerical_greeks(
                &$engine,
                &option,
                &context,
                GreeksRequest::new([Greek::Theta]),
                NumericalShiftSettings {
                    time_shift: Some(std::time::Duration::from_secs(3600)),
                    ..Default::default()
                },
            )?
            .require(Greek::Theta)?;
            let expected = if $geometric {
                36.5 * (110.0_f64 * 100.0).sqrt() * 1.1_f64.ln()
            } else {
                365.0
            };
            assert!((theta / expected - 1.0).abs() < 1e-6);
            assert_eq!(option.realized_average(), Some(110.0));
        }};
    }
    check!(
        ArithmeticAveragePriceOption,
        TurnbullWakemanArithmeticAveragePriceEngine,
        false
    );
    check!(
        GeometricAveragePriceOption,
        AnalyticGeometricAveragePriceEngine,
        true
    );
    Ok(())
}
