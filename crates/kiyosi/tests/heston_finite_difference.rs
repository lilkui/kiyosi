use kiyosi::PricingEngine;
use kiyosi::engines::{FiniteDifferenceEngine, VanillaBatchEngine};

use kiyosi::Timestamp;
use kiyosi::{
    AmericanOption, AnalyticHestonEuropeanEngine, Date, Error, EuropeanOption,
    FiniteDifferenceHestonVanillaEngine, Greek, GreekStatus, GreeksRequest, HestonParameters,
    OptionType, PricingContext, RateTermStructure, TradingCalendar,
    engines::HestonFiniteDifferenceSettings,
};

fn dates() -> (Timestamp, Timestamp) {
    (
        Date::new(2025, 1, 1).unwrap().start_of_day(),
        Date::new(2026, 1, 1).unwrap().start_of_day(),
    )
}

#[test]
fn heston_surface_recovers_failed_wing_quotes_within_the_request_budget() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let market = context(0.6, 0.95);
    let strikes = [40.0, 60.0, 80.0, 90.0, 100.0, 110.0, 120.0, 140.0, 180.0];
    let expiries = [14, 30, 90, 180, 365]
        .map(|days| start.add_days(days))
        .into_iter()
        .collect::<kiyosi::Result<Vec<_>>>()?;
    let prices = FiniteDifferenceHestonVanillaEngine::default()
        .price_surface(&option, &market, &expiries, &strikes)?;
    assert_eq!(prices.len(), expiries.len());
    for (row, expiry) in prices.iter().zip(expiries) {
        let contract = option.replace(kiyosi::VanillaOptionChanges {
            expiry_time: Some(expiry),
            ..Default::default()
        })?;
        let reference =
            AnalyticHestonEuropeanEngine::default().price_strikes(&contract, &market, &strikes)?;
        assert_eq!(row.len(), strikes.len());
        assert_eq!(
            reference.len(),
            strikes.len(),
            "analytic quote count at {expiry:?}"
        );
        for (&actual, expected) in row.iter().zip(reference) {
            assert!((actual - expected).abs() < 0.005, "{actual} vs {expected}");
        }
    }
    Ok(())
}

#[test]
fn heston_automatic_spot_mesh_resolves_low_variance_with_high_vol_of_vol() -> kiyosi::Result<()> {
    let (start, earlier) = dates();
    let end = start.add_days(730)?;
    let option = EuropeanOption::new(OptionType::Call, 110.0, start, end)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.01,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.3,
        vol_of_vol: 0.7,
        correlation: -0.75,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [90.0, 100.0, 110.0, 120.0, 140.0];
    // QuantLib 1.44 analytic Heston with Gatheral and exp-sinh integration.
    let reference = 1.865_321_964_160_273_2;
    for (kind, actual) in [
        ("scalar", engine.price(&option, &market)?),
        (
            "batch",
            engine.price_strikes(&option, &market, &strikes)?[2],
        ),
        (
            "surface",
            engine.price_surface(&option, &market, &[earlier, end], &strikes)?[1][2],
        ),
        (
            "saved",
            engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?,
        ),
    ] {
        assert!(
            (actual - reference).abs() < 0.004,
            "{kind}: {actual} vs {reference}"
        );
    }
    Ok(())
}

#[test]
fn automatic_heston_grids_resolve_a_strongly_correlated_put() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.02,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.2,
        vol_of_vol: 1.0,
        correlation: 0.95,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [95.0, 100.0, 105.0];
    // QuantLib 1.44 analytic Heston with Gatheral integration and tolerance 1e-10.
    let reference = 0.701_630_018_106_888_7;
    let saved = engine.solve(&option, &market, 95.0..=105.0)?;
    let prices = [
        engine.price(&option, &market)?,
        engine.price_strikes(&option, &market, &strikes)?[1],
        engine.price_surface(&option, &market, &[end.add_days(-30)?, end], &strikes)?[1][1],
        saved.price(100.0)?,
    ];
    assert!(
        prices.iter().all(|price| (price - reference).abs() < 0.005),
        "{prices:?} vs {reference}"
    );
    Ok(())
}

#[test]
fn automatic_heston_quotes_remain_accurate_across_the_carry_grid_cutoff() -> kiyosi::Result<()> {
    let (start, earlier) = dates();
    let end = start.add_days(1_460)?;
    let option = EuropeanOption::new(OptionType::Put, 140.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [139.0, 140.0, 141.0];
    // QuantLib 1.44 analytic Heston with Gatheral integration and tolerance 1e-10.
    for (variance, reference) in [
        (0.003_599_999_64, 2.260_257_199_664_989),
        (0.003_600_000_36, 2.260_257_569_884_191),
    ] {
        let market = PricingContext::new(
            HestonParameters::new(kiyosi::HestonParameterInputs {
                risk_free_rate: 0.10.into(),
                dividend_yield: 0.01.into(),
                initial_variance: variance,
                long_run_variance: variance,
                mean_reversion_speed: 1.5,
                vol_of_vol: 0.6,
                correlation: -0.65,
            })?,
            100.0,
            start,
        )?;
        let quotes = [
            ("scalar", engine.price(&option, &market)?),
            (
                "strikes",
                engine.price_strikes(&option, &market, &strikes)?[1],
            ),
            (
                "surface",
                engine.price_surface(&option, &market, &[earlier, end], &strikes)?[1][1],
            ),
            (
                "saved",
                engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?,
            ),
        ];
        for (kind, quote) in quotes {
            assert!(
                (quote - reference).abs() < 0.003,
                "{kind}, variance {variance}: {quote} vs {reference}"
            );
        }
    }
    Ok(())
}

#[test]
fn automatic_heston_grid_recovers_a_negative_call_quote_in_a_strike_batch() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let option = EuropeanOption::new(OptionType::Call, 130.0, start, start.add_days(90)?)?;
    let market = context(0.3, -0.9);
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [90.0, 100.0, 110.0, 130.0];
    let batch = engine.price_strikes(&option, &market, &strikes)?;
    // QuantLib Gatheral integration with tolerance 1e-10.
    let expected = 2.018_112_683_616_253e-6;
    assert_eq!(batch.len(), strikes.len());
    for actual in [engine.price(&option, &market)?, batch[3]] {
        assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    }
    Ok(())
}

#[test]
fn heston_european_grid_rejects_prices_below_discounted_intrinsic() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 75.0, start, end)?;
    let market = context(0.3, 1.0).replace(kiyosi::PricingContextChanges {
        model_parameters: Some(
            HestonParameters::new(kiyosi::HestonParameterInputs {
                risk_free_rate: 0.0.into(),
                dividend_yield: 0.0.into(),
                initial_variance: 0.04,
                long_run_variance: 0.04,
                mean_reversion_speed: 1.5,
                vol_of_vol: 0.3,
                correlation: 1.0,
            })?
            .into(),
        ),
        ..Default::default()
    })?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    for result in [
        engine.price(&option, &market),
        engine
            .solve(&option, &market, 99.0..=101.0)
            .and_then(|saved| saved.price(100.0)),
        engine
            .price_strikes(&option, &market, &[75.0, 100.0])
            .map(|quotes| quotes[0]),
    ] {
        match result {
            Ok(price) => assert!(price >= 25.0, "{price}"),
            Err(Error::NonConvergence(_)) => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[test]
fn short_dated_heston_grid_recovers_in_the_money_call_by_parity() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(3)?;
    let next = expiry.add_days(1)?;
    let option = EuropeanOption::new(OptionType::Call, 70.0, start, expiry)?;
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.04.into(),
            dividend_yield: 0.02.into(),
            initial_variance: 0.0,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.6,
            correlation: -0.95,
        })?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // The continuous Heston call at spot 100, strike 70 is 30.00657291088317.
    let check = |price: f64, spot: f64, strike: f64, date| {
        let years = start.years_until(date);
        let intrinsic = spot * (-0.02 * years).exp() - strike * (-0.04 * years).exp();
        assert!((price - intrinsic).abs() <= 2e-8, "{price} vs {intrinsic}");
    };
    check(engine.price(&option, &market)?, 100.0, 70.0, expiry);
    let strikes = [70.0, 69.0];
    let prices = engine.price_strikes(&option, &market, &strikes)?;
    assert_eq!(prices.len(), strikes.len(), "strike quote count");
    for (&strike, price) in strikes.iter().zip(prices) {
        check(price, 100.0, strike, expiry);
    }
    let expiries = [expiry, next];
    let rows = engine.price_surface(&option, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len(), "expiry row count");
    for (date, row) in expiries.into_iter().zip(rows) {
        assert_eq!(row.len(), strikes.len(), "strike quote count at {date:?}");
        for (&strike, price) in strikes.iter().zip(row) {
            check(price, 100.0, strike, date);
        }
    }
    let saved = engine.solve(&option, &market, 99.0..=101.0)?;
    for spot in [99.0, 100.0, 101.0] {
        check(saved.price(spot)?, spot, 70.0, expiry);
    }
    Ok(())
}

