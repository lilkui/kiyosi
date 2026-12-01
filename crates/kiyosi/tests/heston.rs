use kiyosi::engines::HestonIntegrationSettings;
use kiyosi::*;

fn dates() -> (Timestamp, Timestamp) {
    (
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
}
fn model() -> HestonParameters {
    HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.3,
        correlation: -0.7,
    })
    .unwrap()
}
fn context(model: HestonParameters) -> PricingContext {
    PricingContext::new(model, 100.0, dates().0).unwrap()
}
fn option(kind: OptionType) -> EuropeanOption {
    EuropeanOption::new(kind, 100.0, dates().0, dates().1).unwrap()
}

#[test]
fn analytic_strike_batch_preserves_independent_prices_and_errors() -> Result<()> {
    let engine = AnalyticHestonEuropeanEngine::default();
    let market = context(model());
    let strikes = [125.0, 40.0, 100.0, 200.0, 100.0];
    for context in [
        market.clone(),
        market.replace(PricingContextChanges {
            valuation_time: Some(dates().1),
            ..Default::default()
        })?,
    ] {
        for kind in [OptionType::Call, OptionType::Put] {
            let template = option(kind);
            let batch = engine.price_strikes(&template, &context, &strikes)?;
            assert_eq!(batch.len(), strikes.len(), "strike quote count");
            for (&strike, actual) in strikes.iter().zip(batch) {
                let contract = template.replace(VanillaOptionChanges {
                    strike: Some(strike),
                    ..Default::default()
                })?;
                assert_eq!(
                    actual,
                    engine.price(&contract, &context)?,
                    "{kind:?} {strike}"
                );
            }
            assert_eq!(engine.price_strikes(&template, &context, &[])?, []);
            assert!(matches!(
                engine.price_strikes(&template, &context, &[100.0, 0.0]),
                Err(Error::InvalidInput(_))
            ));
        }
    }
    let limited = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    assert!(matches!(
        limited.price_strikes(&option(OptionType::Call), &market, &strikes),
        Err(Error::NonConvergence(_))
    ));
    Ok(())
}

#[test]
fn analytic_heston_rounds_prices_to_zero_when_discounted_bounds_underflow() -> Result<()> {
    let market = context(model().replace(HestonParameterChanges {
        risk_free_rate: Some(1000.0.into()),
        dividend_yield: Some(1000.0.into()),
        ..Default::default()
    })?);
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance: 0.0,
        max_evaluations: 1,
        ..Default::default()
    })?;
    for kind in [OptionType::Call, OptionType::Put] {
        let contract = option(kind);
        assert_eq!(engine.price(&contract, &market)?, 0.0, "{kind:?}");
        assert_eq!(
            engine.price_strikes(&contract, &market, &[90.0, 100.0, 110.0])?,
            [0.0; 3],
            "{kind:?}",
        );
    }
    Ok(())
}

#[test]
fn short_dated_heston_wings_converge_with_negligible_initial_variance() -> Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(1)?;
    let market = context(model().replace(HestonParameterChanges {
        initial_variance: Some(1e-8),
        mean_reversion_speed: Some(2.0),
        ..Default::default()
    })?);
    let engine = AnalyticHestonEuropeanEngine::default();
    // QuantLib 1.44 with an absolute integration tolerance of 1e-10 prices both
    // wings within 1e-15 of zero.
    for (kind, strike) in [(OptionType::Put, 50.0), (OptionType::Call, 200.0)] {
        let option = EuropeanOption::new(kind, strike, start, expiry)?;
        let price = engine.price(&option, &market)?;
        assert!((0.0..=1e-8).contains(&price), "{kind:?} {price}");
    }
    Ok(())
}

#[test]
fn negligible_short_heston_call_does_not_exhaust_strike_batch() -> Result<()> {
    let (start, _) = dates();
    let market = context(model().replace(HestonParameterChanges {
        risk_free_rate: Some(0.03.into()),
        dividend_yield: Some(0.01.into()),
        initial_variance: Some(1e-7),
        correlation: Some(-0.95),
        ..Default::default()
    })?);
    let option = EuropeanOption::new(OptionType::Call, 130.0, start, start.add_days(1)?)?;
    let engine = AnalyticHestonEuropeanEngine::default();
    // QuantLib 1.44 adaptive integration gives less than 1e-14 for strike 130.
    assert_eq!(engine.price(&option, &market)?, 0.0);
    let quotes = engine.price_strikes(&option, &market, &[100.0, 130.0])?;
    assert!((quotes[0] - 0.021_256_569).abs() < 1e-8, "{quotes:?}");
    assert_eq!(quotes[1], 0.0);
    Ok(())
}

#[test]
fn short_dated_heston_call_recovers_intrinsic_from_negligible_put() -> Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(5)?;
    let market = context(model().replace(HestonParameterChanges {
        risk_free_rate: Some(0.08.into()),
        dividend_yield: Some(0.08.into()),
        initial_variance: Some(0.0),
        mean_reversion_speed: Some(4.5),
        vol_of_vol: Some(0.5),
        correlation: Some(-1.0),
        ..Default::default()
    })?);
    let engine = AnalyticHestonEuropeanEngine::default();
    let put = EuropeanOption::new(OptionType::Put, 65.0, start, expiry)?;
    let call = EuropeanOption::new(OptionType::Call, 65.0, start, expiry)?;
    let discount = (-0.08_f64 * 5.0 / 365.0).exp();
    // The matching put is worth less than 1.15e-10 by a moment bound.
    assert!(engine.price(&put, &market)?.abs() <= 1.15e-10);
    assert!((engine.price(&call, &market)? - 35.0 * discount).abs() <= 1e-8);
    let strikes = [60.0, 65.0, 60.0];
    let quotes = engine.price_strikes(&call, &market, &strikes)?;
    assert_eq!(quotes.len(), strikes.len(), "strike quote count");
    for (quote, strike) in quotes.into_iter().zip(strikes) {
        assert!((quote - (100.0 - strike) * discount).abs() <= 1e-8);
    }
    Ok(())
}

