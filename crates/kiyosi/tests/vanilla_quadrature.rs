use kiyosi::engines::{
    BinomialVanillaSettings, MonteCarloGridSettings, MonteCarloSampling, MonteCarloSettings,
    QuadratureVanillaSettings,
};
use kiyosi::*;

fn dates() -> (Timestamp, Timestamp) {
    (
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
}

fn market(spot: f64, rate: f64, dividend: f64, sigma: f64) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(rate, dividend, sigma).unwrap(),
        spot,
        dates().0,
    )
    .unwrap()
}

#[test]
fn european_quadrature_and_sampling_preserve_quoted_forward_at_tiny_volatility() -> Result<()> {
    let (start, end) = dates();
    let risk = RateTermStructure::new(start, vec![end], vec![0.75])?;
    let dividend = RateTermStructure::new(start, vec![end], vec![0.625])?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(risk, dividend, 1e-17)?,
        1.2e17,
        start,
    )?;
    let quadrature = QuadratureVanillaEngine::default();
    let monte_carlo = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
        sampling: MonteCarloSettings {
            path_count: 16_384,
            max_active_workers: 1,
            seed: Some(42),
            sampling: MonteCarloSampling::Sobol,
            ..Default::default()
        },
        ..Default::default()
    })?;
    for kind in [OptionType::Call, OptionType::Put] {
        let option = EuropeanOption::new(kind, 1e17, start, end)?;
        let expected = AnalyticEuropeanEngine.price(&option, &context)?;
        let integrated = quadrature.price(&option, &context)?;
        let sampled = monte_carlo.price(&option, &context)?;
        assert!(
            (integrated - expected).abs() < 1e-8,
            "{kind:?}: {integrated} != {expected}"
        );
        assert!(
            (sampled - expected).abs() < 1e-3,
            "{kind:?}: {sampled} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn european_quadrature_preserves_finite_large_prices() -> Result<()> {
    let (start, end) = dates();
    let context = market(1e308, 0.05, 0.02, 0.2);
    for kind in [OptionType::Call, OptionType::Put] {
        let option = EuropeanOption::new(kind, 1e308, start, end)?;
        let expected = AnalyticEuropeanEngine.price(&option, &context)?;
        let actual = QuadratureVanillaEngine::default().price(&option, &context)?;
        assert!(
            (actual / expected - 1.0).abs() < 1e-7,
            "{kind:?}: {actual} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn american_uniform_convolution_accepts_a_refined_grid() -> Result<()> {
    let (start, end) = dates();
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let context = market(100.0, 0.05, 0.02, 0.2);
    let price = |asset_step_count| {
        QuadratureVanillaEngine::new(QuadratureVanillaSettings {
            asset_step_count,
            ..Default::default()
        })?
        .price(&option, &context)
    };
    let reference = price(2048)?;
    let refined = price(4096)?;
    assert!(
        (refined - reference).abs() < 3e-6,
        "{refined} vs {reference}"
    );
    Ok(())
}

#[test]
fn european_prices_match_analytic_across_moneyness_carry_and_scale() {
    let (start, end) = dates();
    for kind in [OptionType::Call, OptionType::Put] {
        for (spot, rate, dividend, sigma) in [
            (80.0, 0.04, 0.01, 0.3),
            (100.0, 0.05, 0.02, 0.2),
            (120.0, -0.02, -0.03, 0.4),
            (100.0, 0.0, 0.0, 0.01),
        ] {
            for scale in [1e-8, 1.0, 1e8] {
                let option = EuropeanOption::new(kind, 100.0 * scale, start, end).unwrap();
                let context = market(spot * scale, rate, dividend, sigma);
                let actual = QuadratureVanillaEngine::default()
                    .price(&option, &context)
                    .unwrap();
                let expected = AnalyticEuropeanEngine.price(&option, &context).unwrap();
                assert!(
                    (actual - expected).abs() < 1e-6 * scale,
                    "{kind:?} {spot} {rate} {dividend} {sigma} {scale}: {actual} != {expected}"
                );
            }
        }
    }
}

#[test]
fn american_quadrature_rejects_excessive_rollback_work() -> Result<()> {
    let (start, end) = dates();
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let context = market(100.0, 0.05, 0.02, 0.2);
    // Exercise-node visits alone can exceed the budget, or transition cells can put it over.
    for (asset_step_count, time_step_count) in [(512, 10_000_000), (32_768, 300)] {
        let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
            asset_step_count,
            time_step_count,
            ..Default::default()
        })?;
        assert!(matches!(
            engine.price(&option, &context),
            Err(Error::InvalidInput(message)) if message.contains("rollback")
        ));
    }
    Ok(())
}

#[test]
fn american_quadrature_rejects_an_oversized_grid_before_rollback() -> Result<()> {
    let (start, end) = dates();
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let context = market(100.0, 0.05, 0.02, 0.2);
    let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
        asset_step_count: 2_000_000,
        time_step_count: 2,
        ..Default::default()
    })?;
    assert!(
        matches!(engine.price(&option, &context), Err(Error::InvalidInput(message)) if message.contains("workspace"))
    );
    Ok(())
}