#[test]
fn heston_european_prices_impossible_payoffs_at_perfect_correlation() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let next = end.add_days(10)?;
    let market = context(0.3, -1.0);
    let option = EuropeanOption::new(OptionType::Call, 160.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // With correlation -1, log(S_T/S_0) is bounded by carry plus
    // (initial variance + mean reversion * long-run variance * T) / vol_of_vol.
    // The bound puts terminal spot below 150 at both dates.
    assert!(engine.price(&option, &market)?.abs() < 1e-14);
    let saved = engine.solve(&option, &market, 99.0..=101.0)?;
    assert!(saved.price(100.0)?.abs() < 1e-14);
    let strikes = [150.0, 160.0];
    let prices = engine.price_strikes(&option, &market, &strikes)?;
    assert_eq!(prices.len(), strikes.len(), "strike quote count");
    assert!(prices.iter().all(|price| price.abs() < 1e-14));
    let expiries = [end, next];
    let rows = engine.price_surface(&option, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len(), "expiry row count");
    for (expiry, row) in expiries.into_iter().zip(rows) {
        assert_eq!(row.len(), strikes.len(), "strike quote count at {expiry:?}");
        assert!(
            row.iter().all(|price| price.abs() < 1e-14),
            "{expiry:?}: {row:?}"
        );
    }
    Ok(())
}

#[test]
fn certain_heston_european_batches_skip_unused_grid_work() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let next = end.add_days(10)?;
    let market = context(0.3, -1.0);
    let option = EuropeanOption::new(OptionType::Call, 150.0, start, end)?;
    for settings in [
        HestonFiniteDifferenceSettings {
            asset_upper_boundary: Some(120.0),
            ..Default::default()
        },
        HestonFiniteDifferenceSettings {
            time_step_count: 30_000,
            ..Default::default()
        },
    ] {
        let engine = FiniteDifferenceHestonVanillaEngine::new(settings)?;
        assert_eq!(
            engine.price_strikes(&option, &market, &[150.0; 2])?,
            [0.0; 2]
        );
        assert_eq!(
            engine.price_surface(&option, &market, &[end, next], &[150.0, 160.0])?,
            [[0.0; 2]; 2],
        );
    }
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_upper_boundary: Some(95.0),
        ..Default::default()
    })?;
    let put = EuropeanOption::new(OptionType::Put, 60.0, start, end)?;
    assert_eq!(
        engine.price_surface(&put, &context(0.3, 1.0), &[end, next], &[70.0, 60.0])?,
        [[0.0; 2]; 2],
    );
    Ok(())
}

#[test]
fn mixed_heston_european_batches_preserve_exact_and_grid_quotes() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let next = end.add_days(10)?;
    let market = context(0.3, -1.0);
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_upper_boundary: Some(145.0),
        ..Default::default()
    })?;
    let strikes = [160.0, 105.0, 150.0, 100.0, 160.0];
    let expected = |expiry| -> kiyosi::Result<[f64; 5]> {
        let option = EuropeanOption::new(OptionType::Call, 100.0, start, expiry)?;
        let grid = engine.price_strikes(&option, &market, &[105.0, 100.0])?;
        assert!(grid[1] > grid[0] && grid[0] > 0.0);
        Ok([0.0, grid[0], 0.0, grid[1], 0.0])
    };
    let end_row = expected(end)?;
    assert_eq!(engine.price_strikes(&option, &market, &strikes)?, end_row);
    assert_eq!(
        engine.price_surface(&option, &market, &[next, end, next], &strikes)?,
        [expected(next)?, end_row, expected(next)?],
    );
    let outside = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_upper_boundary: Some(102.0),
        ..Default::default()
    })?;
    assert!(matches!(
        outside.price_strikes(&option, &market, &[150.0, 105.0]),
        Err(Error::InvalidInput(message)) if message.contains("asset boundary")
    ));
    Ok(())
}

#[test]
fn certain_heston_european_payoffs_skip_grid_work() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -1.0);
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        time_step_count: 30_000,
        ..Default::default()
    })?;
    let call = EuropeanOption::new(OptionType::Call, 160.0, start, end)?;
    let put = EuropeanOption::new(OptionType::Put, 160.0, start, end)?;
    assert_eq!(engine.price(&call, &market)?, 0.0);
    let discounted_intrinsic = 160.0 * (-0.05_f64).exp() - 100.0 * (-0.02_f64).exp();
    let price = engine.price(&put, &market)?;
    assert!((price - discounted_intrinsic).abs() < 1e-12);

    let uncertain = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    assert!(matches!(
        engine.price(&uncertain, &market),
        Err(Error::InvalidInput(message)) if message.contains("one billion grid updates")
    ));
    let model = market
        .model_parameters()
        .as_heston()?
        .replace(kiyosi::HestonParameterChanges {
            risk_free_rate: Some(
                RateTermStructure::bounded_flat(0.05, start, end.add_days(-1)?)?.into(),
            ),
            ..Default::default()
        })?;
    let uncovered = PricingContext::new(model, market.spot_price(), start)?;
    assert!(matches!(
        engine.price(&call, &uncovered),
        Err(Error::InvalidInput(message)) if message.contains("outside curve coverage")
    ));
    Ok(())
}

#[test]
fn automatic_heston_scalar_refines_short_european_quotes() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let expiry = start.add_days(7)?;
    let market = context(0.3, -0.7);
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let analytic = AnalyticHestonEuropeanEngine::default();
    for (kind, tolerance) in [(OptionType::Put, 1e-8), (OptionType::Call, 2e-10)] {
        let option = EuropeanOption::new(kind, 115.0, start, expiry)?;
        let reference = analytic.price(&option, &market)?;
        let price = engine.price(&option, &market)?;
        assert!(
            (price - reference).abs() < tolerance,
            "{kind:?}: {price} vs {reference}"
        );
    }
    Ok(())
}

#[test]
fn automatic_heston_refines_spot_grid_for_one_day_put() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let option = EuropeanOption::new(OptionType::Put, 180.0, start, start.add_days(1)?)?;
    let model = context(0.3, -0.7).model_parameters().as_heston()?.replace(
        kiyosi::HestonParameterChanges {
            risk_free_rate: Some(0.03.into()),
            dividend_yield: Some(0.01.into()),
            ..Default::default()
        },
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, 144-point Gauss-Laguerre integration.
    let expected = 79.987_945_775_926_62;
    let scalar = engine.price(&option, &market)?;
    let saved = engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?;
    for price in [scalar, saved] {
        assert!((price - expected).abs() < 1e-8, "{price} vs {expected}");
    }
    Ok(())
}

#[test]
fn automatic_heston_solution_refines_short_european_quotes() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let option = EuropeanOption::new(OptionType::Put, 115.0, start, start.add_days(7)?)?;
    let market = context(0.3, -0.7);
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let spots = [99.0, 100.0, 101.0];
    let saved = engine.solve(&option, &market, 99.0..=101.0)?;
    // QuantLib 1.44 analytic Heston, integration tolerance 1e-12.
    let expected = [
        15.927_744_202_847_185,
        14.928_127_691_184_343,
        13.928_511_184_397_033,
    ];
    for (spot, expected) in spots.into_iter().zip(expected) {
        let actual = saved
            .price(spot)
            .unwrap_or_else(|error| panic!("short European quote failed at {spot}: {error}"));
        assert!((actual - expected).abs() < 1e-8, "{actual} vs {expected}");
    }
    Ok(())
}

#[test]
fn saved_heston_solution_checks_its_upper_spot_endpoint() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.03.into(),
            dividend_yield: 0.01.into(),
            initial_variance: 0.0,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.3,
            correlation: 0.8,
        })?,
        100.0,
        start,
    )?;
    let option = EuropeanOption::new(OptionType::Put, 85.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let saved = engine.solve(&option, &market, 60.0..=160.0)?;
    assert!((0.0..1e-8).contains(&saved.price(160.0)?));
    Ok(())
}

#[test]
fn perfect_correlation_heston_grid_resolves_put_near_terminal_spot_floor() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.03.into(),
            dividend_yield: 0.01.into(),
            initial_variance: 0.001,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.8,
            correlation: 1.0,
        })?,
        100.0,
        start,
    )?;
    let option = EuropeanOption::new(OptionType::Put, 95.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [95.0, 100.0, 110.0];
    let surface = engine.price_surface(&option, &market, &[end, end.add_days(1)?], &strikes)?;
    let quotes = [
        engine.price(&option, &market)?,
        engine.price_strikes(&option, &market, &strikes)?[0],
        surface[0][0],
        engine.solve(&option, &market, 99.9..=100.1)?.price(100.0)?,
    ];
    // QuantLib 1.44 at rho=0.999999 gives 0.02859547. The Kiyosi
    // Fourier solution at rho=1 gives 0.02859445.
    let expected = 0.028_595_47;
    assert!(
        quotes.iter().all(|&q| (q - expected).abs() < 2e-6),
        "{quotes:?}"
    );
    Ok(())
}