#[test]
fn short_dated_heston_wings_use_admissible_lower_moment_orders() -> Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(7)?;
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    for (kind, strikes, correlation) in [
        (OptionType::Put, [50.0, 45.0], -1.0),
        (OptionType::Call, [200.0, 220.0], 1.0),
    ] {
        let market = context(HestonParameters::new(HestonParameterInputs {
            risk_free_rate: 0.02.into(),
            dividend_yield: 0.01.into(),
            initial_variance: 0.01,
            long_run_variance: 0.04,
            mean_reversion_speed: 2.0,
            vol_of_vol: 0.5,
            correlation,
        })?);
        // Order 40 bounds the nearer strikes below 3e-10, within the absolute tolerance.
        let contract = EuropeanOption::new(kind, strikes[0], start, expiry)?;
        assert_eq!(engine.price(&contract, &market)?, 0.0, "{kind:?}");
        assert_eq!(
            engine.price_strikes(&contract, &market, &strikes)?,
            [0.0; 2],
            "{kind:?}",
        );
    }
    Ok(())
}

#[test]
fn perfectly_negative_heston_correlation_prices_calls_above_terminal_spot_bound() -> Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(30)?;
    let market = context(model().replace(HestonParameterChanges {
        initial_variance: Some(1e-5),
        mean_reversion_speed: Some(0.2),
        vol_of_vol: Some(1.5),
        correlation: Some(-1.0),
        ..Default::default()
    })?);
    let call = EuropeanOption::new(OptionType::Call, 101.0, start, expiry)?;
    let engine = AnalyticHestonEuropeanEngine::default();
    let strikes =
        std::array::from_fn::<_, 20, _>(|index| 101.0 + f64::from(u32::try_from(index).unwrap()));
    // For these parameters log(S_T / S_0) <= 0.03*T + (v0 + kappa*theta*T)/xi.
    assert_eq!(engine.price(&call, &market)?, 0.0);
    assert_eq!(engine.price_strikes(&call, &market, &strikes)?, [0.0; 20]);
    Ok(())
}

#[test]
fn heston_prices_payoffs_outside_terminal_spot_bounds_without_integration() -> Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(30)?;
    let time = start.years_until(expiry);
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    for (correlation, mean_reversion_speed, first_strike) in [(-1.0, 0.0, 110.0), (1.0, 1.0, 65.0)]
    {
        let market = context(model().replace(HestonParameterChanges {
            correlation: Some(correlation),
            mean_reversion_speed: Some(mean_reversion_speed),
            vol_of_vol: Some(2.0),
            ..Default::default()
        })?);
        let strikes = std::array::from_fn::<_, 16, _>(|index| {
            first_strike + f64::from(u32::try_from(index).unwrap())
        });
        // The upper bound is below 103 at rho = -1, and the lower bound is above 97 at rho = 1.
        let forward_difference =
            |strike| 100.0 * (-0.02 * time).exp() - strike * (-0.05 * time).exp();
        for kind in [OptionType::Call, OptionType::Put] {
            let template = EuropeanOption::new(kind, first_strike, start, expiry)?;
            let batch = engine.price_strikes(&template, &market, &strikes)?;
            assert_eq!(batch.len(), strikes.len());
            for (strike, price) in strikes.into_iter().zip(batch) {
                let scalar =
                    engine.price(&EuropeanOption::new(kind, strike, start, expiry)?, &market)?;
                let difference: f64 = forward_difference(strike);
                let expected = match kind {
                    OptionType::Call => difference.max(0.0),
                    OptionType::Put => (-difference).max(0.0),
                };
                assert!(
                    (price - expected).abs() < 1e-12,
                    "{correlation} {kind:?} {strike}"
                );
                assert_eq!(scalar, price, "{correlation} {kind:?} {strike}");
            }
        }
    }
    Ok(())
}

#[test]
fn analytic_heston_bounds_combined_adaptive_work() -> Result<()> {
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance: 0.0,
        ..Default::default()
    })?;
    let template = option(OptionType::Call);
    let market = context(model());
    let strikes: Vec<_> = (0..65_536)
        .map(|index| 99.0 + f64::from(index) / 65_536.0)
        .collect();
    let small_batch = &strikes[..16];
    let prices = engine.price_strikes(&template, &market, small_batch)?;
    assert_eq!(prices.len(), small_batch.len(), "strike quote count");
    assert!(prices.iter().all(|price| *price > 0.0));
    assert!(matches!(
        engine.price_strikes(&template, &market, &strikes),
        Err(Error::InvalidInput(message)) if message.contains("Fourier work budget")
    ));
    Ok(())
}