#[test]
fn american_one_interval_is_exercise_now_or_at_expiry_without_a_grid() {
    let (start, end) = dates();
    let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
        asset_step_count: i32::MAX,
        time_step_count: 1,
        ..Default::default()
    })
    .unwrap();
    for kind in [OptionType::Call, OptionType::Put] {
        for spot in [50.0, 100.0, 150.0] {
            let american = AmericanOption::new(kind, 100.0, start, end).unwrap();
            let european = EuropeanOption::new(kind, 100.0, start, end).unwrap();
            let context = market(spot, 0.05, 0.08, 0.2);
            let sign = if kind == OptionType::Call { 1.0 } else { -1.0 };
            let expected = AnalyticEuropeanEngine
                .price(&european, &context)
                .unwrap()
                .max((sign * (spot - 100.0)).max(0.0));
            assert!((engine.price(&american, &context).unwrap() - expected).abs() < 1e-10);
        }
    }
}

#[test]
fn american_call_without_early_exercise_preserves_deep_tail() -> Result<()> {
    let (start, end) = dates();
    let context = market(1e20, 0.05, 0.0, 0.1);
    let option = AmericanOption::new(OptionType::Call, 2.5e20, start, end)?;
    let price = QuadratureVanillaEngine::default().price(&option, &context)?;
    assert!((price - 3.985_906_455_712_04).abs() < 1e-10, "{price}");
    Ok(())
}

#[test]
fn american_quadrature_retains_european_lower_bound() -> Result<()> {
    let start = dates().0;
    let end = start.add_days(3650)?;
    let context = market(100.0, -0.02, 0.0, 1.5);
    let american = AmericanOption::new(OptionType::Call, 100.0, start, end)?;
    let european = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let price = QuadratureVanillaEngine::default().price(&american, &context)?;
    let floor = AnalyticEuropeanEngine.price(&european, &context)?;
    assert!(price >= floor, "American value {price} is below {floor}");
    Ok(())
}

#[test]
fn american_prices_refine_toward_independent_tree_with_negative_carry() {
    let (start, end) = dates();
    let reference = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 4000,
        ..Default::default()
    })
    .unwrap();
    let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
        asset_step_count: 768,
        time_step_count: 800,
        integration_standard_deviations: 10.0,
    })
    .unwrap();
    for (kind, spot, rate, dividend) in [
        (OptionType::Put, 100.0, 0.05, 0.02),
        (OptionType::Call, 100.0, 0.04, 0.08),
        (OptionType::Put, 80.0, -0.02, -0.05),
        (OptionType::Call, 120.0, -0.04, -0.01),
    ] {
        let option = AmericanOption::new(kind, 100.0, start, end).unwrap();
        let context = market(spot, rate, dividend, 0.3);
        let actual = engine.price(&option, &context).unwrap();
        let expected = reference.price(&option, &context).unwrap();
        assert!(
            (actual - expected).abs() < 0.01,
            "{kind:?} {spot} {rate} {dividend}: {actual} != {expected}"
        );
    }
}

#[test]
fn european_greeks_and_implied_volatility_use_shared_contracts() {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let context = market(100.0, 0.05, 0.02, 0.2);
    let engine = QuadratureVanillaEngine::default();
    let actual = engine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    let expected = AnalyticEuropeanEngine
        .price_with_greeks(&option, &context, GreeksRequest::all())
        .unwrap();
    for greek in Greek::ALL {
        assert!(
            (actual.require(greek).unwrap() - expected.require(greek).unwrap()).abs() < 1e-4,
            "{greek:?}: {:?} != {:?}",
            actual.get(greek),
            expected.get(greek)
        );
    }
    let sigma = implied_volatility(
        &engine,
        &option,
        &context,
        actual.price(),
        ImpliedVolatilitySettings::new(0.1, 0.3),
    )
    .unwrap();
    assert!((sigma - 0.2).abs() < 1e-7);
}