#[test]
fn saved_heston_batch_reuses_recovery_quotes_and_budgets_distinct_spots() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.03.into(),
            dividend_yield: 0.01.into(),
            initial_variance: 0.001,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.8,
            correlation: 1.0,
        })?,
        100.0,
        start,
    )?;
    let option = EuropeanOption::new(OptionType::Put, 95.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let saved = engine.solve(&option, &market, 99.9..=115.0)?;
    let spots: Vec<_> = (0..=1000)
        .map(|index| 110.0 + f64::from(index) * 0.001)
        .collect();
    assert_eq!(saved.price_many(&spots)?, vec![0.0; spots.len()]);
    let mut mix = spots;
    mix.insert(1, 100.0);
    mix.extend(std::iter::repeat_n(100.0, 1000));
    let results = saved.price_many_with_greeks(&mix, GreeksRequest::all(), None)?;
    assert_eq!(results.len(), mix.len());
    assert!((results[1].price() - 0.028_594_45).abs() < 1e-7);
    assert_eq!(Some(&results[1]), results.last());
    assert_eq!(results[4].price().to_bits(), 0.0_f64.to_bits());
    let repeated = saved.price_many(&[100.0; 1001])?;
    assert_eq!(repeated.len(), 1001);
    assert!(
        repeated
            .iter()
            .all(|quote| quote.to_bits() == results[1].price().to_bits())
    );
    let distinct: Vec<_> = (0..=1000)
        .map(|index| 100.0 + f64::from(index) * 0.0001)
        .collect();
    assert!(matches!(
        saved.price_many(&distinct),
        Err(kiyosi::Error::InvalidInput(message)) if message.contains("estimated replay visits")
    ));
    Ok(())
}

#[test]
fn automatic_heston_recovers_payoff_bound_failures_at_scalar_and_saved_spots() -> kiyosi::Result<()>
{
    let (start, _) = dates();
    let expiry = start.add_days(7)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.04.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.01,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 1.1,
        correlation: -0.95,
    })?;
    let market = PricingContext::new(model.clone(), 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Put, 105.0, start, expiry)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston with integration tolerance 1e-11.
    let expected = 4.957_831_751_345_477;
    let scalar = engine.price(&option, &market)?;
    let narrow = engine.solve(&option, &market, 99.0..=101.0)?;
    let wide = engine.solve(
        &option,
        &PricingContext::new(model, 90.0, start)?,
        90.0..=130.0,
    )?;
    for quote in [scalar, narrow.price(100.0)?, wide.price_many(&[100.0])?[0]] {
        assert!((quote - expected).abs() < 1e-8, "{quote} vs {expected}");
    }
    Ok(())
}

#[test]
fn short_perfect_correlation_heston_grid_keeps_near_floor_quotes() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.03.into(),
            dividend_yield: 0.01.into(),
            initial_variance: 0.04,
            long_run_variance: 0.04,
            mean_reversion_speed: 0.5,
            vol_of_vol: 0.8,
            correlation: 1.0,
        })?,
        100.0,
        start,
    )?;
    let strike = 95.171_441_379_246_12;
    let option = EuropeanOption::new(OptionType::Call, strike, start, start.add_days(1)?)?;
    // High-budget Fourier integration gives a put value below 3e-18.
    let expected = 100.0 * (-0.01_f64 / 365.0).exp() - strike * (-0.03_f64 / 365.0).exp();
    let price = FiniteDifferenceHestonVanillaEngine::default().price(&option, &market)?;
    assert!((price - expected).abs() < 1e-8, "{price} vs {expected}");
    Ok(())
}

#[test]
fn automatic_heston_retries_payoff_bound_failures_beyond_short_tenors() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(180)?;
    let option = EuropeanOption::new(OptionType::Call, 60.0, start, end)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.03.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 3.0,
        vol_of_vol: 0.3,
        correlation: 0.8,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, integration tolerance 1e-11.
    let reference = 40.389_200_475_194_77;
    let prices = [
        engine.price(&option, &market)?,
        engine.price_strikes(&option, &market, &[60.0, 80.0, 100.0])?[0],
        engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?,
    ];
    for price in prices {
        assert!((price - reference).abs() < 2e-8, "{price} vs {reference}");
    }
    Ok(())
}

#[test]
fn automatic_heston_refines_time_after_a_payoff_bound_failure() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let option = EuropeanOption::new(OptionType::Call, 60.0, start, start.add_days(90)?)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: (-0.03).into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.09,
        long_run_variance: 0.01,
        mean_reversion_speed: 8.0,
        vol_of_vol: 0.08,
        correlation: 0.9,
    })?;
    let market = PricingContext::new(model, 125.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, integration tolerance 1e-11.
    let expected = 64.554_518_744_537_33;
    let prices = [
        engine.price(&option, &market)?,
        engine.price_strikes(&option, &market, &[60.0, 80.0, 100.0])?[0],
        engine
            .solve(&option, &market, 124.0..=126.0)?
            .price(125.0)?,
    ];
    for price in prices {
        assert!((price - expected).abs() < 1e-8, "{price} != {expected}");
    }
    Ok(())
}

#[test]
fn european_heston_surface_prices_strikes_outside_the_shared_grid_range() -> kiyosi::Result<()> {
    let (start, first) = dates();
    let second = first.add_days(365)?;
    let market = context(0.3, -0.7).replace(kiyosi::PricingContextChanges {
        spot_price: Some(1.0),
        ..Default::default()
    })?;
    let template = EuropeanOption::new(OptionType::Put, 1.0, start, second)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [1.0, 1e308];
    let expiries = [second, first, second];
    let rows = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len());
    for (row, expiry) in rows.iter().zip(expiries) {
        assert_eq!(row.len(), strikes.len());
        for (&price, strike) in row.iter().zip(strikes) {
            let option = EuropeanOption::new(OptionType::Put, strike, start, expiry)?;
            let expected = engine.price(&option, &market)?;
            assert!(expected > 0.0 && (price / expected - 1.0).abs() < 1e-10);
        }
    }
    Ok(())
}

#[test]
fn automatic_heston_variance_domain_covers_rare_large_variance() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.0001,
        long_run_variance: 0.0001,
        mean_reversion_speed: 0.1,
        vol_of_vol: 1.0,
        correlation: 0.0,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 130.0, start, end)?;
    let price = FiniteDifferenceHestonVanillaEngine::default().price(&option, &market)?;
    // QuantLib 1.44 adaptive analytic Heston, tolerance 1e-10.
    let reference = 0.003_587_255_187_349_645;
    assert!((price - reference).abs() < 3e-5, "{price} vs {reference}");
    Ok(())
}

#[test]
fn automatic_heston_spot_grid_resolves_low_variance_call() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.01,
        long_run_variance: 0.01,
        mean_reversion_speed: 1.2,
        vol_of_vol: 0.8,
        correlation: -0.7,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 105.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, 144-point Gauss-Laguerre integration.
    let expected = 1.171_431_360_598_844_5;
    for price in [
        engine.price(&option, &market)?,
        engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?,
    ] {
        assert!((price - expected).abs() < 0.005, "{price} vs {expected}");
    }
    Ok(())
}

#[test]
fn heston_payoff_bound_retry_refines_spot_after_variance() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(180)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.04.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.075,
        long_run_variance: 0.01,
        mean_reversion_speed: 4.0,
        vol_of_vol: 1.5,
        correlation: 0.9,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 55.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, exp-sinh integration with tolerance 1e-10.
    let reference = 46.074_300_831_797_65;
    for price in [
        engine.price(&option, &market)?,
        engine.solve(&option, &market, 99.9..=100.1)?.price(100.0)?,
    ] {
        assert!((price - reference).abs() < 5e-6, "{price} vs {reference}");
    }
    Ok(())
}

#[test]
fn automatic_heston_variance_domain_prices_tail_sensitive_calls() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.8,
        correlation: 0.0,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let european = EuropeanOption::new(OptionType::Call, 150.0, start, end)?;
    let american = AmericanOption::new(OptionType::Call, 150.0, start, end)?;
    // QuantLib 1.44 analytic Heston. With no dividends and a positive rate,
    // early exercise does not add value to the call.
    let reference = 0.775_773_406_661_7;
    for price in [
        engine.price(&european, &market)?,
        engine.price(&american, &market)?,
    ] {
        assert!((price - reference).abs() < 5e-4, "{price} vs {reference}");
    }
    Ok(())
}

