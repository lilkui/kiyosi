use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use kiyosi::engines::QuadratureSettings;
use kiyosi::instruments::OptionContract;
use kiyosi::*;

fn date(month: u32, day: u32) -> Timestamp {
    Date::new(2025, month, day).unwrap().start_of_day()
}

fn terms() -> SnowballTerms {
    SnowballTerms::new(
        0.06,
        100.0,
        80.0,
        100.0,
        60.0,
        date(1, 1),
        date(4, 1),
        vec![SnowballObservation::new(date(4, 1), 110.0, 0.0).unwrap()],
        kiyosi::KnockInObservation::EveryTradingDay {
            observation_clock_time: (date(4, 1)).time_of_day(),
        },
        TradingCalendar::weekdays(),
    )
}

fn market(spot: f64, valuation: Timestamp) -> PricingContext {
    PricingContext::new(
        BlackScholesMertonParameters::new(0.04, 0.01, 0.3).unwrap(),
        spot,
        valuation,
    )
    .unwrap()
}

#[test]
fn implied_volatility_rejects_downside_capped_by_either_expiry_barrier() -> Result<()> {
    let start = date(1, 1);
    let end = start.add_days(365)?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = QuadratureAutocallableEngine::default();
    for (knock_in_level, knock_out_level, maturity_coupon_rate) in [
        (90.0, 75.0, 0.06),
        (90.0, 80.0, 0.06),
        (90.0, 85.0, 0.06),
        (75.0, 110.0, -0.2),
        (80.0, 110.0, -0.2),
        (85.0, 110.0, -0.2),
    ] {
        let note = SnowballOption::new(SnowballTerms {
            lower_strike: 80.0,
            knock_in_level,
            maturity_coupon_rate,
            knock_in_observation: KnockInObservation::AtExpiry,
            expiry_time: end,
            autocall_observations: vec![SnowballObservation::new(end, knock_out_level, -0.2)?],
            ..terms()
        })?;
        if knock_in_level.min(knock_out_level) > 80.0 {
            assert!(engine.price(&note, &context)? > 0.8);
            continue;
        }
        for lower in [0.0, 0.1] {
            let result = implied_volatility(
                &engine,
                &note,
                &context,
                0.8,
                ImpliedVolatilitySettings::new(lower, 0.5),
            );
            assert!(
                matches!(result, Err(Error::UnsupportedOperation(_))),
                "{result:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn daily_knock_in_can_recover_above_the_cap_until_the_last_fixing() -> Result<()> {
    let end = date(1, 1).add_days(365)?;
    let note = SnowballOption::new(SnowballTerms {
        lower_strike: 80.0,
        knock_in_level: 75.0,
        maturity_coupon_rate: -0.2,
        expiry_time: end,
        autocall_observations: vec![SnowballObservation::new(end, 110.0, -0.2)?],
        barrier_state: Some(AutocallableBarrierState::NoEvent),
        ..terms()
    })?;
    assert!(note.volatility_affects_price(&market(100.0, end.add_days(-2)?)));
    assert!(!note.volatility_affects_price(&market(100.0, end.add_days(-1)?)));
    assert!(note.volatility_affects_price(&market(70.0, end.add_days(-1)?)));
    Ok(())
}

#[test]
fn early_knock_out_preserves_spot_greeks_only_when_redemption_matches_continuation() -> Result<()> {
    let start = date(1, 1);
    let fixing = date(1, 2);
    let expiry = date(4, 1);
    let note = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.0,
        start,
        expiry,
        SnowballObservation::from_columns(&[fixing, expiry], &[100.0, 110.0], &[0.0, 0.0])?,
        TradingCalendar::weekdays(),
    ))?;
    let engine = QuadratureAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
        100.0,
        fixing,
    )?;
    let flat = engine.price_with_greeks(&note, &context, request)?;
    let before = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        100.0,
        start,
    )?;
    let projected = engine.price_with_greeks(&note, &before, request)?;
    let jump = engine.price_with_greeks(&note, &market(100.0, fixing), request)?;
    for greek in [Greek::Delta, Greek::Gamma] {
        assert!(flat.require(greek)?.abs() < 1e-12);
        assert!(projected.require(greek)?.abs() < 1e-12);
        assert_eq!(jump.status(greek), GreekStatus::Undefined);
    }
    Ok(())
}

