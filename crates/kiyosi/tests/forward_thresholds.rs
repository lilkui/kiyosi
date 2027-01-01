use kiyosi::engines::{FiniteDifferenceEngine, MonteCarloSettings};
use kiyosi::*;

fn settings() -> MonteCarloSettings {
    MonteCarloSettings {
        path_count: 65_536,
        seed: Some(42),
        antithetic: true,
        ..Default::default()
    }
}

fn terminal_binary() -> Result<(BinarySnowballOption, PricingContext, f64)> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let note = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.0,
        start,
        end,
        SnowballObservation::from_columns(&[end], &[96.0], &[0.1])?,
        TradingCalendar::weekdays(),
    ))?;
    // The quoted factors give 95 * (3/4) / (95/128) = 96 exactly.
    let discount = 95.0 / 128.0;
    let rate = RateTermStructure::new(start, vec![end], vec![discount])?;
    let dividend = RateTermStructure::new(start, vec![end], vec![0.75])?;
    let model = BlackScholesMertonParameters::new(rate, dividend, 1e-19)?;
    Ok((
        note,
        PricingContext::new(model, 95.0, start)?,
        discount * 1.05,
    ))
}

fn noon_purchase() -> Result<(Accumulator, PricingContext, f64)> {
    let start = Date::new(2025, 1, 3)?.start_of_day();
    let end = start.add_days(1)?;
    let mut terms = AccumulatorTerms::new(
        128.0,
        200.0,
        1.0,
        2.0,
        start,
        end,
        TimeOfDay::new(12, 0, 0, 0)?,
    );
    terms.knock_out_observation_schedule = Some(ObservationSchedule::new(
        vec![],
        start,
        end,
        &TradingCalendar::weekdays(),
    )?);
    let spot = 127.994_140_625_f64;
    // The noon forward equals the strike. Half of the paths buy two units.
    let discount = (spot / 128.0).powi(2);
    let rate = RateTermStructure::new(start, vec![end], vec![discount])?;
    let model = BlackScholesMertonParameters::new(rate, 0.0, 1e-22)?;
    Ok((
        Accumulator::new(terms)?,
        PricingContext::new(model, spot, start)?,
        1.5 * (spot - 128.0 * discount),
    ))
}

#[test]
fn monte_carlo_keeps_noise_on_both_sides_of_the_forward_barrier() -> Result<()> {
    let (note, context, expected) = terminal_binary()?;
    let engine = MonteCarloAutocallableEngine::new(settings())?;
    let other = note.clone();
    let notes = [&note, &other];
    for price in [
        engine.price(&note, &context)?,
        engine.price_many(&notes, &context)?[0],
        engine.price_many_on_shared_grid(&notes, &context)?[1],
    ] {
        assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
    }
    Ok(())
}

#[test]
fn deterministic_call_accumulator_buys_one_unit_when_the_forward_rounds_to_strike() -> Result<()> {
    let start = Date::new(2025, 1, 5)?.start_of_day();
    let expiry = Timestamp::new(Date::new(2025, 1, 6)?, 12, 0, 0, 0)?;
    let option = Accumulator::new(AccumulatorTerms::new(
        100.010_620_117_187_5,
        130.0,
        1.0,
        2.0,
        start,
        expiry,
        start.time_of_day(),
    ))?;
    let model = BlackScholesMertonParameters::new(0.038_761_369_519_371_3, 0.0, 0.0)?;
    let context = PricingContext::new(model, 100.0, start)?;
    // In decimal arithmetic the Monday fixing is just above strike.
    // One unit settles at noon, worth 100 - strike * exp(-1.5 * rate / 365).
    let expected = 0.005_309_635_680_344_048;
    let engine = FiniteDifferenceAccumulatorEngine::default();
    let saved = engine.solve(&option, &context, 99.0..=101.0)?;
    for price in [engine.price(&option, &context)?, saved.price(100.0)?] {
        assert!((price - expected).abs() < 1e-13, "{price} != {expected}");
    }
    Ok(())
}

#[test]
fn monte_carlo_splits_acceleration_at_the_fixing_forward() -> Result<()> {
    let (option, context, expected) = noon_purchase()?;
    let price = MonteCarloAccumulatorEngine::new(settings())?.price(&option, &context)?;
    assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
    Ok(())
}

#[test]
fn terminal_phoenix_keeps_the_coupon_between_adjacent_barriers() -> Result<()> {
    let start = Date::new(2025, 1, 1)?.start_of_day();
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 1e-16)?,
        100.0,
        start,
    )?;
    let next = f64::from_bits(100.0_f64.to_bits() + 1);
    // Adjacent prices can have adjacent or identical log coordinates.
    for initial in [60.0, 10.0] {
        let note = PhoenixOption::new(PhoenixTerms::new(
            0.1,
            initial,
            70.0,
            initial,
            0.0,
            start,
            end,
            vec![KnockOutObservation::new(end, next)?],
            vec![CouponObservation::new(end, 100.0)?],
            KnockInObservation::AtExpiry,
            TradingCalendar::weekdays(),
        ))?;
        // Both redemptions pay par. The at-forward coupon pays on half the paths.
        let price = QuadratureAutocallableEngine::default().price(&note, &context)?;
        assert!((price - 1.05).abs() < 1e-12, "{initial}: {price}");
    }
    Ok(())
}

#[test]
fn quadrature_splits_terminal_redemption_at_the_forward_barrier() -> Result<()> {
    let (note, context, expected) = terminal_binary()?;
    let price = QuadratureAutocallableEngine::default().price(&note, &context)?;
    assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
    Ok(())
}

#[test]
fn independent_accumulator_fixings_split_acceleration_at_the_noon_forward() -> Result<()> {
    let (option, context, expected) = noon_purchase()?;
    for price in [
        QuadratureAccumulatorEngine::default().price(&option, &context)?,
        FiniteDifferenceAccumulatorEngine::default().price(&option, &context)?,
    ] {
        assert!((price - expected).abs() < 1e-12, "{price} != {expected}");
    }
    Ok(())
}