#[test]
fn automatic_heston_spot_grid_preserves_put_convexity_with_strong_carry() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(730)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: (-0.02).into(),
        dividend_yield: 0.08.into(),
        initial_variance: 0.0001,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.05,
        vol_of_vol: 0.6,
        correlation: 0.9,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, exp-sinh integration with tolerance 1e-9.
    let references = [
        0.206_315_665_303_341_33,
        0.809_505_993_057_399_6,
        1.765_046_961_133_791_1,
    ];
    let mut prices = [0.0; 3];
    for (strike, price) in [81.0, 82.0, 83.0].into_iter().zip(&mut prices) {
        let option = EuropeanOption::new(OptionType::Put, strike, start, end)?;
        *price = engine.price(&option, &market)?;
    }
    assert!(
        prices[0] + prices[2] >= 2.0 * prices[1],
        "put butterfly has a negative price: {prices:?}"
    );
    for (price, reference) in prices.into_iter().zip(references) {
        assert!((price - reference).abs() < 0.003, "{price} vs {reference}");
    }
    let option = EuropeanOption::new(OptionType::Put, 82.0, start, end)?;
    let saved = engine.solve(&option, &market, 99.0..=101.0)?;
    let price = saved.price(100.0)?;
    assert!((price - references[1]).abs() < 0.003, "{price}");
    Ok(())
}

#[test]
fn automatic_heston_variance_grid_resolves_a_low_variance_put_tail() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(5 * 365)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.035.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.2,
        long_run_variance: 0.005,
        mean_reversion_speed: 0.25,
        vol_of_vol: 0.3,
        correlation: 0.99,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Put, 60.0, start, end)?;
    // QuantLib 1.44 adaptive analytic Heston, tolerance 1e-12.
    let reference = 0.098_699_144_372_679_79;
    let refined = HestonFiniteDifferenceSettings {
        asset_step_count: 1200,
        variance_step_count: 600,
        time_step_count: 800,
        ..Default::default()
    };
    for settings in [HestonFiniteDifferenceSettings::default(), refined] {
        let price = FiniteDifferenceHestonVanillaEngine::new(settings)?.price(&option, &market)?;
        assert!((price - reference).abs() < 0.005, "{price} vs {reference}");
    }
    Ok(())
}

#[test]
fn automatic_heston_grid_prices_short_correlated_calls_near_the_payoff_bound() -> kiyosi::Result<()>
{
    let (start, _) = dates();
    let end = start.add_days(30)?;
    let option = EuropeanOption::new(OptionType::Call, 80.0, start, end)?;
    let market = context(0.3, 0.9);
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    // QuantLib 1.44 analytic Heston, tolerance 1e-9.
    let reference = 20.163_843_972_996_684;
    let prices = [
        engine.price(&option, &market)?,
        engine.price_strikes(&option, &market, &[80.0, 100.0])?[0],
        engine.solve(&option, &market, 99.0..=101.0)?.price(100.0)?,
    ];
    for price in prices {
        assert!((price - reference).abs() < 5e-6, "{price} vs {reference}");
    }
    Ok(())
}

#[test]
fn oversized_heston_batch_returns_workspace_error() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: i32::MAX,
        variance_step_count: i32::MAX,
        time_step_count: 1,
        asset_upper_boundary: Some(300.0),
        ..Default::default()
    })?;
    let market = context(0.3, -0.7);
    let strikes = [90.0, 110.0];
    assert!(matches!(
        engine.price_strikes(&option, &market, &strikes),
        Err(Error::InvalidInput(message)) if message.contains("workspace exceeds 1 GiB")
    ));
    assert!(matches!(
        engine.price_surface(&option, &market, &[start.add_days(30)?, end], &strikes),
        Err(Error::InvalidInput(message)) if message.contains("workspace exceeds 1 GiB")
    ));
    Ok(())
}

#[test]
fn american_heston_surface_caps_combined_expiry_rollbacks() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 96,
        variance_step_count: 64,
        time_step_count: 1600,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let expiries = (0..120)
        .map(|days| end.add_days(-days))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    assert!(matches!(
        engine.price_surface(&option, &context(0.3, -0.7), &expiries, &[100.0]),
        Err(Error::InvalidInput(message)) if message.contains("one billion grid updates")
    ));
    Ok(())
}

#[test]
fn absorbing_heston_european_surface_skips_grid_work_for_dense_curves() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let mut nodes = (1..=100_000)
        .map(|second| start.add_micros(second * 1_000_000))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    let expiries = (1..=10_000)
        .rev()
        .map(|second| end.add_micros(-second * 1_000_000))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    nodes.push(end);
    let factors = vec![1.0; nodes.len()];
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: RateTermStructure::new(start, nodes, factors)?.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 0.0,
        long_run_variance: 0.0,
        mean_reversion_speed: 1.0,
        vol_of_vol: 0.3,
        correlation: 0.0,
    })?;
    let market = PricingContext::new(model, 110.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let prices = engine.price_surface(&option, &market, &expiries, &[100.0, 115.0])?;
    assert_eq!(prices, vec![vec![10.0, 0.0]; expiries.len()]);
    Ok(())
}

#[test]
fn absorbing_heston_american_batches_bound_distinct_exercise_searches() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let nodes = (1..=20_000)
        .map(|minute| start.add_micros(minute * 60_000_000))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    let (earlier, end) = (nodes[18_999], nodes[19_999]);
    let mut factors = vec![1.0; nodes.len()];
    factors[18_998] = 1.05;
    let context = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: RateTermStructure::new(start, nodes, factors)?.into(),
            dividend_yield: 0.0.into(),
            initial_variance: 0.0,
            long_run_variance: 0.0,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.3,
            correlation: -0.7,
        })?,
        100.0,
        start,
    )?;
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = vec![105.0; 50_001];
    let prices = engine.price_strikes(&option, &context, &strikes)?;
    assert_eq!(prices.len(), strikes.len(), "strike quote count");
    for price in prices {
        // The largest risk-free factor is 1.05 at an interior exercise date.
        assert!((price - (1.05 * 105.0 - 100.0)).abs() < 1e-12);
    }
    let distinct: Vec<_> = (0..50_001).map(|i| 95.0 + f64::from(i) / 5_000.0).collect();
    for result in [
        engine
            .price_strikes(&option, &context, &distinct)
            .map(|_| ()),
        engine
            .price_surface(&option, &context, &[end, earlier], &distinct[..26_000])
            .map(|_| ()),
    ] {
        assert!(matches!(
            result,
            Err(Error::InvalidInput(message)) if message.contains("one billion grid updates")
        ));
    }
    Ok(())
}

#[test]
fn automatic_heston_strike_batch_ignores_template_strike() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -0.7);
    let model = market
        .model_parameters()
        .as_heston()?
        .replace(kiyosi::HestonParameterChanges {
            risk_free_rate: Some((-1.0).into()),
            ..Default::default()
        })?;
    let market = PricingContext::new(model, market.spot_price(), start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let template = EuropeanOption::new(OptionType::Put, 100.0, start, end)?;
    let large = EuropeanOption::new(OptionType::Put, 1e308, start, end)?;
    let strikes = [110.0, 90.0, 110.0];
    let expected = engine.price_strikes(&template, &market, &strikes)?;
    let actual = engine.price_strikes(&large, &market, &strikes)?;
    assert_eq!(actual.len(), strikes.len(), "strike quote count");
    assert_eq!(actual, expected);
    for (price, strike) in actual.into_iter().zip(strikes) {
        let contract = EuropeanOption::new(OptionType::Put, strike, start, end)?;
        let scalar = engine.price(&contract, &market)?;
        assert!((price - scalar).abs() < 1e-5, "{price} vs {scalar}");
    }
    Ok(())
}

#[test]
fn european_surface_matches_analytic_prices_and_preserves_both_input_orders() -> kiyosi::Result<()>
{
    let (start, end) = dates();
    let middle = start.add_days(90)?;
    let market = context(0.3, -0.7);
    let template = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let strikes = [110.0, 90.0, 100.0, 90.0];
    let expiries = [end, start, middle, end];
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let rows = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len());
    assert_eq!(rows[0], rows[3]);
    assert_eq!(rows[1], [0.0, 10.0, 0.0, 10.0]);
    let analytic = AnalyticHestonEuropeanEngine::default();
    for (&expiry, row) in expiries.iter().zip(rows) {
        assert_eq!(row.len(), strikes.len());
        assert_eq!(row[1].to_bits(), row[3].to_bits());
        for (value, strike) in row.into_iter().zip(strikes) {
            let contract = EuropeanOption::new(OptionType::Call, strike, start, expiry)?;
            let reference = analytic.price(&contract, &market)?;
            assert!((value - reference).abs() < 0.002, "{value} vs {reference}");
        }
    }
    assert_eq!(
        engine.price_surface(&template, &market, &[end], &[])?,
        vec![Vec::<f64>::new()]
    );
    assert!(matches!(
        engine.price_surface(&template, &market, &[start.add_days(-1)?], &strikes),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn european_heston_surface_resolves_startup_grid_cutoff() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let short = start.add_micros(23)?;
    let next = start.add_micros(24)?;
    let expiries = [short, next, end, short];
    let market = context(0.3, -0.7);
    let template = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let analytic = AnalyticHestonEuropeanEngine::default();
    let strikes = [100.0];
    let rows = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len(), "expiry row count");
    assert_eq!(rows[0], rows[3]);
    for ((expiry, row), tolerance) in expiries
        .into_iter()
        .zip(&rows)
        .zip([1e-8, 1e-8, 0.005, 1e-8])
    {
        assert_eq!(row.len(), strikes.len(), "strike quote count at {expiry:?}");
        let call = EuropeanOption::new(OptionType::Call, 100.0, start, expiry)?;
        let expected = analytic.price(&call, &market)?;
        assert!(
            (row[0] - expected).abs() < tolerance,
            "{expiry:?}: {} vs {expected}",
            row[0]
        );
    }
    assert!(rows[0][0] < rows[1][0]);
    Ok(())
}