#[test]
fn analytic_heston_strike_batch_enforces_inclusive_input_limit() -> Result<()> {
    let engine = AnalyticHestonEuropeanEngine::default();
    let call = option(OptionType::Call);
    let market = context(model()).replace(PricingContextChanges {
        valuation_time: Some(dates().1),
        ..Default::default()
    })?;
    let strikes = vec![90.0; 1_048_577];
    let prices = engine.price_strikes(&call, &market, &strikes[..strikes.len() - 1])?;
    assert_eq!(prices.len(), 1_048_576);
    assert!(
        prices
            .iter()
            .all(|price| price.to_bits() == 10.0_f64.to_bits())
    );
    assert!(matches!(
        engine.price_strikes(&call, &market, &strikes),
        Err(Error::InvalidInput(message)) if message.contains("strike batch exceeds")
    ));
    Ok(())
}

#[test]
fn dense_heston_batch_preserves_transform_quotes_above_chunk_limit() -> Result<()> {
    let engine = AnalyticHestonEuropeanEngine::default();
    let market = context(model());
    let call = option(OptionType::Call);
    let mut strikes: Vec<_> = (0..16_384)
        .map(|index| 80.0 + f64::from(index) / 4096.0)
        .collect();
    let first_chunk = engine.price_strikes(&call, &market, &strikes)?;
    strikes.extend([84.0, 80.0]);
    let batch = engine.price_strikes(&call, &market, &strikes)?;
    assert_eq!(&batch[..first_chunk.len()], first_chunk);
    assert_eq!(batch[16_385].to_bits(), batch[0].to_bits());
    let tail = call.replace(VanillaOptionChanges {
        strike: Some(84.0),
        ..Default::default()
    })?;
    assert!((batch[16_384] - engine.price(&tail, &market)?).abs() < 1e-8);
    Ok(())
}

#[test]
fn heston_matches_quantlib_and_put_call_parity() {
    // QuantLib 1.43, adaptive Gatheral integration at relative tolerance 1e-12.
    for (model, reference) in [
        (model(), 9.011_278_407_541_74),
        (
            HestonParameters::new(kiyosi::HestonParameterInputs {
                risk_free_rate: 0.05.into(),
                dividend_yield: 0.02.into(),
                initial_variance: 0.04,
                long_run_variance: 0.04,
                mean_reversion_speed: 0.2,
                vol_of_vol: 1.0,
                correlation: -0.9,
            })
            .unwrap(),
            6.256_279_042_682_394,
        ),
    ] {
        let context = context(model);
        let engine = AnalyticHestonEuropeanEngine::default();
        let call = engine.price(&option(OptionType::Call), &context).unwrap();
        let put = engine.price(&option(OptionType::Put), &context).unwrap();
        assert!(
            (call - reference).abs() <= 1e-8 + 1e-8 * reference,
            "{call} != {reference}"
        );
        assert!((call - put - 100.0 * ((-0.02_f64).exp() - (-0.05_f64).exp())).abs() < 1e-12);
    }
}

#[test]
fn heston_tail_bound_prices_within_a_tight_evaluation_budget() -> Result<()> {
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance: 1e-9,
        relative_tolerance: 1e-9,
        max_evaluations: 480,
    })?;
    let actual = engine.price(&option(OptionType::Call), &context(model()))?;
    assert!((actual - 9.011_278_407_541_74).abs() < 1e-8, "{actual}");
    Ok(())
}

#[test]
fn heston_prices_the_terminal_variance_case_at_perfect_positive_correlation() -> Result<()> {
    // With kappa = xi/2, log spot is affine in terminal variance. The reference
    // integrates the corresponding Poisson mixture of gamma distributions,
    // including the probability mass at zero when theta is zero.
    for (v0, theta, xi, reference) in [
        (0.04, 0.0, 0.5, 6.071_542_001_665_335),
        (0.2, 0.2, 0.2, 18.014_355_615_544_662),
    ] {
        let market = context(HestonParameters::new(HestonParameterInputs {
            risk_free_rate: 0.0.into(),
            dividend_yield: 0.0.into(),
            initial_variance: v0,
            long_run_variance: theta,
            mean_reversion_speed: 0.5 * xi,
            vol_of_vol: xi,
            correlation: 1.0,
        })?);
        let engine = AnalyticHestonEuropeanEngine::default();
        for kind in [OptionType::Call, OptionType::Put] {
            let instrument = option(kind);
            let price = engine.price(&instrument, &market)?;
            assert!(
                (price - reference).abs() < 3e-8,
                "{kind:?}: {price} != {reference}"
            );
            let strip = engine.price_strikes(&instrument, &market, &[100.0, 110.0, 100.0])?;
            assert_eq!(strip[0], price);
            assert_eq!(strip[2], price);
        }
    }
    Ok(())
}

#[test]
fn heston_prices_strikes_at_the_terminal_spot_floor_without_integration() -> Result<()> {
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.02.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.0,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.25,
        vol_of_vol: 0.5,
        correlation: 1.0,
    })?);
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    let strikes = [99.0, 100.0, 100.0];
    // The terminal spot is 100 * exp(V(T) / 0.5), so all these strikes are
    // at or below the floor. The call payoff is linear and the put is zero.
    for kind in [OptionType::Call, OptionType::Put] {
        let template = option(kind);
        let quotes = engine.price_strikes(&template, &market, &strikes)?;
        assert_eq!(quotes.len(), strikes.len());
        for (strike, quote) in strikes.into_iter().zip(quotes) {
            let expected = if kind == OptionType::Call {
                100.0 - strike * (-0.02_f64).exp()
            } else {
                0.0
            };
            let contract = template.replace(VanillaOptionChanges {
                strike: Some(strike),
                ..Default::default()
            })?;
            assert!((quote - expected).abs() < 1e-12, "{kind:?} {strike}");
            assert_eq!(engine.price(&contract, &market)?, quote);
        }
    }
    Ok(())
}