#[test]
fn settings_and_life_validation_preserve_expiry_and_failure_state() {
    let (start, end) = dates();
    for settings in [
        QuadratureVanillaSettings {
            asset_step_count: 3,
            ..Default::default()
        },
        QuadratureVanillaSettings {
            time_step_count: 0,
            ..Default::default()
        },
        QuadratureVanillaSettings {
            integration_standard_deviations: f64::NAN,
            ..Default::default()
        },
        QuadratureVanillaSettings {
            integration_standard_deviations: 0.0,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            QuadratureVanillaEngine::new(settings),
            Err(Error::InvalidInput(_))
        ));
    }
    let engine = QuadratureVanillaEngine::default();
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap();
    let context = market(80.0, 0.05, 0.02, 0.2);
    let expiry = context
        .replace(PricingContextChanges {
            valuation_time: Some(end),
            ..Default::default()
        })
        .unwrap();
    let result = engine
        .price_with_greeks(&option, &expiry, GreeksRequest::all())
        .unwrap();
    assert_eq!(result.price(), 20.0);
    for greek in [Greek::Theta, Greek::Charm, Greek::Color] {
        assert_eq!(result.get(greek), None);
    }
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        assert_eq!(result.get(greek), Some(0.0), "{greek:?} at expiry");
    }
    assert!((result.require(Greek::Delta).unwrap() + 1.0).abs() < 1e-10);
    let invalid = context
        .replace(PricingContextChanges {
            valuation_time: Some(Date::new(2024, 12, 31).unwrap().start_of_day()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &invalid),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(engine.settings(), QuadratureVanillaSettings::default());
    assert!(engine.price(&option, &context).unwrap() >= 20.0);
}

#[test]
fn european_quadrature_counts_panels_across_sections() -> Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
        asset_step_count: 125_000_001,
        ..Default::default()
    })?;
    assert!(matches!(
        engine.price(&option, &market(100.0, 0.05, 0.02, 0.2)),
        Err(Error::InvalidInput(message)) if message.contains("panels")
    ));
    assert!(engine.price(&option, &market(100.0, 0.05, 0.02, 0.0))? > 0.0);
    Ok(())
}

#[test]
fn american_quadrature_batch_skips_flat_quote_dates() -> Result<()> {
    let (start, end) = dates();
    let mut times = (1..=8192)
        .map(|hour| start.add_micros(hour * 3_600_000_000))
        .collect::<Result<Vec<_>>>()?;
    times.push(end);
    let factors = vec![1.0; times.len()];
    let risk = RateTermStructure::new(start, times, factors)?;
    let model = BlackScholesMertonParameters::new(risk, 0.0, 0.0)?;
    let context = PricingContext::new(model, 100.0, start)?;
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = QuadratureVanillaEngine::default();
    assert_eq!(
        engine.price_strikes(&put, &context, &[110.0, 90.0, 110.0])?,
        [10.0, 0.0, 10.0]
    );
    let mut repeated = vec![110.0; 125_000];
    repeated[1] = 90.0;
    let mut expected = vec![10.0; repeated.len()];
    expected[1] = 0.0;
    assert_eq!(engine.price_strikes(&put, &context, &repeated)?, expected);
    let distinct: Vec<_> = (1..=125_000).map(f64::from).collect();
    let prices = engine.price_strikes(&put, &context, &distinct)?;
    assert_eq!(prices.len(), distinct.len());
    for (&price, strike) in prices.iter().zip(distinct) {
        assert!((price - (strike - 100.0).max(0.0)).abs() < 1e-9);
    }
    Ok(())
}

#[test]
fn stochastic_quadrature_quotes_each_distinct_strike_once() -> Result<()> {
    let (start, end) = dates();
    let context = market(100.0, 0.05, 0.02, 0.2);
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = QuadratureVanillaEngine::new(QuadratureVanillaSettings {
        asset_step_count: 50_000,
        time_step_count: 2,
        ..Default::default()
    })?;
    let distinct = engine.price_strikes(&option, &context, &[110.0, 90.0])?;
    assert!(distinct[0] > distinct[1]);
    // Re-evaluating every occurrence would exceed one billion query visits.
    let strikes = [110.0, 90.0].repeat(10_500);
    assert_eq!(
        engine.price_strikes(&option, &context, &strikes)?,
        distinct.repeat(10_500)
    );
    Ok(())
}

#[test]
fn american_quadrature_strike_batch_matches_scalar_continuation() -> Result<()> {
    let (start, end) = dates();
    let context = market(100.0, 0.05, 0.06, 0.25);
    let engine = QuadratureVanillaEngine::default();
    let strikes = [110.0, 75.0, 100.0, 130.0, 75.0];
    for kind in [OptionType::Call, OptionType::Put] {
        let option = AmericanOption::new(kind, 100.0, start, end)?;
        let prices = engine.price_strikes(&option, &context, &strikes)?;
        assert_eq!(prices.len(), strikes.len(), "strike quote count");
        assert_eq!(prices[1].to_bits(), prices[4].to_bits());
        for (strike, price) in strikes.into_iter().zip(prices) {
            let quote = AmericanOption::new(kind, strike, start, end)?;
            let expected = engine.price(&quote, &context)?;
            assert!((price - expected).abs() < 5e-11, "{price} vs {expected}");
        }
        assert_eq!(
            engine.price_strikes(&option, &context, &[])?,
            Vec::<f64>::new()
        );
        assert!(matches!(
            engine.price_strikes(&option, &context, &[100.0, -1.0]),
            Err(Error::InvalidInput(_))
        ));
    }
    Ok(())
}