#[test]
fn european_heston_surface_recovers_from_a_shared_grid_failure() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let short = start.add_days(7)?;
    let market = context(0.3, -0.7);
    let template = EuropeanOption::new(OptionType::Put, 120.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let rows = engine.price_surface(&template, &market, &[end, short, end], &[120.0])?;
    let analytic = AnalyticHestonEuropeanEngine::default();
    let short_put = EuropeanOption::new(OptionType::Put, 120.0, start, short)?;
    let expected = [
        analytic.price(&template, &market)?,
        analytic.price(&short_put, &market)?,
    ];
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2], rows[0]);
    for (row, (reference, tolerance)) in rows.iter().zip(expected.into_iter().zip([5e-4, 1e-8])) {
        assert_eq!(row.len(), 1);
        assert!(
            (row[0] - reference).abs() < tolerance,
            "{} vs {reference}",
            row[0]
        );
    }
    Ok(())
}

#[test]
fn american_surface_matches_scalar_expiries_and_preserves_order() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -0.7);
    let template = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let expiries = [end, start, start.add_days(30)?, start.add_days(90)?, end];
    let strikes = [110.0, 90.0, 100.0, 90.0];
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let rows = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len());
    assert_eq!(rows[0], rows[4]);
    assert_eq!(rows[1], [10.0, 0.0, 0.0, 0.0]);
    for (&expiry, row) in expiries.iter().zip(rows) {
        assert_eq!(row.len(), strikes.len());
        assert_eq!(row[1].to_bits(), row[3].to_bits());
        let option = template.replace(kiyosi::VanillaOptionChanges {
            expiry_time: Some(expiry),
            ..Default::default()
        })?;
        let strip = engine.price_strikes(&option, &market, &strikes)?;
        assert_eq!(strip.len(), strikes.len(), "independent strike quote count");
        for (value, reference) in row.into_iter().zip(strip) {
            assert!(
                (value - reference).abs() < 0.003,
                "{expiry:?}: {value} vs {reference}"
            );
        }
    }
    Ok(())
}

#[test]
fn automatic_american_surface_uses_an_independent_mesh_for_short_tenors() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let short = start.add_micros(1_000_000)?;
    let mid = start.add_days(90)?;
    let market = context(0.3, -0.7);
    let model = market
        .model_parameters()
        .as_heston()?
        .replace(kiyosi::HestonParameterChanges {
            dividend_yield: Some(0.0.into()),
            ..Default::default()
        })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let call = AmericanOption::new(OptionType::Call, 100.0, start, end)?;
    let european = EuropeanOption::new(OptionType::Call, 100.0, start, short)?;
    let reference = AnalyticHestonEuropeanEngine::default().price(&european, &market)?;
    for expiries in [&[short, end][..], &[short, mid, end][..]] {
        let rows = engine.price_surface(&call, &market, expiries, &[100.0])?;
        assert!(
            (rows[0][0] - reference).abs() < 1e-6,
            "{} vs {reference}",
            rows[0][0]
        );
    }
    Ok(())
}

#[test]
fn heston_finite_difference_with_recurring_calendar_rates() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(364)?;
    let curve = RateTermStructure::bounded_flat_with_calendar(
        0.05,
        start,
        end,
        TradingCalendar::weekdays(),
    )?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: curve.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.3,
        correlation: -0.7,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 256,
        variance_step_count: 96,
        time_step_count: 52,
        ..Default::default()
    })?;
    let value = engine.price(&option, &market)?;
    let expected = AnalyticHestonEuropeanEngine::default().price(&option, &market)?;
    assert!((value - expected).abs() < 0.001, "{value} vs {expected}");
    Ok(())
}

#[test]
fn heston_strike_batches_match_independent_prices_in_input_order() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -0.7);
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let strikes = [110.0, 90.0, 100.0, 90.0];
    let calls = engine.price_strikes(&call, &market, &strikes)?;
    let puts = engine.price_strikes(&put, &market, &strikes)?;
    assert_eq!(calls.len(), strikes.len(), "call quote count");
    assert_eq!(puts.len(), strikes.len(), "put quote count");
    for ((strike, actual_call), actual_put) in strikes.into_iter().zip(calls).zip(puts) {
        let call = EuropeanOption::new(OptionType::Call, strike, start, end)?;
        let put = AmericanOption::new(OptionType::Put, strike, start, end)?;
        let reference = AnalyticHestonEuropeanEngine::default().price(&call, &market)?;
        assert!(
            (actual_call - reference).abs() < 2e-3,
            "{strike}: {actual_call} != {reference}"
        );
        let reference = engine.price(&put, &market)?;
        assert!(
            (actual_put - reference).abs() < 2e-4,
            "{strike}: {actual_put} != {reference}"
        );
    }
    assert_eq!(
        engine.price_strikes(&call, &market, &[])?,
        Vec::<f64>::new()
    );
    assert!(matches!(
        engine.price_strikes(&call, &market, &[90.0, 0.0]),
        Err(Error::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn heston_strike_batch_quotes_duplicate_fallback_strikes_once() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -0.7).replace(kiyosi::PricingContextChanges {
        spot_price: Some(1e-155),
        ..Default::default()
    })?;
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 1_000,
        variance_step_count: 300,
        time_step_count: 300,
        ..Default::default()
    })?;
    // Normalizing spot by the strike produces a subnormal grid query.
    let single = engine.price(&call, &market)?;
    let batch = engine.price_strikes(&call, &market, &[100.0; 14])?;
    assert_eq!(batch, vec![single; 14]);
    Ok(())
}

#[test]
fn heston_strike_batch_retries_quotes_rejected_by_its_shared_grid() -> kiyosi::Result<()> {
    let start = dates().0;
    let end = start.add_days(30)?;
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.0125,
        long_run_variance: 0.059,
        mean_reversion_speed: 3.9,
        vol_of_vol: 0.79,
        correlation: -0.63,
    })?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 100,
        variance_step_count: 30,
        time_step_count: 60,
        ..Default::default()
    })?;
    let call = EuropeanOption::new(OptionType::Call, 115.0, start, end)?;
    let wing = engine.price(&call, &market)?;
    assert!(wing > 0.0);
    let batch = engine.price_strikes(&call, &market, &[115.0, 40.0, 115.0])?;
    assert_eq!(batch.len(), 3);
    assert_eq!(batch[0].to_bits(), wing.to_bits());
    assert_eq!(batch[2].to_bits(), wing.to_bits());
    let deep_call = EuropeanOption::new(OptionType::Call, 40.0, start, end)?;
    let reference = AnalyticHestonEuropeanEngine::default().price(&deep_call, &market)?;
    assert!(
        (batch[1] - reference).abs() < 1e-6,
        "{} vs {reference}",
        batch[1]
    );
    Ok(())
}

#[test]
fn absorbing_heston_preserves_quoted_forward_payoffs() -> kiyosi::Result<()> {
    use kiyosi::{HestonParameterInputs, PricingContextChanges, engines::FiniteDifferenceEngine};

    let (start, end) = dates();
    let strike = 1e17;
    let spot = 1.2e17;
    let model = HestonParameters::new(HestonParameterInputs {
        risk_free_rate: RateTermStructure::new(start, vec![end], vec![0.75])?.into(),
        dividend_yield: RateTermStructure::new(start, vec![end], vec![0.625])?.into(),
        initial_variance: 0.0,
        long_run_variance: 0.0,
        mean_reversion_speed: 1.0,
        vol_of_vol: 0.3,
        correlation: 0.0,
    })?;
    let context = PricingContext::new(model, spot, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let spots = [spot - 16.0, spot, spot + 16.0];
    for (direction, expected) in [
        (OptionType::Call, [0.0, 0.0, 10.0]),
        (OptionType::Put, [10.0, 0.0, 0.0]),
    ] {
        let option = EuropeanOption::new(direction, strike, start, end)?;
        let saved = engine.solve(&option, &context, spots[0]..=spots[2])?;
        for (spot, expected) in spots.into_iter().zip(expected) {
            let shifted = context.replace(PricingContextChanges {
                spot_price: Some(spot),
                ..Default::default()
            })?;
            for actual in [engine.price(&option, &shifted)?, saved.price(spot)?] {
                assert!((actual - expected).abs() < 1e-12, "{spot}: {actual}");
            }
        }
    }
    Ok(())
}

fn context(xi: f64, correlation: f64) -> PricingContext {
    PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.05.into(),
            dividend_yield: 0.02.into(),
            initial_variance: 0.04,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: xi,
            correlation,
        })
        .unwrap(),
        100.0,
        dates().0,
    )
    .unwrap()
}