#[test]
fn heston_prices_exponential_terminal_variance_without_integration() -> Result<()> {
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.0,
        long_run_variance: 0.004,
        mean_reversion_speed: 0.002,
        vol_of_vol: 0.004,
        correlation: 1.0,
    })?);
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    let strikes = [101.0, 110.0, 99.0, 99.801, 101.0];
    // High-precision integration of the exponential terminal distribution.
    for (direction, reference) in [
        (
            OptionType::Call,
            [
                5.107_501_663_104_268e-4,
                1.552_681_241_128_042e-22,
                1.0,
                0.199_001_603_192_281_86,
                5.107_501_663_104_268e-4,
            ],
        ),
        (
            OptionType::Put,
            [
                1.000_510_750_166_310_4,
                10.0,
                0.0,
                1.603_192_283_779_588_4e-6,
                1.000_510_750_166_310_4,
            ],
        ),
    ] {
        let template = option(direction);
        let strip = engine.price_strikes(&template, &market, &strikes)?;
        assert_eq!(strip.len(), strikes.len(), "strike quote count");
        for ((strike, expected), price) in strikes.into_iter().zip(reference).zip(strip) {
            let contract = EuropeanOption::new(direction, strike, dates().0, dates().1)?;
            assert_eq!(engine.price(&contract, &market)?.to_bits(), price.to_bits());
            assert!(
                (price - expected).abs() <= 1e-9 * expected,
                "{direction:?} {strike}: {price} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn default_heston_budget_prices_high_correlation_call() -> Result<()> {
    let start = dates().0;
    let option = EuropeanOption::new(OptionType::Call, 130.0, start, start.add_days(94)?)?;
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.03.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.028,
        long_run_variance: 0.018,
        mean_reversion_speed: 1.6,
        vol_of_vol: 1.1,
        correlation: 0.996,
    })?);
    let limited = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })?;
    assert!(matches!(
        limited.price(&option, &market),
        Err(Error::NonConvergence(_))
    ));
    // QuantLib 1.44 OptimalCV with exp-sinh integration.
    let reference = 0.424_908_016_890_468_53;
    let price = AnalyticHestonEuropeanEngine::default().price(&option, &market)?;
    assert!((price - reference).abs() < 1e-8, "{price} != {reference}");
    Ok(())
}

#[test]
fn short_dated_heston_call_uses_higher_moments_at_perfect_negative_correlation() -> Result<()> {
    let start = dates().0;
    let option = EuropeanOption::new(OptionType::Call, 90.0, start, start.add_days(1)?)?;
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.01,
        vol_of_vol: 0.03,
        correlation: -1.0,
    })?);
    // QuantLib 1.44 analytic integration with 144 Gauss-Laguerre nodes.
    let expected = 10.006_848_620_790_182;
    let actual = AnalyticHestonEuropeanEngine::default().price(&option, &market)?;
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    Ok(())
}

#[test]
fn default_heston_budget_prices_near_perfect_correlation_call() -> Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 120.0, start, end)?;
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.03.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.01,
        long_run_variance: 0.02,
        mean_reversion_speed: 0.1,
        vol_of_vol: 0.5,
        correlation: 0.999_999,
    })?);
    // QuantLib 1.44 Gatheral with adaptive Lobatto integration at 1e-12.
    let reference = 1.231_278_198_716_843;
    let price = AnalyticHestonEuropeanEngine::default().price(&option, &market)?;
    assert!((price - reference).abs() < 1e-8, "{price} != {reference}");
    Ok(())
}

#[test]
fn default_heston_budget_prices_low_variance_put_near_perfect_negative_correlation() -> Result<()> {
    let start = dates().0;
    let put = EuropeanOption::new(OptionType::Put, 99.16, start, start.add_days(90)?)?;
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.03.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.000_005,
        long_run_variance: 0.000_14,
        mean_reversion_speed: 0.035,
        vol_of_vol: 0.975,
        correlation: -0.9999,
    })?);
    // QuantLib 1.44 Gatheral with adaptive Lobatto integration at 1e-13.
    let expected = 0.000_531_561_496_056_218;
    let actual = AnalyticHestonEuropeanEngine::default().price(&put, &market)?;
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");

    let limited = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 150_000,
        ..Default::default()
    })?;
    assert!(matches!(
        limited.price(&put, &market),
        Err(Error::NonConvergence(_))
    ));
    Ok(())
}

#[test]
fn default_heston_budget_prices_deep_out_of_money_call() -> Result<()> {
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: (-0.02).into(),
        initial_variance: 0.005,
        long_run_variance: 0.001,
        mean_reversion_speed: 0.3,
        vol_of_vol: 1.1,
        correlation: 0.98,
    })?);
    let (start, end) = dates();
    let call = EuropeanOption::new(OptionType::Call, 200.0, start, end)?;
    let actual = AnalyticHestonEuropeanEngine::default().price(&call, &market)?;
    // QuantLib 1.44 Gatheral with adaptive integration.
    let expected = 0.225_029_733_623_573_95;
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    Ok(())
}