#[test]
fn expiry_greeks_follow_payoff_on_both_sides_of_knock_out() -> Result<()> {
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    t.maturity_coupon_rate = 0.0;
    let engine = QuadratureAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    let expiry = t.expiry_time;
    let contexts = |spot| -> Result<_> {
        Ok([
            market(spot, expiry),
            PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
                spot,
                date(1, 1),
            )?,
        ])
    };
    let flat = SnowballOption::new(t.clone())?;
    for spot in [109.99, 110.0, 110.01] {
        for context in contexts(spot)? {
            let result = engine.price_with_greeks(&flat, &context, request)?;
            assert!((result.price() - 1.0).abs() < 1e-14);
            assert!(result.require(Greek::Delta)?.abs() < 1e-14);
            assert!(result.require(Greek::Gamma)?.abs() < 1e-14);
        }
    }

    t.maturity_coupon_rate = 0.1;
    let jump = SnowballOption::new(t.clone())?;
    t.maturity_coupon_rate = 0.0;
    t.upper_strike = 110.0;
    t.knock_in_level = 120.0;
    let kink = SnowballOption::new(t)?;
    for note in [jump, kink] {
        for context in contexts(110.0)? {
            let result = engine.price_with_greeks(&note, &context, request)?;
            assert_eq!(result.status(Greek::Delta), GreekStatus::Undefined);
            assert_eq!(result.status(Greek::Gamma), GreekStatus::Undefined);
        }
    }
    Ok(())
}

#[test]
fn projected_expiry_knock_out_uses_prior_daily_knock_in() -> Result<()> {
    let start = date(1, 1);
    let expiry = start.add_days(365)?;
    let note = SnowballOption::new(SnowballTerms {
        expiry_time: expiry,
        maturity_coupon_rate: 0.0,
        upper_strike: 120.0,
        autocall_observations: vec![SnowballObservation::new(expiry, 110.0, 0.0)?],
        ..terms()
    })?;
    // Both paths finish at 110. Only the path starting at 75 knocks in first.
    for spot in [75.0, 90.0] {
        let rate = (110.0_f64 / spot).ln();
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(rate, 0.0, 0.0)?,
            spot,
            start,
        )?;
        assert_eq!(note.at_spot_discontinuity(&context, 0.01), spot < 80.0);
    }
    Ok(())
}

#[test]
fn coincident_downside_strikes_have_zero_spot_greeks_after_knock_in() -> Result<()> {
    let note = SnowballOption::new(SnowballTerms {
        lower_strike: 100.0,
        knock_in_level: 105.0,
        knock_in_observation: KnockInObservation::AtExpiry,
        ..terms()
    })?;
    let engine = QuadratureAutocallableEngine::default();
    let greeks = [Greek::Delta, Greek::Gamma, Greek::Speed];
    for time in [note.expiry_time(), note.effective_time()] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
            100.0,
            time,
        )?;
        let result = engine.price_with_greeks(&note, &context, GreeksRequest::new(greeks))?;
        assert!((result.price() - 1.0).abs() < 1e-14);
        for greek in greeks {
            assert!(
                result.require(greek)?.abs() < 1e-14,
                "{greek:?} at {time:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn deterministic_snowball_greeks_ignore_events_after_redemption() -> Result<()> {
    let redemption = date(2, 3);
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    t.autocall_observations = vec![
        SnowballObservation::new(redemption, 90.0, 0.08)?,
        SnowballObservation::new(date(4, 1), 110.0, 0.08)?,
    ];
    let option = SnowballOption::new(t)?;
    let engine = QuadratureAutocallableEngine::default();
    let payment = 1.0 + 0.08 * date(1, 1).years_until(redemption);
    for valuation in [date(1, 2), redemption] {
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
            110.0,
            valuation,
        )?;
        let result = engine.price_with_greeks(
            &option,
            &context,
            GreeksRequest::new([Greek::Delta, Greek::Gamma, Greek::Rho]),
        )?;
        assert!((result.price() - payment).abs() < 1e-14);
        for greek in [Greek::Delta, Greek::Gamma] {
            assert!(result.require(greek)?.abs() < 1e-12);
        }
        assert!(
            (result.require(Greek::Rho)? + payment * valuation.years_until(redemption)).abs()
                < 1e-9
        );
        let at_barrier = context.replace(PricingContextChanges {
            spot_price: Some(90.0),
            ..Default::default()
        })?;
        let result =
            engine.price_with_greeks(&option, &at_barrier, GreeksRequest::new([Greek::Delta]))?;
        assert_eq!(result.status(Greek::Delta), GreekStatus::Undefined);
    }
    Ok(())
}