#[test]
fn heston_grid_resolves_low_integrated_variance() -> kiyosi::Result<()> {
    use kiyosi::engines::FiniteDifferenceEngine;

    let start = Date::new(2025, 1, 6)?.start_of_day();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.04.into(),
        dividend_yield: 0.01.into(),
        initial_variance: 0.005_f64.powi(2),
        long_run_variance: 0.005_f64.powi(2),
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.0,
        correlation: -0.7,
    })?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    for (days, spot, tolerance) in [(1, 100.0, 1.5e-5), (365, 96.0, 3.5e-4)] {
        let contract = EuropeanOption::new(OptionType::Call, 100.0, start, start.add_days(days)?)?;
        let market = PricingContext::new(model.clone(), spot, start)?;
        let expected = AnalyticHestonEuropeanEngine::default().price(&contract, &market)?;
        let saved = engine.solve(&contract, &market, spot - 0.01..=spot + 0.01)?;
        for actual in [engine.price(&contract, &market)?, saved.price(spot)?] {
            assert!(
                (actual - expected).abs() < tolerance,
                "{days}d: {actual} != {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn rejects_oversized_heston_workspace_before_pricing() {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 4_000,
        variance_step_count: 4_000,
        time_step_count: 1,
        ..Default::default()
    })
    .unwrap();
    let contract = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let market = context(0.3, -0.7);
    assert!(matches!(
        engine.price(&contract, &market),
        Err(Error::InvalidInput(_))
    ));
    let expired = market
        .replace(kiyosi::PricingContextChanges {
            valuation_time: Some(end),
            ..Default::default()
        })
        .unwrap();
    assert!(engine.price(&contract, &expired).unwrap().abs() < 1e-14);
}

#[test]
fn single_row_heston_workspace_includes_asset_axis_buffers() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 7_000_000,
        time_step_count: 1,
        ..Default::default()
    })?;
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let model = context(0.0, 0.0).model_parameters().as_heston()?.replace(
        kiyosi::HestonParameterChanges {
            initial_variance: Some(1e6),
            ..Default::default()
        },
    )?;
    // The automatic domain overflows before allocation if the workspace check regresses.
    let market = PricingContext::new(model, 100.0, start)?;
    assert!(matches!(
        engine.price(&option, &market),
        Err(Error::InvalidInput(message)) if message.contains("workspace")
    ));
    Ok(())
}

#[test]
fn heston_workspace_includes_off_grid_curve_knots() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let curve = RateTermStructure::new(start, vec![start.add_days(1)?, end], vec![0.999, 0.95])?;
    let model = context(0.3, -0.7).model_parameters().as_heston()?.replace(
        kiyosi::HestonParameterChanges {
            risk_free_rate: Some(curve.into()),
            ..Default::default()
        },
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 3,
        variance_step_count: 2_003_246,
        time_step_count: 44,
        // Stop before the large allocation if the workspace check regresses.
        variance_upper_boundary: Some(0.01),
        ..Default::default()
    })?;
    let result = engine.price(&option, &market);
    assert!(
        matches!(&result, Err(Error::InvalidInput(message)) if message.contains("workspace")),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn heston_grid_rejects_oversized_rollback_before_pricing() {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 1000,
        variance_step_count: 200,
        time_step_count: 100_000,
        ..Default::default()
    })
    .unwrap();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    assert!(matches!(
        engine.price(&option, &context(0.3, -0.7)),
        Err(Error::InvalidInput(message)) if message.contains("rollback")
    ));
}

#[test]
fn vanilla_defaults_match_independent_references_and_exercise_bounds() {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let correlated = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 0.2,
        vol_of_vol: 1.0,
        correlation: -0.9,
    })
    .unwrap();
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let put = EuropeanOption::new(OptionType::Put, 100.0, start, end).unwrap();
    let parity = 100.0 * ((-0.02_f64).exp() - (-0.05_f64).exp());
    // QuantLib Gatheral/Lobatto European references and an HV American put reference.
    for (ctx, call_reference, american_put_reference) in [
        (
            context(0.3, -0.7),
            9.011_278_407_541_74,
            Some(6.450_555_006_874_128),
        ),
        (context(0.9, -0.7), 7.783_760_588_260_141, None),
        (
            PricingContext::new(correlated, 100.0, start).unwrap(),
            6.256_279_042_682_394,
            None,
        ),
    ] {
        let call_price = engine.price(&call, &ctx).unwrap();
        let put_price = engine.price(&put, &ctx).unwrap();
        for (actual, reference) in [
            (call_price, call_reference),
            (put_price, call_reference - parity),
        ] {
            assert!(
                (actual - reference).abs() <= 0.001 + 1e-4 * reference.abs(),
                "{actual} vs {reference}"
            );
        }
        assert!((call_price - put_price - parity).abs() < 2e-4);
        if let Some(reference) = american_put_reference {
            let call = AmericanOption::new(OptionType::Call, 100.0, start, end).unwrap();
            let put = AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap();
            let american_call = engine.price(&call, &ctx).unwrap();
            let american_put = engine.price(&put, &ctx).unwrap();
            assert!(american_call >= call_price - 1e-8);
            assert!(american_put >= put_price);
            assert!((american_put - reference).abs() < 0.001 + 1e-4 * reference);
        }
    }
}

#[test]
fn american_heston_put_converges_as_time_steps_double() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let market = context(0.3, -0.7);
    let price = |time_step_count| {
        FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
            time_step_count,
            ..Default::default()
        })?
        .price(&put, &market)
    };
    let (coarse, medium, fine) = (price(100)?, price(200)?, price(400)?);
    assert!(
        (fine - medium).abs() < (medium - coarse).abs(),
        "{coarse}, {medium}, {fine}"
    );
    Ok(())
}

#[test]
fn american_heston_call_without_dividends_matches_analytic_european_price() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let model = context(0.3, -0.7).model_parameters().as_heston()?.replace(
        kiyosi::HestonParameterChanges {
            dividend_yield: Some(0.0.into()),
            ..Default::default()
        },
    )?;
    let market = PricingContext::new(model, 100.0, start)?;
    let american = AmericanOption::new(OptionType::Call, 100.0, start, end)?;
    let european = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let actual = FiniteDifferenceHestonVanillaEngine::default().price(&american, &market)?;
    let expected = AnalyticHestonEuropeanEngine::default().price(&european, &market)?;
    assert!(
        (actual - expected).abs() <= 0.001 + 1e-4 * expected,
        "{actual} vs {expected}"
    );
    Ok(())
}

#[test]
fn american_call_is_worth_intrinsic_value_in_the_exercise_region() {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let call = AmericanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.03.into(),
        dividend_yield: 0.1.into(),
        initial_variance: 0.04,
        long_run_variance: 0.04,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.3,
        correlation: -0.7,
    })
    .unwrap();
    let ctx = PricingContext::new(model, 200.0, start).unwrap();
    assert!((engine.price(&call, &ctx).unwrap() - 100.0).abs() < 1e-10);
}

#[test]
fn deterministic_variance_path_and_absorbing_zero_are_priced() {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.02.into(),
        initial_variance: 0.01,
        long_run_variance: 0.09,
        mean_reversion_speed: 1.5,
        vol_of_vol: 0.0,
        correlation: 1.0,
    })
    .unwrap();
    let ctx = PricingContext::new(model, 100.0, start).unwrap();
    let reference = AnalyticHestonEuropeanEngine::default()
        .price(&call, &ctx)
        .unwrap();
    assert!((engine.price(&call, &ctx).unwrap() - reference).abs() < 0.002);
    let zero = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.05.into(),
        dividend_yield: 0.2.into(),
        initial_variance: 0.0,
        long_run_variance: 0.0,
        mean_reversion_speed: 0.0,
        vol_of_vol: 0.9,
        correlation: -1.0,
    })
    .unwrap();
    let ctx = PricingContext::new(zero, 30.0, start).unwrap();
    let american = AmericanOption::new(
        OptionType::Put,
        100.0,
        start,
        Date::new(2028, 1, 1).unwrap().start_of_day(),
    )
    .unwrap();
    let optimum = (5.0_f64 / 6.0).ln() / -0.15;
    let expected = 100.0 * (-0.05 * optimum).exp() - 30.0 * (-0.2 * optimum).exp();
    assert!((engine.price(&american, &ctx).unwrap() - expected).abs() < 1e-12);
    assert!(expected > 70.0);
    for (side, risk, dividend) in [
        (OptionType::Call, 1e-18, 0.0),
        (OptionType::Put, 0.0, 1e-18),
    ] {
        let model = HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: risk.into(),
            dividend_yield: dividend.into(),
            initial_variance: 0.0,
            long_run_variance: 0.0,
            mean_reversion_speed: 1.0,
            vol_of_vol: 0.3,
            correlation: 0.0,
        })
        .unwrap();
        let ctx = PricingContext::new(model, 1e18, start).unwrap();
        let option = EuropeanOption::new(side, 1e18, start, end).unwrap();
        assert!((engine.price(&option, &ctx).unwrap() - 1.0).abs() < 1e-12);
    }
    for xi in [1e-8, 1e-200] {
        let price = engine.price(&call, &context(xi, -0.7)).unwrap();
        assert!((price - 9.227_005_508_154_036).abs() < 0.002);
    }
}