#[test]
fn default_heston_budget_prices_low_variance_call_with_high_correlation() -> Result<()> {
    let (start, end) = dates();
    let call = EuropeanOption::new(OptionType::Call, 150.0, start, end)?;
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.0001,
        long_run_variance: 0.0025,
        mean_reversion_speed: 0.1,
        vol_of_vol: 0.5,
        correlation: 0.99,
    })?);
    let limited = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 100_000,
        ..Default::default()
    })?;
    assert!(matches!(
        limited.price(&call, &market),
        Err(Error::NonConvergence(_))
    ));

    // QuantLib 1.44 Gatheral with adaptive integration at 1e-10.
    let expected = 0.010_756_158_527_251_366;
    let engine = AnalyticHestonEuropeanEngine::default();
    let price = engine.price(&call, &market)?;
    let batch = engine.price_strikes(&call, &market, &[150.0])?;
    assert_eq!(batch.len(), 1);
    for actual in [price, batch[0]] {
        assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    }
    Ok(())
}

#[test]
fn default_heston_refines_near_zero_call_prices() -> Result<()> {
    let start = dates().0;
    let call = EuropeanOption::new(OptionType::Call, 160.0, start, start.add_days(30)?)?;
    let price = AnalyticHestonEuropeanEngine::default().price(&call, &context(model()))?;
    // Independent QuantLib integrations place the price within 2e-14 of zero.
    assert!((0.0..=1e-8).contains(&price), "{price}");
    Ok(())
}

#[test]
fn heston_refines_negative_wing_estimates_in_scalar_and_batch_pricing() -> Result<()> {
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.07.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.0018,
        long_run_variance: 0.006,
        mean_reversion_speed: 1.25,
        vol_of_vol: 0.2,
        correlation: -0.985,
    })?);
    let start = dates().0;
    let call = EuropeanOption::new(OptionType::Call, 117.0, start, start.add_days(90)?)?;
    // QuantLib 1.44 Gatheral with adaptive integration at tolerance 1e-13.
    let at_the_money = 1.947_704_670_133_026;
    let wing = 6.983_838_085_403_044e-14;
    for absolute_tolerance in [1e-8, 1e-10] {
        let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
            absolute_tolerance,
            ..Default::default()
        })?;
        let scalar = engine.price(&call, &market)?;
        let batch = engine.price_strikes(&call, &market, &[100.0, 117.0])?;
        for price in [scalar, batch[1]] {
            assert!(
                price >= 0.0 && (price - wing).abs() <= absolute_tolerance,
                "{price}"
            );
        }
        assert!((batch[0] - at_the_money).abs() < 1e-8, "{}", batch[0]);
    }
    Ok(())
}

#[test]
fn heston_resolves_oscillations_before_accepting_fourier_error() -> Result<()> {
    let start = dates().0;
    let strike = 115.513_062_240_929_91;
    let call = EuropeanOption::new(OptionType::Call, strike, start, start.add_days(730)?)?;
    let market = context(model().replace(HestonParameterChanges {
        initial_variance: Some(0.001_519_010_657_599_565),
        long_run_variance: Some(0.001_106_380_155_693_617_8),
        mean_reversion_speed: Some(2.090_033_711_992_652_4),
        vol_of_vol: Some(1.515_891_670_453_315_2),
        correlation: Some(0.800_290_441_118_372),
        ..Default::default()
    })?);
    let absolute_tolerance = 1e-8;
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance,
        relative_tolerance: 0.0,
        ..Default::default()
    })?;
    // QuantLib 1.44 Gatheral with adaptive Lobatto tolerances 1e-10 and 1e-11.
    let reference = 0.250_844_882_855_3;
    for actual in [
        engine.price(&call, &market)?,
        engine.price_strikes(&call, &market, &[100.0, strike])?[1],
    ] {
        assert!((actual - reference).abs() <= absolute_tolerance, "{actual}");
    }
    Ok(())
}

#[test]
fn deterministic_heston_preserves_subnormal_integrated_variance() -> Result<()> {
    let start = dates().0;
    let end = start.add_days(1)?;
    let variance = f64::from_bits(1);
    let market = context(HestonParameters::new(HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: variance,
        long_run_variance: variance,
        mean_reversion_speed: 0.0,
        vol_of_vol: 0.0,
        correlation: 0.0,
    })?);
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let expected =
        100.0 * variance.sqrt() * start.years_until(end).sqrt() / std::f64::consts::TAU.sqrt();
    let engine = AnalyticHestonEuropeanEngine::default();
    assert!((engine.price(&call, &market)? / expected - 1.0).abs() < 1e-12);
    assert!((engine.price_strikes(&call, &market, &[100.0])?[0] / expected - 1.0).abs() < 1e-12);
    Ok(())
}