#[test]
fn deterministic_snowball_rate_bumps_preserve_redemption() -> Result<()> {
    let start = date(1, 1);
    let expiry = start.add_days(365)?;
    let note = BinarySnowballOption::new(BinarySnowballTerms::new(
        0.06,
        start,
        expiry,
        vec![SnowballObservation::new(expiry, 100.0, 0.12)?],
        TradingCalendar::weekdays(),
    ))?;
    let market = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        100.005,
        start,
    )?;
    let engine = QuadratureAutocallableEngine::default();
    let request = GreeksRequest::new([Greek::Rho, Greek::DividendRho]);
    let crossed = engine.price_with_greeks(&note, &market, request)?;
    for greek in [Greek::Rho, Greek::DividendRho] {
        assert_eq!(crossed.status(greek), GreekStatus::StencilUnavailable);
    }
    let smooth = engine.price_with_greeks_with_settings(
        &note,
        &market,
        request,
        NumericalShiftSettings {
            rate_shift: 1e-5,
            ..Default::default()
        },
    )?;
    assert!((smooth.require(Greek::Rho)? + 1.12).abs() < 1e-9);
    assert_eq!(smooth.require(Greek::DividendRho)?, 0.0);
    Ok(())
}

#[test]
fn deterministic_snowball_stops_scanning_resolved_knock_in_observations() -> Result<()> {
    let calendar_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&calendar_calls);
    let mut t = terms();
    t.calendar = TradingCalendar::new(
        move |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            true
        },
        365,
    )?;
    t.expiry_time = t.effective_time.add_days(3_650)?;
    t.autocall_observations = vec![SnowballObservation::new(t.expiry_time, 120.0, 0.08)?];
    t.barrier_state = Some(AutocallableBarrierState::KnockedIn);
    let note = SnowballOption::new(t)?;
    let outstanding = note.replace(SnowballOptionChanges {
        barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
        ..Default::default()
    })?;
    let model = BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?;
    let valuation = date(1, 2);
    let context = |spot| PricingContext::new(model.clone(), spot, valuation);
    calendar_calls.store(0, Ordering::Relaxed);

    assert!(!note.at_spot_discontinuity(&context(90.0)?, 0.01));
    assert!(note.at_spot_discontinuity(&context(100.0)?, 0.01));
    assert_eq!(calendar_calls.load(Ordering::Relaxed), 0);
    assert!(outstanding.at_spot_discontinuity(&context(80.0)?, 0.01));
    assert_eq!(calendar_calls.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn current_settlement_preserves_strict_knock_in_and_inclusive_knock_out() {
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    t.barrier_state = Some(AutocallableBarrierState::NoEvent);

    t.autocall_observations[0] = t.autocall_observations[0]
        .replace(SnowballObservationChanges {
            coupon_rate: Some(0.08),
            ..Default::default()
        })
        .unwrap();
    let note = SnowballOption::new(t).unwrap();
    let engine = QuadratureAutocallableEngine::default();
    let term = 90.0 / 365.0;
    for (spot, expected) in [
        (60.0, 0.6),
        (70.0, 0.7),
        (80.0, 1.0 + 0.06 * term),
        (110.0, 1.0 + 0.08 * term),
    ] {
        assert!((engine.price(&note, &market(spot, date(4, 1))).unwrap() - expected).abs() < 1e-14);
    }
}

#[test]
fn invalid_terms_and_history_fail_without_changing_the_note() {
    let mut t = terms();
    t.autocall_observations.push(t.autocall_observations[0]);
    assert!(matches!(
        SnowballOption::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let mut t = terms();
    t.lower_strike = 101.0;
    assert!(matches!(
        SnowballOption::new(t).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert!(matches!(
        SnowballObservation::from_columns(&[date(4, 1)], &[], &[0.0]).unwrap_err(),
        Error::InvalidInput(_)
    ));
    let note = SnowballOption::new(terms()).unwrap();
    let engine = QuadratureAutocallableEngine::default();
    assert!(matches!(
        engine.price(&note, &market(100.0, date(1, 2))).unwrap_err(),
        Error::MissingHistory(_)
    ));
    let known = note
        .replace(SnowballOptionChanges {
            barrier_state: Some(Some(AutocallableBarrierState::NoEvent)),
            ..Default::default()
        })
        .unwrap();
    assert!(
        engine
            .price(&known, &market(100.0, date(1, 2)))
            .unwrap()
            .is_finite()
    );
    assert!(matches!(
        engine.price(
            &note
                .replace(SnowballOptionChanges {
                    barrier_state: Some(Some(AutocallableBarrierState::KnockedOut)),
                    ..Default::default()
                })
                .unwrap(),
            &market(100.0, date(1, 1))
        ),
        Err(Error::InvalidInput(_))
    ));
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    t.barrier_state = Some(AutocallableBarrierState::KnockedIn);

    assert!(matches!(
        engine.price(&SnowballOption::new(t).unwrap(), &market(100.0, date(4, 1))),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(note.barrier_state(), None);
}

#[test]
fn terminal_portfolios_preserve_signed_coupons_affine_tails_and_principal() {
    let engine = QuadratureAutocallableEngine::default();
    for principal in [0.25, 1.0] {
        for lower in [0.0, 60.0] {
            for coupon in [-4.0, 0.1] {
                let mut t = terms();
                t.effective_time = date(1, 1);
                t.expiry_time = Date::new(2026, 1, 1).unwrap().start_of_day();
                t.knock_in_observation = KnockInObservation::AtExpiry;
                t.maturity_coupon_rate = 0.0;
                t.knock_in_level = 100.0;
                t.lower_strike = lower;
                t.principal_redemption_ratio = principal;
                t.autocall_observations =
                    SnowballObservation::from_columns(&[t.expiry_time], &[100.0], &[coupon])
                        .unwrap();
                let ctx = market(100.0, date(1, 1));
                let put = |strike| {
                    AnalyticEuropeanEngine
                        .price(
                            &EuropeanOption::new(
                                OptionType::Put,
                                strike,
                                t.effective_time,
                                t.expiry_time,
                            )
                            .unwrap(),
                            &ctx,
                        )
                        .unwrap()
                };
                let digital = DigitalOption::cash_or_nothing(
                    OptionType::Call,
                    100.0,
                    coupon.abs(),
                    t.effective_time,
                    t.expiry_time,
                )
                .unwrap();
                let expected = principal * (-0.04_f64).exp()
                    + coupon.signum() * AnalyticDigitalEngine.price(&digital, &ctx).unwrap()
                    - (put(100.0) - if lower > 0.0 { put(lower) } else { 0.0 }) / 100.0;
                let note = SnowballOption::new(t).unwrap();
                let actual = engine.price(&note, &ctx).unwrap();
                assert!(
                    (actual - expected).abs() < 1e-12,
                    "principal={principal}, lower={lower}, coupon={coupon}, actual={actual}, expected={expected}"
                );
            }
        }
    }
}

#[test]
fn multi_observation_affine_tails_preserve_cash_asset_and_greeks() {
    let engine = QuadratureAutocallableEngine::default();
    let valuation = Timestamp::new(date(1, 2).date(), 12, 0, 0, 0).unwrap();
    let time = 4.5 / 365.0;
    for (principal, rate, dividend) in [(1.0, 0.0, 0.0), (0.25, 0.04, 0.03)] {
        for (mode, history) in [
            (KnockInObservation::AtExpiry, None),
            (
                KnockInObservation::EveryTradingDay {
                    observation_clock_time: kiyosi::TimeOfDay::new(0, 0, 0, 0).unwrap(),
                },
                Some(AutocallableBarrierState::KnockedIn),
            ),
            (
                KnockInObservation::EveryTradingDay {
                    observation_clock_time: kiyosi::TimeOfDay::new(0, 0, 0, 0).unwrap(),
                },
                Some(AutocallableBarrierState::NoEvent),
            ),
        ] {
            let mut t = terms();
            t.expiry_time = date(1, 7);
            t.lower_strike = 0.0;
            t.principal_redemption_ratio = principal;
            t.maturity_coupon_rate = 0.0;
            t.knock_in_observation = mode;

            t.barrier_state = history;

            t.autocall_observations = SnowballObservation::from_columns(
                &[date(1, 3), date(1, 6), date(1, 7)],
                &[110.0; 3],
                &[0.0; 3],
            )
            .unwrap();
            let note = SnowballOption::new(t).unwrap();
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(rate, dividend, 0.2).unwrap(),
                15.0,
                valuation,
            )
            .unwrap();
            // Recovery to the knock-in, cap or knock-out levels is negligible over 4.5 days.
            let delta = (-dividend * time).exp() / 100.0;
            let expected = 15.0 * delta + (principal - 1.0) * (-rate * time).exp();
            let price = engine.price(&note, &context).unwrap();
            assert!(
                (price - expected).abs() < 1e-9,
                "{mode:?}, {history:?}: {price} != {expected}"
            );
            let result = engine
                .price_with_greeks(&note, &context, GreeksRequest::new([Greek::Delta]))
                .unwrap();
            assert_eq!(result.price(), price);
            assert!((result.require(Greek::Delta).unwrap() - delta).abs() < 1e-8);
        }
    }
}

#[test]
fn daily_monitoring_converges_and_prices_recovery_risk() {
    let ctx = market(100.0, date(1, 1));
    let mut prices = Vec::new();
    for mode in [
        KnockInObservation::AtExpiry,
        KnockInObservation::EveryTradingDay {
            observation_clock_time: kiyosi::TimeOfDay::new(0, 0, 0, 0).unwrap(),
        },
    ] {
        let mut t = terms();
        t.knock_in_level = 95.0;
        t.knock_in_observation = mode;

        t.autocall_observations = SnowballObservation::from_columns(
            &[date(2, 3), date(3, 3), date(4, 1)],
            &[110.0, 108.0, 105.0],
            &[0.08; 3],
        )
        .unwrap();
        let note = SnowballOption::new(t).unwrap();
        let values: Vec<_> = [(512, 8.0), (1024, 8.0), (1024, 10.0)]
            .into_iter()
            .map(|(steps, extent)| {
                QuadratureAutocallableEngine::new(QuadratureSettings {
                    asset_step_count: steps,
                    integration_standard_deviations: extent,
                })
                .unwrap()
                .price(&note, &ctx)
                .unwrap()
            })
            .collect();
        assert!((values[0] - values[1]).abs() < 1e-4, "{values:?}");
        assert!((values[1] - values[2]).abs() < 1e-4, "{values:?}");
        prices.push(values[0]);
    }
    assert!(prices[1] < prices[0] - 0.001, "{prices:?}");
}

#[test]
fn greeks_and_volatility_use_public_scalar_analysis_contract() {
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    let note = SnowballOption::new(t).unwrap();
    let ctx = market(103.0, date(1, 1));
    let engine = QuadratureAutocallableEngine::default();
    let result = kiyosi::numerical_greeks(
        &engine,
        &note,
        &ctx,
        GreeksRequest::all(),
        NumericalShiftSettings {
            spot_shift: Some(0.25),
            ..Default::default()
        },
    )
    .unwrap();
    for greek in Greek::ALL {
        assert!(result.get(greek).is_some(), "{greek:?}");
    }
    let solved = implied_volatility(
        &engine,
        &note,
        &ctx,
        result.price(),
        ImpliedVolatilitySettings::new(0.2, 0.4),
    )
    .unwrap();
    assert!((solved - 0.3).abs() < 1e-6);
    assert_eq!(ctx.model_parameters().as_bsm().unwrap().volatility(), 0.3);
    let mut t = terms();
    t.knock_in_observation = KnockInObservation::AtExpiry;
    t.barrier_state = Some(AutocallableBarrierState::NoEvent);

    t.autocall_observations[0] = t.autocall_observations[0]
        .replace(SnowballObservationChanges {
            time: Some(date(2, 3)),
            ..Default::default()
        })
        .unwrap();
    let note = SnowballOption::new(t).unwrap();
    let result = engine
        .price_with_greeks(&note, &market(110.0, date(2, 3)), GreeksRequest::all())
        .unwrap();
    assert!(result.get(Greek::Delta).is_none());
    assert!(result.get(Greek::Theta).is_none());
    assert_eq!(result.get(Greek::Vega), Some(0.0));
    assert_eq!(result.get(Greek::Rho), Some(0.0));
    assert!(matches!(
        implied_volatility(
            &engine,
            &note,
            &market(110.0, date(2, 3)),
            result.price(),
            kiyosi::ImpliedVolatilitySettings::new(0.0, 4.0)
        )
        .unwrap_err(),
        Error::UnsupportedOperation(_)
    ));
}

#[test]
fn prepared_pricing_rebuilds_when_the_calendar_changes_monitoring_dates() {
    let mut t = terms();
    t.expiry_time = date(1, 20);
    t.knock_in_level = 95.0;
    t.autocall_observations = SnowballObservation::from_columns(
        &[date(1, 8), date(1, 20)],
        &[110.0, 105.0],
        &[0.08, 0.08],
    )
    .unwrap();
    let note = SnowballOption::new(t).unwrap();
    let engine = QuadratureAutocallableEngine::new(QuadratureSettings {
        asset_step_count: 128,
        ..Default::default()
    })
    .unwrap();
    let context = market(100.0, date(1, 1));
    let prepared = engine.prepare_request().unwrap().unwrap();
    for calendar in [
        TradingCalendar::weekdays(),
        TradingCalendar::all_days(),
        TradingCalendar::weekdays(),
    ] {
        let note = note
            .replace(SnowballOptionChanges {
                calendar: Some(calendar),
                barrier_state: Some(note.barrier_state()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            prepared.price(&note, &context).unwrap(),
            engine.price(&note, &context).unwrap()
        );
    }
}