#[test]
fn zero_variance_can_restart_and_correlation_endpoints_are_supported() {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    for (v0, theta, kappa, rho) in [
        (0.04, 0.04, 1.5, -1.0),
        (0.04, 0.04, 1.5, 1.0),
        (0.0, 0.04, 1.5, -0.7),
        (0.04, 0.04, 0.0, -0.7),
        (0.04, 0.0, 1.5, -0.7),
    ] {
        let model = HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.05.into(),
            dividend_yield: 0.02.into(),
            initial_variance: v0,
            long_run_variance: theta,
            mean_reversion_speed: kappa,
            vol_of_vol: 0.3,
            correlation: rho,
        })
        .unwrap();
        let ctx = PricingContext::new(model, 100.0, start).unwrap();
        let reference = AnalyticHestonEuropeanEngine::default()
            .price(&option, &ctx)
            .unwrap();
        let actual = FiniteDifferenceHestonVanillaEngine::default()
            .price(&option, &ctx)
            .unwrap();
        assert!(
            (actual - reference).abs() <= 0.001 + 1e-4 * reference,
            "v0={v0}, theta={theta}, kappa={kappa}, rho={rho}: {actual} != {reference}"
        );
    }
}

#[test]
fn node_curves_keep_optimal_exercise_under_negative_rates() {
    let (start, end) = dates();
    let middle = Date::new(2025, 7, 1).unwrap().start_of_day();
    let risk = RateTermStructure::new(start, vec![middle, end], vec![0.1_f64.exp(), 1.0]).unwrap();
    for xi in [0.0, 0.3] {
        let model = HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: risk.clone().into(),
            dividend_yield: 0.0.into(),
            initial_variance: 0.04,
            long_run_variance: 0.04,
            mean_reversion_speed: 1.5,
            vol_of_vol: xi,
            correlation: -0.7,
        })
        .unwrap();
        let ctx = PricingContext::new(model, 0.01, start).unwrap();
        let put = AmericanOption::new(OptionType::Put, 100.0, start, end).unwrap();
        let expected = 100.0 * risk.factor(start, middle).unwrap() - 0.01;
        let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
            time_step_count: 31,
            ..Default::default()
        })
        .unwrap();
        assert!((engine.price(&put, &ctx).unwrap() - expected).abs() < 0.001);
    }
}

#[test]
fn expiry_and_validation_order_preserve_input_state() {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let saved = engine.settings();
    let ctx = context(0.3, -0.7)
        .replace(kiyosi::PricingContextChanges {
            spot_price: Some(110.0),
            valuation_time: Some(end),
            ..Default::default()
        })
        .unwrap();
    assert!((engine.price(&option, &ctx).unwrap() - 10.0).abs() < 1e-12);
    let bsm = PricingContext::new(
        kiyosi::BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
        110.0,
        end,
    )
    .unwrap();
    assert!(matches!(
        engine.price(&option, &bsm),
        Err(Error::UnsupportedOperation(_))
    ));
    let after = ctx
        .replace(kiyosi::PricingContextChanges {
            valuation_time: Some(Date::new(2026, 1, 2).unwrap().start_of_day()),
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        engine.price(&option, &after),
        Err(Error::InvalidInput(_))
    ));
    let bad = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        variance_upper_boundary: Some(0.04),
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        bad.price(&option, &context(0.3, -0.7)),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(engine.settings(), saved);
    assert!((ctx.spot_price() - 110.0).abs() < 1e-12);
}

#[test]
fn coarse_wide_asset_grid_keeps_heston_price_within_payoff_bounds() {
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, end).unwrap();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 3,
        variance_step_count: 3,
        time_step_count: 1,
        asset_upper_boundary: Some(1e308),
        ..Default::default()
    })
    .unwrap();
    let actual = engine.price(&option, &context(0.3, -0.7)).unwrap();
    let discounted_spot = 100.0 * (-0.02_f64).exp();
    assert!(actual > 0.0 && actual <= discounted_spot, "price={actual}");
}

#[test]
fn explicit_heston_grid_rejects_calls_above_discounted_spot() -> kiyosi::Result<()> {
    use kiyosi::engines::FiniteDifferenceEngine;

    let (start, _) = dates();
    let option = EuropeanOption::new(OptionType::Call, 5.0, start, start.add_days(1825)?)?;
    let market = PricingContext::new(
        HestonParameters::new(kiyosi::HestonParameterInputs {
            risk_free_rate: 0.05.into(),
            dividend_yield: 0.02.into(),
            initial_variance: 1.0,
            long_run_variance: 1.0,
            mean_reversion_speed: 1.5,
            vol_of_vol: 0.3,
            correlation: -0.9,
        })?,
        100.0,
        start,
    )?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 40,
        variance_step_count: 20,
        time_step_count: 40,
        asset_upper_boundary: Some(10_000.0),
        ..Default::default()
    })?;
    let saved_price = engine
        .solve(&option, &market, 99.0..=101.0)
        .and_then(|saved| saved.price(100.0));
    for price in [engine.price(&option, &market), saved_price] {
        assert!(matches!(price, Err(Error::NonConvergence(_))), "{price:?}");
    }
    assert!(matches!(
        engine.price_strikes(&option, &market, &[5.0, 6.0]),
        Err(Error::NonConvergence(_))
    ));
    Ok(())
}

#[test]
fn numerical_failure_is_distinct_from_invalid_model_inputs() {
    let (start, end) = dates();
    let model = HestonParameters::new(kiyosi::HestonParameterInputs {
        risk_free_rate: 0.0.into(),
        dividend_yield: 0.0.into(),
        initial_variance: 2000.0,
        long_run_variance: 2000.0,
        mean_reversion_speed: 0.0,
        vol_of_vol: 0.0,
        correlation: 0.0,
    })
    .unwrap();
    let ctx = PricingContext::new(model, 1e200, start).unwrap();
    let put = EuropeanOption::new(OptionType::Put, 1e-200, start, end).unwrap();
    let reference = AnalyticHestonEuropeanEngine::default()
        .price(&put, &ctx)
        .unwrap();
    assert!(reference > 0.9e-200);
    assert!(matches!(
        FiniteDifferenceHestonVanillaEngine::default().price(&put, &ctx),
        Err(Error::ComputationFailure(_))
    ));
}

#[test]
fn refined_tail_price_retains_relative_accuracy() {
    let start = dates().0;
    let option = EuropeanOption::new(
        OptionType::Put,
        70.0,
        start,
        Date::new(2025, 1, 31).unwrap().start_of_day(),
    )
    .unwrap();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 1200,
        variance_step_count: 200,
        time_step_count: 100,
        ..Default::default()
    })
    .unwrap();
    // Independent QuantLib 1.43 Gatheral/Lobatto, as in the analytic Heston tail scenario.
    let reference = 3.105_513_031_411_244e-6;
    let price = engine.price(&option, &context(0.3, -0.7)).unwrap();
    assert!(
        (price / reference - 1.0).abs() < 0.01,
        "{price} != {reference}"
    );
}

#[test]
fn settings_and_unsupported_sensitivities_have_structured_errors() {
    for settings in [
        HestonFiniteDifferenceSettings {
            asset_step_count: 2,
            ..Default::default()
        },
        HestonFiniteDifferenceSettings {
            variance_step_count: 2,
            ..Default::default()
        },
        HestonFiniteDifferenceSettings {
            time_step_count: 0,
            ..Default::default()
        },
        HestonFiniteDifferenceSettings {
            variance_upper_boundary: Some(f64::NAN),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            FiniteDifferenceHestonVanillaEngine::new(settings),
            Err(Error::InvalidInput(_))
        ));
    }
    let (start, end) = dates();
    let option = EuropeanOption::new(OptionType::Put, 100.0, start, end).unwrap();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 100,
        variance_step_count: 25,
        time_step_count: 50,
        ..Default::default()
    })
    .unwrap();
    let result = engine
        .price_with_greeks(&option, &context(0.3, -0.7), GreeksRequest::new([]))
        .unwrap();
    assert_eq!(result.status(Greek::Delta), GreekStatus::NotRequested);
    assert!(result.values().iter().all(Option::is_none));
}