#[test]
fn deterministic_variance_prices_survive_overflowing_discounted_legs() -> Result<()> {
    let (start, end) = dates();
    let engine = AnalyticHestonEuropeanEngine::default();
    let heston = HestonParameters::new(HestonParameterInputs {
        risk_free_rate: (-0.75).into(),
        dividend_yield: (-0.75).into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 2.0,
        vol_of_vol: 0.0,
        correlation: 0.0,
    })?;
    let context = PricingContext::new(heston, 1e308, start)?;
    let expected = (1e308 * libm::erf(0.1 / std::f64::consts::SQRT_2)) * 0.75_f64.exp();
    for kind in [OptionType::Call, OptionType::Put] {
        let option = EuropeanOption::new(kind, 1e308, start, end)?;
        assert!((engine.price(&option, &context)? / expected - 1.0).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn deterministic_variance_and_absorbing_zero_have_independent_prices() {
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })
    .unwrap();
    for (v0, theta, kappa) in [
        (0.04_f64, 0.04_f64, 1.5_f64),
        (0.09, 0.01, 2.0),
        (0.04, 0.09, 0.0),
        (0.0, 0.04, 1.5),
    ] {
        let variance = if kappa == 0.0 {
            v0
        } else {
            theta + (v0 - theta) * (1.0 - (-kappa).exp()) / kappa
        };
        let bsm = PricingContext::new(
            BlackScholesMertonParameters::new(0.05, 0.02, variance.sqrt()).unwrap(),
            100.0,
            dates().0,
        )
        .unwrap();
        let heston = context(
            HestonParameters::new(kiyosi::HestonParameterInputs {
                risk_free_rate: 0.05.into(),
                dividend_yield: 0.02.into(),
                initial_variance: v0,
                long_run_variance: theta,
                mean_reversion_speed: kappa,
                vol_of_vol: 0.0,
                correlation: 1.0,
            })
            .unwrap(),
        );
        for kind in [OptionType::Call, OptionType::Put] {
            let expected = AnalyticEuropeanEngine.price(&option(kind), &bsm).unwrap();
            assert!((engine.price(&option(kind), &heston).unwrap() - expected).abs() < 1e-12);
        }
    }
    let zero = context(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.05.into(),
            dividend_yield: 0.02.into(),
            initial_variance: 0.0,
            long_run_variance: 0.0,
            mean_reversion_speed: 0.0,
            vol_of_vol: 0.3,
            correlation: -1.0,
        })
        .unwrap(),
    );
    let expected = 100.0 * ((-0.02_f64).exp() - (-0.05_f64).exp());
    assert!((engine.price(&option(OptionType::Call), &zero).unwrap() - expected).abs() < 1e-12);
    assert_eq!(engine.price(&option(OptionType::Put), &zero).unwrap(), 0.0);
}