#[test]
fn american_heston_dense_curves_preserve_price_and_bound_boundary_work() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 40,
        variance_step_count: 3,
        time_step_count: 1,
        ..Default::default()
    })?;
    let option = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let market = |count: i32, perturbation: f64, dividend: f64| -> kiyosi::Result<PricingContext> {
        let times = (1..=count)
            .map(|j| start.add_micros(31_536_000_000_000 * i64::from(j) / i64::from(count)))
            .collect::<kiyosi::Result<_>>()?;
        let factors = (1..=count)
            .map(|j| {
                (-0.05 * f64::from(j) / f64::from(count) - perturbation * f64::from(j % 2)).exp()
            })
            .collect();
        let curve = RateTermStructure::new(start, times, factors)?;
        PricingContext::new(
            HestonParameters::new(kiyosi::HestonParameterInputs {
                risk_free_rate: curve.into(),
                dividend_yield: dividend.into(),
                initial_variance: 0.04,
                long_run_variance: 0.04,
                mean_reversion_speed: 1.5,
                vol_of_vol: 0.3,
                correlation: -0.7,
            })?,
            100.0,
            start,
        )
    };
    let flat = engine.price(&option, &market(2000, 0.0, 0.02)?)?;
    let perturbed = engine.price(&option, &market(2000, 0.000_005, 0.02)?)?;
    assert!(
        flat > 0.0 && (perturbed - flat).abs() < 0.002,
        "{perturbed} != {flat}"
    );
    let dense = engine.price(&option, &market(6000, 0.000_005, 0.02)?)?;
    assert!((dense - flat).abs() < 0.002, "{dense} != {flat}");
    let indexed = engine.price(&option, &market(6000, 0.000_02, 0.02)?)?;
    assert!((indexed - flat).abs() < 0.01, "{indexed} != {flat}");
    assert!(matches!(
        engine.price(&option, &market(6000, 0.000_02, 0.2)?),
        Err(Error::InvalidInput(message)) if message.contains("exercise boundary")
    ));
    Ok(())
}

#[test]
fn fixed_heston_strike_batches_preserve_boundary_and_payoff_order() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let strikes = [110.0, 90.0, 100.0, 90.0];
    let call = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let put = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    for market in [context(0.3, -0.7), context(0.0, 0.0)] {
        let calls = engine.price_strikes(&call, &market, &strikes)?;
        let puts = engine.price_strikes(&put, &market, &strikes)?;
        assert_eq!(calls.len(), strikes.len(), "call quote count");
        assert_eq!(puts.len(), strikes.len(), "put quote count");
        assert_eq!(calls[1], calls[3]);
        assert_eq!(puts[1], puts[3]);
        for ((strike, c), p) in strikes.into_iter().zip(calls).zip(puts) {
            let call = EuropeanOption::new(OptionType::Call, strike, start, end)?;
            let put = AmericanOption::new(OptionType::Put, strike, start, end)?;
            let scalar_call = engine.price(&call, &market)?;
            let scalar_put = engine.price(&put, &market)?;
            assert!(
                (c - scalar_call).abs() < 0.002,
                "{strike}: {c} vs {scalar_call}"
            );
            assert!(
                (p - scalar_put).abs() < 0.002,
                "{strike}: {p} vs {scalar_put}"
            );
        }
        assert!(matches!(
            engine.price_strikes(&call, &market, &[90.0, 400.0]),
            Err(Error::InvalidInput(_))
        ));
    }
    Ok(())
}

#[test]
fn fixed_heston_strike_batches_quote_strikes_above_twice_spot() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.0, 0.0);
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let call = |strike| EuropeanOption::new(OptionType::Call, strike, start, end);
    let low = engine.price(&call(250.0)?, &market)?;
    let high = engine.price(&call(300.0)?, &market)?;
    assert!(low > high && high > 0.0);
    let template = call(100.0)?;
    for (strikes, expected) in [([300.0, 250.0], [high, low]), ([250.0, 250.0], [low, low])] {
        let prices = engine.price_strikes(&template, &market, &strikes)?;
        assert_eq!(prices, expected);
        assert_eq!(
            engine.price_surface(&template, &market, &[end], &strikes)?,
            [prices]
        );
    }
    Ok(())
}

#[test]
fn dense_fixed_heston_batch_resolves_the_full_strike_range() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let market = context(0.3, -0.7);
    let strikes: Vec<_> = (0..64).map(|i| 85.0 + 30.0 * f64::from(i) / 63.0).collect();
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 256,
        variance_step_count: 64,
        time_step_count: 128,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    for direction in [OptionType::Call, OptionType::Put] {
        let option = EuropeanOption::new(direction, 100.0, start, end)?;
        let expected =
            AnalyticHestonEuropeanEngine::default().price_strikes(&option, &market, &strikes)?;
        let actual = engine.price_strikes(&option, &market, &strikes)?;
        assert_eq!(actual.len(), strikes.len());
        assert_eq!(expected.len(), strikes.len(), "analytic quote count");
        for ((strike, actual), expected) in strikes.iter().zip(actual).zip(expected) {
            assert!(
                (actual - expected).abs() < 0.002,
                "{direction:?} strike {strike}: {actual} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn dense_european_surface_fits_the_indexed_payoff_work_budget() -> kiyosi::Result<()> {
    let (start, _) = dates();
    let end = start.add_days(1600)?;
    let expiries = (90..=1600)
        .map(|day| start.add_days(day))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    let strikes = (0..700)
        .map(|i| 95.0 + f64::from(i) / 70.0)
        .collect::<Vec<_>>();
    let template = EuropeanOption::new(OptionType::Call, 100.0, start, end)?;
    let market = context(0.3, -0.7);
    let engine = FiniteDifferenceHestonVanillaEngine::new(HestonFiniteDifferenceSettings {
        asset_step_count: 64,
        variance_step_count: 16,
        time_step_count: 1600,
        asset_upper_boundary: Some(400.0),
        ..Default::default()
    })?;
    let surface = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(surface.len(), expiries.len());
    for (&expiry, row) in expiries.iter().zip(&surface) {
        assert_eq!(row.len(), strikes.len(), "strike quote count at {expiry:?}");
    }
    let selected = engine.price_surface(&template, &market, &[expiries[0], end], &strikes)?;
    assert_eq!(selected.len(), 2, "selected expiry row count");
    for (index, expected) in [0, expiries.len() - 1].into_iter().zip(selected) {
        assert_eq!(
            expected.len(),
            strikes.len(),
            "selected expiry strike count"
        );
        for (&price, expected) in surface[index].iter().zip(expected) {
            assert!((price - expected).abs() < 1e-9);
        }
    }
    Ok(())
}

#[test]
fn dated_american_expiry_tiles_match_independent_strips() -> kiyosi::Result<()> {
    let (start, end) = dates();
    let mut terms = context(0.3, -0.7).model_parameters().as_heston()?.clone();
    let curve = RateTermStructure::new(start, vec![start.add_days(150)?, end], vec![0.98, 0.945])?;
    terms = terms.replace(kiyosi::HestonParameterChanges {
        risk_free_rate: Some(curve.into()),
        ..Default::default()
    })?;
    let market = PricingContext::new(terms, 100.0, start)?;
    let template = AmericanOption::new(OptionType::Put, 100.0, start, end)?;
    let engine = FiniteDifferenceHestonVanillaEngine::default();
    let strikes = [110.0, 90.0, 100.0, 90.0];
    let expiries = [
        end,
        start.add_days(280)?,
        start.add_days(290)?,
        start.add_days(300)?,
        start.add_days(310)?,
        start.add_days(320)?,
        start.add_days(330)?,
        start.add_days(340)?,
        end,
    ];
    let rows = engine.price_surface(&template, &market, &expiries, &strikes)?;
    assert_eq!(rows.len(), expiries.len(), "expiry row count");
    assert_eq!(rows[0], rows[8]);
    for (&expiry, row) in expiries.iter().zip(rows) {
        assert_eq!(row.len(), strikes.len(), "strike quote count");
        assert_eq!(row[1].to_bits(), row[3].to_bits());
        let option = AmericanOption::new(OptionType::Put, 100.0, start, expiry)?;
        let strip = engine.price_strikes(&option, &market, &strikes)?;
        assert_eq!(strip.len(), strikes.len(), "independent strike quote count");
        for (value, reference) in row.into_iter().zip(strip) {
            assert!(
                (value - reference).abs() < 0.003,
                "{expiry:?}: {value} vs {reference}"
            );
        }
    }
    Ok(())
}