#[test]
fn variance_boundaries_are_valid_and_replacements_are_atomic() {
    let original = model();
    for value in [-f64::EPSILON, f64::NAN, f64::INFINITY] {
        for changes in [
            HestonParameterChanges {
                initial_variance: Some(value),
                ..Default::default()
            },
            HestonParameterChanges {
                long_run_variance: Some(value),
                ..Default::default()
            },
            HestonParameterChanges {
                mean_reversion_speed: Some(value),
                ..Default::default()
            },
            HestonParameterChanges {
                vol_of_vol: Some(value),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                original.replace(changes),
                Err(Error::InvalidInput(_))
            ));
        }
    }
    for correlation in [
        -1.0 - f64::EPSILON,
        1.0 + f64::EPSILON,
        f64::NAN,
        f64::INFINITY,
    ] {
        assert!(matches!(
            original.replace(HestonParameterChanges {
                correlation: Some(correlation),
                ..Default::default()
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    let replaced = original
        .replace(HestonParameterChanges {
            initial_variance: Some(0.09),
            correlation: Some(1.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(original, model());
    assert_eq!(replaced.initial_variance(), 0.09);
    assert_eq!(replaced.correlation(), 1.0);
    assert_eq!(replaced.long_run_variance(), 0.04);
}

#[test]
fn settings_validation_budget_and_request_state_are_explicit() {
    for settings in [
        HestonIntegrationSettings {
            absolute_tolerance: -1.0,
            ..Default::default()
        },
        HestonIntegrationSettings {
            relative_tolerance: f64::NAN,
            ..Default::default()
        },
        HestonIntegrationSettings {
            absolute_tolerance: 0.0,
            relative_tolerance: 0.0,
            ..Default::default()
        },
        HestonIntegrationSettings {
            max_evaluations: 0,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            AnalyticHestonEuropeanEngine::new(settings),
            Err(Error::InvalidInput(_))
        ));
    }
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        max_evaluations: 1,
        ..Default::default()
    })
    .unwrap();
    let context = context(model());
    let saved = context.clone();
    assert!(matches!(
        engine.price(&option(OptionType::Call), &context),
        Err(Error::NonConvergence(_))
    ));
    assert_eq!(engine.settings().max_evaluations, 1);
    assert_eq!(context, saved);
    assert!(
        (AnalyticHestonEuropeanEngine::default()
            .price(&option(OptionType::Call), &context)
            .unwrap()
            - 9.011_278_407_541_74)
            .abs()
            < 1e-7
    );
}

#[test]
fn zero_variance_parameters_and_correlation_endpoints_match_independent_limits() {
    // QuantLib 1.43: exact rho endpoints use Gatheral/exp-sinh (1e-11 and
    // 1e-13 agree); zero model parameters use positive limits 1e-10 -> 1e-12.
    for (changes, expected) in [
        (
            HestonParameterChanges {
                correlation: Some(1.0),
                ..Default::default()
            },
            8.794_471_051_466_95,
        ),
        (
            HestonParameterChanges {
                correlation: Some(-1.0),
                ..Default::default()
            },
            9.001_988_480_441_852,
        ),
        (
            HestonParameterChanges {
                initial_variance: Some(0.0),
                correlation: Some(0.0),
                ..Default::default()
            },
            6.700_977_765_814_732_5,
        ),
        (
            HestonParameterChanges {
                mean_reversion_speed: Some(0.0),
                long_run_variance: Some(0.0),
                correlation: Some(0.0),
                ..Default::default()
            },
            8.577_592_757_927_446,
        ),
        (
            HestonParameterChanges {
                mean_reversion_speed: Some(0.0),
                ..Default::default()
            },
            8.695_615_806_894_695,
        ),
        (
            HestonParameterChanges {
                long_run_variance: Some(0.0),
                ..Default::default()
            },
            6.835_650_794_549_077,
        ),
    ] {
        let context = context(model().replace(changes).unwrap());
        let actual = AnalyticHestonEuropeanEngine::default()
            .price(&option(OptionType::Call), &context)
            .unwrap();
        assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    }
}

#[test]
fn relative_tail_accuracy_convergence_and_monetary_scaling() {
    let tight = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance: 0.0,
        relative_tolerance: 1e-8,
        max_evaluations: 40_000,
    })
    .unwrap();
    let tail = EuropeanOption::new(
        OptionType::Put,
        70.0,
        dates().0,
        Date::new(2025, 1, 31).unwrap().start_of_day(),
    )
    .unwrap();
    // QuantLib 1.43 adaptive Gatheral at 1e-10 and 1e-12 agrees within 2e-14.
    let expected = 3.105_513_031_411_244e-6;
    let actual = tight.price(&tail, &context(model())).unwrap();
    assert!((actual / expected - 1.0).abs() < 1e-8);
    for scale in [1e-100, 1.0, 1e100] {
        let context = PricingContext::new(model(), 100.0 * scale, dates().0).unwrap();
        let option =
            EuropeanOption::new(OptionType::Call, 100.0 * scale, dates().0, dates().1).unwrap();
        let actual = tight.price(&option, &context).unwrap() / scale;
        assert!((actual - 9.011_278_407_541_74).abs() < 1e-7);
    }
    let coarse = AnalyticHestonEuropeanEngine::default()
        .price(&option(OptionType::Call), &context(model()))
        .unwrap();
    let fine = tight
        .price(&option(OptionType::Call), &context(model()))
        .unwrap();
    assert!((fine - 9.011_278_407_541_74).abs() <= (coarse - 9.011_278_407_541_74).abs() + 1e-12);
}

#[test]
fn curves_life_and_expiry_reuse_european_contracts() {
    let (start, end) = dates();
    let risk = RateTermStructure::new(
        start,
        vec![Date::new(2025, 7, 1).unwrap().start_of_day(), end],
        vec![0.99, (-0.05_f64).exp()],
    )
    .unwrap();
    let dividend = RateTermStructure::new(start, vec![end], vec![(-0.02_f64).exp()]).unwrap();
    let parameters = model()
        .replace(HestonParameterChanges {
            risk_free_rate: Some(risk.clone().into()),
            dividend_yield: Some(dividend.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(parameters.risk_free_curve(), &risk);
    assert!(matches!(
        parameters.flat_risk_free_rate(),
        Err(Error::UnsupportedOperation(_))
    ));
    let context = context(parameters);
    let engine = AnalyticHestonEuropeanEngine::default();
    assert!(
        (engine.price(&option(OptionType::Call), &context).unwrap() - 9.011_278_407_541_74).abs()
            < 1e-7
    );
    let terminal = context
        .replace(PricingContextChanges {
            valuation_time: Some(end),
            spot_price: Some(110.0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        engine.price(&option(OptionType::Call), &terminal).unwrap(),
        10.0
    );
    assert_eq!(
        engine.price(&option(OptionType::Put), &terminal).unwrap(),
        0.0
    );
    let outside = context.replace(PricingContextChanges {
        valuation_time: Some(Timestamp::new(end.date(), 0, 0, 0, 1).unwrap()),
        ..Default::default()
    });
    assert!(matches!(outside, Err(Error::InvalidInput(_))));
    let too_long = EuropeanOption::new(
        OptionType::Call,
        100.0,
        start,
        Date::new(2026, 1, 2).unwrap().start_of_day(),
    )
    .unwrap();
    assert!(matches!(
        engine.price(&too_long, &context),
        Err(Error::InvalidInput(_))
    ));
    let dated = PricingContext::new(
        model(),
        100.0,
        Timestamp::new(end.date(), 0, 0, 0, 1).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        engine.price(&option(OptionType::Call), &dated),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn unsupported_requests_and_invalid_computations_preserve_categories() {
    fn send_sync<T: Send + Sync>() {}
    let engine = AnalyticHestonEuropeanEngine::default();
    let context = context(model());
    let option = option(OptionType::Call);
    let request = GreeksRequest::new([Greek::Delta]);
    let result = engine
        .price_with_greeks(&option, &context, request)
        .unwrap();
    assert_eq!(result.price(), engine.price(&option, &context).unwrap());
    assert_eq!(
        result.status(Greek::Delta),
        kiyosi::GreekStatus::Unsupported
    );
    assert!(matches!(
        numerical_greeks(&engine, &option, &context, request, Default::default()),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        implied_volatility(
            &engine,
            &option,
            &context,
            9.0,
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        ),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        FiniteDifferenceVanillaEngine::default().price(&option, &context),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        AnalyticEuropeanEngine.price(&option, &context),
        Err(Error::UnsupportedOperation(_))
    ));
    let bsm = PricingContext::new(
        BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
        100.0,
        dates().1,
    )
    .unwrap();
    assert!(matches!(
        engine.price(&option, &bsm),
        Err(Error::UnsupportedOperation(_))
    ));
    let extreme = context
        .replace(PricingContextChanges {
            model_parameters: Some(
                model()
                    .replace(HestonParameterChanges {
                        initial_variance: Some(1e308),
                        long_run_variance: Some(1e308),
                        ..Default::default()
                    })
                    .unwrap()
                    .into(),
            ),
            ..Default::default()
        })
        .unwrap();
    let distant = EuropeanOption::new(
        OptionType::Call,
        100.0,
        dates().0,
        Date::new(2027, 1, 1).unwrap().start_of_day(),
    )
    .unwrap();
    assert!(matches!(
        engine.price(&distant, &extreme),
        Err(Error::ComputationFailure(_))
    ));
    send_sync::<HestonParameters>();
    send_sync::<AnalyticHestonEuropeanEngine>();
}

#[test]
fn small_vol_of_vol_converges_to_bsm_without_cancellation() {
    for xi in [1e-8, 1e-10, 1e-100] {
        let parameters = model()
            .replace(HestonParameterChanges {
                vol_of_vol: Some(xi),
                ..Default::default()
            })
            .unwrap();
        let price = AnalyticHestonEuropeanEngine::default()
            .price(&option(OptionType::Call), &context(parameters))
            .unwrap();
        assert!((price - 9.227_005_508_154_036).abs() < 1e-8);
    }
}

#[test]
fn absorbing_variance_preserves_small_discounted_payoff_differences() {
    let engine = AnalyticHestonEuropeanEngine::new(HestonIntegrationSettings {
        absolute_tolerance: 0.0,
        relative_tolerance: 1e-8,
        max_evaluations: 1,
    })
    .unwrap();
    for (kind, risk, dividend) in [
        (OptionType::Call, 1e-18, 0.0),
        (OptionType::Put, 0.0, 1e-18),
    ] {
        let parameters = HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: risk.into(),
            dividend_yield: dividend.into(),
            initial_variance: 0.0,
            long_run_variance: 0.0,
            mean_reversion_speed: 1.0,
            vol_of_vol: 0.3,
            correlation: 0.0,
        })
        .unwrap();
        let context = PricingContext::new(parameters, 1e18, dates().0).unwrap();
        let option = EuropeanOption::new(kind, 1e18, dates().0, dates().1).unwrap();
        assert!((engine.price(&option, &context).unwrap() - 1.0).abs() < 1e-12);
    }
}

#[test]
fn rare_large_variance_does_not_hide_the_fourier_tail() {
    // QuantLib 1.43 Gatheral/exp-sinh at 1e-10 and 1e-12; independently
    // confirmed from the limiting characteristic function exp(-sqrt(u*u+0.25)).
    let expected = 59.021_179_583_659_89;
    let parameters = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.04,
        long_run_variance: 1e40,
        mean_reversion_speed: 1.0,
        vol_of_vol: 1e40,
        correlation: 0.0,
    })
    .unwrap();
    let context = context(parameters);
    for settings in [
        HestonIntegrationSettings::default(),
        HestonIntegrationSettings {
            absolute_tolerance: 1e-12,
            relative_tolerance: 1e-12,
            max_evaluations: 100_000,
        },
    ] {
        let actual = AnalyticHestonEuropeanEngine::new(settings)
            .unwrap()
            .price(&option(OptionType::Call), &context)
            .unwrap();
        assert!(
            (actual - expected).abs()
                <= settings.absolute_tolerance + settings.relative_tolerance * expected,
            "{actual} != {expected}"
        );
    }
}

#[test]
fn subnormal_reversion_preserves_long_run_variance_growth() {
    // With kappa*T this small, V = v0*T + kappa*theta*T*T/2 to binary64
    // accuracy. The ATM price is 100*erf(sqrt(V)/(2*sqrt(2))).
    let parameters = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 1e-20,
        long_run_variance: 1e308,
        mean_reversion_speed: f64::from_bits(1),
        vol_of_vol: 0.0,
        correlation: 0.0,
    })
    .unwrap();
    let context = context(parameters);
    let expected = 6.270_413_576_726_258e-7;
    for kind in [OptionType::Call, OptionType::Put] {
        let actual = AnalyticHestonEuropeanEngine::default()
            .price(&option(kind), &context)
            .unwrap();
        assert!(
            (actual / expected - 1.0).abs() < 1e-10,
            "{actual} != {expected}"
        );
    }
}

#[test]
fn reversion_growth_avoids_intermediate_product_overflow() {
    let parameters = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.0,
        long_run_variance: 1e308,
        mean_reversion_speed: 1e10,
        vol_of_vol: 0.0,
        correlation: 0.0,
    })
    .unwrap();
    let time = Timestamp::new(Date::new(2025, 12, 31).unwrap(), 23, 59, 59, 999_999).unwrap();
    let context = PricingContext::new(parameters, 100.0, time).unwrap();
    // Over one microsecond, kappa*theta overflows but the integrated variance
    // is finite (about 5e290); both ATM prices approach 100.
    for kind in [OptionType::Call, OptionType::Put] {
        assert_eq!(
            AnalyticHestonEuropeanEngine::default()
                .price(&option(kind), &context)
                .unwrap(),
            100.0
        );
    }
}
