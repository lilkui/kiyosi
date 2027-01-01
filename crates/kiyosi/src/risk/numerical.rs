use crate::{
    BlackScholesMertonParameterChanges, Greek, GreeksRequest, NumericalShiftSettings,
    PricingContext, PricingContextChanges, PricingEngine, PricingResult, Result, Timestamp,
    instruments::OptionContract,
};

#[expect(
    clippy::float_cmp,
    reason = "Exact equality verifies a representably symmetric finite-difference stencil."
)]
pub(crate) fn symmetric_shift(value: f64, requested: f64) -> f64 {
    // Round the leg farther from zero first, where floating-point spacing is coarser.
    let value = value.abs();
    let shift_at = |bump| (value + bump) - value;
    let shift = shift_at(requested);
    if !shift.is_finite() || shift <= 0.0 {
        return 0.0;
    }
    let symmetric = |shift| value - (value - shift) == shift;
    if symmetric(shift) {
        return shift;
    }
    // A rounding tie can make the requested bump asymmetric by one increment.
    [
        libm::nextafter(requested, 0.0),
        libm::nextafter(requested, f64::INFINITY),
    ]
    .into_iter()
    .map(shift_at)
    .find(|&shift| shift.is_finite() && shift > 0.0 && symmetric(shift))
    .unwrap_or(0.0)
}

#[expect(
    clippy::float_cmp,
    reason = "Exact equality checks that the wider terminal spot stencil is symmetric."
)]
pub(crate) fn expiry_greeks(
    option: &impl OptionContract,
    context: &PricingContext,
    settings: NumericalShiftSettings,
    mut result: PricingResult,
    price: impl Fn(&PricingContext) -> Result<f64>,
) -> Result<PricingResult> {
    if result.requested() == GreeksRequest::new([]) {
        return Ok(result);
    }
    if context.valuation_time() != option.expiry_time() {
        return Ok(if option.at_spot_discontinuity(context, 0.0) {
            result
        } else {
            result.with_unavailable_stencils(GreeksRequest::new([Greek::Delta, Greek::Gamma]))
        });
    }
    settings.validate()?;
    let request = GreeksRequest::new(
        Greek::ALL
            .into_iter()
            .filter(|&greek| result.requested().has(greek) && result.supported().has(greek)),
    );
    // Terminal payments are independent of volatility and discount rates.
    for greek in [Greek::Vega, Greek::Volga, Greek::Rho, Greek::DividendRho] {
        result.set(request, greek, 0.0)?;
    }
    if !option.at_spot_discontinuity(context, 0.0) {
        result = result.with_unavailable_stencils(GreeksRequest::new([
            Greek::Delta,
            Greek::Gamma,
            Greek::Speed,
            Greek::Vanna,
            Greek::Zomma,
        ]));
    }
    let spot = context.spot_price();
    let h = symmetric_shift(spot, settings.spot_shift_at(spot));
    if h <= 0.0 || spot <= h || option.at_spot_discontinuity(context, h) {
        return Ok(result);
    }
    for greek in [Greek::Vanna, Greek::Zomma] {
        result.set(request, greek, 0.0)?;
    }
    if [Greek::Delta, Greek::Gamma, Greek::Speed]
        .into_iter()
        .any(|g| request.has(g))
    {
        let two_h = 2.0 * h;
        let speed_available = request.has(Greek::Speed)
            && two_h.is_finite()
            && spot > two_h
            && symmetric_shift(spot, two_h) == two_h
            && !option.at_spot_discontinuity(context, two_h);
        if let Some(delta) = option.linear_expiry_delta(spot) {
            result.set(request, Greek::Delta, delta)?;
            result.set(request, Greek::Gamma, 0.0)?;
            if speed_available {
                result.set(request, Greek::Speed, 0.0)?;
            }
            return Ok(result);
        }
        let shifted_price = |spot| {
            price(&context.replace(PricingContextChanges {
                spot_price: Some(spot),
                ..Default::default()
            })?)
        };
        let up = shifted_price(spot + h)?;
        let down = shifted_price(spot - h)?;
        let center = result.price();
        result.set(request, Greek::Delta, (up - down) / h / 2.0)?;
        result.set(
            request,
            Greek::Gamma,
            ((up - center) - (center - down)) / h / h,
        )?;
        if speed_available {
            let up2 = shifted_price(spot + two_h)?;
            let down2 = shifted_price(spot - two_h)?;
            result.set(
                request,
                Greek::Speed,
                ((up2 - up) - (up - down) + (down - down2)) / h / h / two_h,
            )?;
        }
    }
    Ok(result)
}

/// Computes BSM numerical price sensitivities for scalar engines.
///
/// Heston and local volatility return [`crate::Error::UnsupportedOperation`]. For local volatility, use
/// [`crate::FiniteDifferenceVanillaEngine::price_with_greeks`] for delta and gamma
/// computed directly with the local-volatility surface held fixed.
///
/// At expiry, supported spot Greeks use terminal-payoff stencils. Vega, volga,
/// rho and dividend rho are zero; vanna and zomma are zero where spot derivatives
/// exist. Theta, charm and color are absent. Stencils crossing terminal kinks
/// or product events are unavailable. Automatic terminal spot bumps use the smaller
/// of 0.01 spot units and 1% of spot for every engine, including American Monte Carlo.
///
/// Automatic volatility bumps are capped at half the current volatility; explicit bumps retain their size.
/// Uses rounded symmetric absolute bumps; collapsed, asymmetric or nonpositive
/// stencils have [`crate::GreekStatus::StencilUnavailable`]. A derivative undefined
/// at the valuation, such as a terminal payoff kink or zero-volatility boundary,
/// retains [`crate::GreekStatus::Undefined`].
/// Time rolls stay within permitted valuation dates, curve coverage and neighboring knots, with
/// right-hand differences at knots. Automatic time bumps start at one day, are capped at one
/// eighth of the remaining life, and use a one-sided difference close to a boundary
/// to limit roundoff. Bumps are halved down to one microsecond when needed
/// to avoid observations or changes in the deterministic payoff branch. Automatic bumps are
/// unavailable in the final microsecond before expiry. An explicit
/// bump that crosses one of these boundaries leaves the time Greek unavailable.
/// Rate stencils are unavailable when the engine's applicability check or pricing
/// returns [`crate::Error::UnsupportedOperation`] for a bumped market.
/// Other bumped pricing errors fail the request.
/// Returns unscaled partial derivatives in the units documented by [`Greek`].
/// Volatility and rates use decimals; valuation time uses Actual/365 Fixed years.
/// Dividend rho shifts the dividend curve in parallel using `settings.rate_shift`.
/// American Monte Carlo uses the exercise grid on both sides of a rate stencil
/// that crosses its terminal-sampling boundary.
/// Rate stencils preserve deterministic payoff branches for digitals, barriers,
/// range accruals, autocallable notes and accumulators, including fixings before
/// variance starts.
/// Time stencils preserve deterministic exercise and fixing outcomes for vanilla,
/// digital, Asian, barrier, autocallable, accumulator and range-accrual contracts.
/// Charm and color check the spot stencil at each shifted valuation,
/// including expiry. Smooth terminal spot stencils can use the paired scalar
/// fallback when native derivatives are unavailable.
/// [`crate::EuropeanOption`], [`crate::DigitalOption`] and [`crate::AmericanOption`] expose their inclusive
/// life through [`OptionContract`]. Rust checks engine and instrument compatibility at compile time.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`](crate::Error::InvalidInput) for invalid bumps,
/// and [`Error::ComputationFailure`](crate::Error::ComputationFailure)
/// for non-finite prices or derivatives. Propagates engine and bumped-context errors.
///
/// # Examples
///
/// ```rust
/// use kiyosi::{AnalyticDigitalEngine, BlackScholesMertonParameters, Date,
///     DigitalOption, OptionType, PricingContext, Greek, GreeksRequest, numerical_greeks};
/// # fn main() -> kiyosi::Result<()> {
/// let start = Date::new(2025, 1, 1)?.start_of_day();
/// let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0,
///     start, Date::new(2026, 1, 1)?.start_of_day())?;
/// let context = PricingContext::new(
///     BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
/// let result = numerical_greeks(&AnalyticDigitalEngine, &option, &context,
///     GreeksRequest::new([Greek::Delta]), Default::default())?;
/// assert!(result.require(Greek::Delta)? > 0.0);
/// # Ok(()) }
/// ```
pub fn numerical_greeks<I: OptionContract, E: PricingEngine<I> + ?Sized>(
    engine: &E,
    option: &I,
    context: &PricingContext,
    request: GreeksRequest,
    settings: NumericalShiftSettings,
) -> Result<PricingResult> {
    let _sampling = crate::engines::monte_carlo::RequestCache::new();
    let _growth = crate::engines::monte_carlo::AmericanPathCache::for_greeks(request);
    context.bsm_parameters()?;
    engine.validate_applicability(context)?;
    settings.validate()?;
    let settings = NumericalShiftSettings {
        spot_shift: Some(settings.spot_shift.unwrap_or_else(|| {
            if context.valuation_time() == option.expiry_time() {
                settings.spot_shift_at(context.spot_price())
            } else {
                engine.default_spot_shift(option, context)
            }
        })),
        ..settings
    };
    let prepared = engine.prepare_request()?;
    if let Some(prepared) = &prepared {
        prepared.validate_applicability(context)?;
    }
    let seed = std::cell::Cell::new(None);
    let native = |scenario: &PricingContext, _| {
        let (price, used_seed) = match &prepared {
            Some(prepared) => prepared.price_numerical_scenario(option, context, scenario)?,
            None => engine.price_numerical_scenario(option, context, scenario)?,
        };
        if used_seed.is_some() {
            seed.set(used_seed);
        }
        PricingResult::new(price)
    };
    complete_greeks_with_pair(
        option,
        context,
        request,
        settings,
        false,
        native(context, request)?,
        native,
        |scenario| match &prepared {
            Some(prepared) => prepared.validate_applicability(scenario),
            None => engine.validate_applicability(scenario),
        },
        |high, low, _| {
            let prices = match &prepared {
                Some(prepared) => prepared.price_numerical_pair(option, high, low)?,
                None => engine.price_numerical_pair(option, high, low)?,
            };
            prices
                .map(|[high, low]| Ok((PricingResult::new(high)?, PricingResult::new(low)?)))
                .transpose()
        },
    )
    .map(|result| result.with_seed(seed.get()))
}

pub(crate) fn time_stencil(
    option: &impl OptionContract,
    context: &PricingContext,
    settings: NumericalShiftSettings,
) -> Result<Option<(Timestamp, Timestamp)>> {
    let time = context.valuation_time();
    let model = context.bsm_parameters()?;
    let mut lower = option
        .valuation_start()
        .unwrap_or(crate::Date::new(-32767, 1, 1)?.start_of_day());
    let mut upper = option.expiry_time();
    for curve in [model.risk_free_curve(), model.dividend_curve()] {
        if let Some(reference) = curve.reference_time() {
            lower = lower.max(reference);
        }
        if let Some(last) = curve.max_time() {
            upper = upper.min(last);
        }
        let nodes = curve.rate_change_nodes();
        let split = nodes.partition_point(|&node| node <= time);
        lower = lower.max(nodes[..split].last().copied().unwrap_or(lower));
        upper = upper.min(nodes.get(split).copied().unwrap_or(upper));
    }
    let radius = settings.time_shift_micros()?;
    let window_start = time.add_micros(-radius.min(lower.micros_until(time).max(0)))?;
    let window_end = time.add_micros(radius.min(time.micros_until(upper).max(0)))?;
    for boundary in model
        .variance_time_convention()
        .transitions(window_start, window_end)?
    {
        if boundary <= time {
            lower = lower.max(boundary);
        } else {
            upper = upper.min(boundary);
        }
    }
    let mut before_width = lower.micros_until(time);
    let mut after_width = time.micros_until(upper);
    let mut shift = radius.min(lower.micros_until(upper).max(0));
    if settings.time_shift.is_none() {
        // Near expiry the price is far from linear in time, so keep the stencil away from it.
        let remaining = time.micros_until(option.expiry_time());
        if remaining <= 1 {
            return Ok(None);
        }
        shift = shift.min((remaining / 8).max(1));
        // Avoid amplifying spot-difference noise with a tiny central time step.
        let wider = shift.min(before_width.max(after_width));
        if before_width.min(after_width) > 0 && before_width.min(after_width) < wider / 64 {
            shift = wider / 8;
            if before_width < after_width {
                before_width = 0;
            } else {
                after_width = 0;
            }
        }
    }
    if before_width > 0 && after_width > 0 {
        shift = shift.min(before_width).min(after_width);
    }
    let initial_shift = shift;
    loop {
        let before = time.add_micros(-shift.min(before_width))?;
        let after = time.add_micros(shift.min(after_width))?;
        if before != after && option.time_stencil_available(context, before, after) {
            return Ok(Some((before, after)));
        }
        if settings.time_shift.is_some() || shift <= 1 {
            return Ok(None);
        }
        // Deterministic payoffs need a centered step near a change in payout.
        if !crate::engines::deterministic::enabled(context)
            && shift <= initial_shift / 64
            && before < time
            && time < after
        {
            let step = shift * 8;
            for (left, right) in [
                (time, time.add_micros(step)?),
                (time.add_micros(-step)?, time),
            ] {
                if option.time_stencil_available(context, left, right) {
                    return Ok(Some((left, right)));
                }
            }
        }
        shift /= 2;
    }
}

pub(crate) fn complete_greeks(
    option: &impl OptionContract,
    context: &PricingContext,
    request: GreeksRequest,
    settings: NumericalShiftSettings,
    native_spot_greeks: bool,
    result: PricingResult,
    native: impl Fn(&PricingContext, GreeksRequest) -> Result<PricingResult>,
) -> Result<PricingResult> {
    complete_greeks_with_pair(
        option,
        context,
        request,
        settings,
        native_spot_greeks,
        result,
        native,
        |_| Ok(()),
        |_, _, _| Ok(None),
    )
}

pub(crate) fn greek_scenarios(
    option: &impl OptionContract,
    context: &PricingContext,
    request: GreeksRequest,
    shifts: NumericalShiftSettings,
    rate_applicability: impl Fn(&PricingContext) -> Result<()>,
) -> Result<Vec<PricingContext>> {
    let scenarios = std::cell::RefCell::new(vec![context.clone()]);
    let zero = PricingResult::new(0.0)?;
    let record = |scenario: &PricingContext| {
        let mut scenarios = scenarios.borrow_mut();
        if !scenarios.contains(scenario) {
            scenarios.push(scenario.clone());
        }
        zero.clone()
    };
    // Visit the actual numerical stencils so planning uses the same shifts and
    // availability checks as pricing.
    complete_greeks_with_pair(
        option,
        context,
        request,
        shifts,
        false,
        zero.clone(),
        |scenario, _| Ok(record(scenario)),
        rate_applicability,
        |high, low, _| Ok(Some((record(high), record(low)))),
    )?;
    Ok(scenarios.into_inner())
}

#[expect(
    clippy::float_cmp,
    clippy::too_many_arguments,
    reason = "Explicit stencil inputs and an optional engine-specific evaluator for spot pairs."
)]
pub(crate) fn complete_greeks_with_pair(
    option: &impl OptionContract,
    context: &PricingContext,
    request: GreeksRequest,
    settings: NumericalShiftSettings,
    native_spot_greeks: bool,
    mut result: PricingResult,
    native: impl Fn(&PricingContext, GreeksRequest) -> Result<PricingResult>,
    rate_applicability: impl Fn(&PricingContext) -> Result<()>,
    scenario_pair: impl Fn(
        &PricingContext,
        &PricingContext,
        GreeksRequest,
    ) -> Result<Option<(PricingResult, PricingResult)>>,
) -> Result<PricingResult> {
    result = result.with_request(request, GreeksRequest::all());
    // Entry points validate shifts before any fallible preparation.
    let p0 = result.price();
    let available = GreeksRequest::new(Greek::ALL.into_iter().filter(|&g| result.get(g).is_some()));
    let time = context.valuation_time();
    if time == option.expiry_time() {
        return expiry_greeks(option, context, settings, result, |context| {
            Ok(native(context, GreeksRequest::new([]))?.price())
        });
    }
    let want = |g| request.has(g) && !available.has(g);
    if !Greek::ALL.into_iter().any(want) || option.all_greeks_unavailable(context) {
        return Ok(result);
    }
    let model = context.bsm_parameters()?;
    let spot = context.spot_price();
    let vol = model.volatility();
    let h = symmetric_shift(spot, settings.spot_shift_at(spot));
    let v = symmetric_shift(vol, settings.volatility_shift_at(vol));
    let spot_ok = [
        Greek::Delta,
        Greek::Gamma,
        Greek::Speed,
        Greek::Vanna,
        Greek::Zomma,
        Greek::Charm,
        Greek::Color,
    ]
    .into_iter()
    .any(want)
        && h > 0.0
        && spot > h
        && !option.at_spot_discontinuity(context, h);
    let two_h = 2.0 * h;
    let scalar_speed_ok = want(Greek::Speed)
        && spot_ok
        && two_h.is_finite()
        && spot > two_h
        && symmetric_shift(spot, two_h) == two_h
        && !option.at_spot_discontinuity(context, two_h);
    let speed_ok = spot_ok && (native_spot_greeks || scalar_speed_ok);
    let shifted = |spot, volatility, rate_shift, valuation_time| -> Result<PricingContext> {
        let parameters = model.replace(BlackScholesMertonParameterChanges {
            volatility: Some(volatility),
            risk_free_rate: if rate_shift == 0.0 {
                None
            } else {
                Some(model.risk_free_curve().shifted(rate_shift)?.into())
            },
            ..Default::default()
        })?;
        context.replace(PricingContextChanges {
            model_parameters: Some(parameters.into()),
            spot_price: Some(spot),
            valuation_time: Some(valuation_time),
        })
    };
    let price = |s, vol, r, t| -> Result<f64> {
        Ok(native(&shifted(s, vol, r, t)?, GreeksRequest::new([]))?.price())
    };
    let evaluate_pair = |high: &PricingContext,
                         low: &PricingContext,
                         measures|
     -> Result<(PricingResult, PricingResult)> {
        if let Some(results) = scenario_pair(high, low, measures)? {
            return Ok(results);
        }
        Ok((native(high, measures)?, native(low, measures)?))
    };
    let pair = |distance, vol, t, measures| {
        let high = shifted(spot + distance, vol, 0.0, t)?;
        let low = shifted(spot - distance, vol, 0.0, t)?;
        evaluate_pair(&high, &low, measures)
    };
    let spot_samples = |vol, t, center| -> Result<(f64, f64, f64)> {
        let (up, down) = pair(h, vol, t, GreeksRequest::new([]))?;
        Ok((up.price(), center, down.price()))
    };
    let derivatives = |(up, center, down): (f64, f64, f64)| {
        (
            (up - down) / h / 2.0,
            ((up - center) - (center - down)) / h / h,
        )
    };
    let spot_request = |delta, gamma| {
        GreeksRequest::new(
            [Greek::Delta, Greek::Gamma]
                .into_iter()
                .filter(|g| native_spot_greeks && if *g == Greek::Delta { delta } else { gamma }),
        )
    };
    let paired_derivatives = |first_vol,
                              first_time,
                              last_vol,
                              last_time,
                              delta: bool,
                              gamma: bool,
                              prices: Option<(PricingResult, PricingResult)>|
     -> Result<((f64, f64), (f64, f64))> {
        if !native_spot_greeks {
            let (first, last) = if gamma {
                match prices {
                    Some((first, last)) => (first.price(), last.price()),
                    None => (
                        price(spot, first_vol, 0.0, first_time)?,
                        price(spot, last_vol, 0.0, last_time)?,
                    ),
                }
            } else {
                (p0, p0)
            };
            return Ok((
                derivatives(spot_samples(first_vol, first_time, first)?),
                derivatives(spot_samples(last_vol, last_time, last)?),
            ));
        }
        let measures = spot_request(delta, gamma);
        let (first, last) = match prices {
            Some(prices) => prices,
            None => evaluate_pair(
                &shifted(spot, first_vol, 0.0, first_time)?,
                &shifted(spot, last_vol, 0.0, last_time)?,
                measures,
            )?,
        };
        let native_delta = first.get(Greek::Delta).zip(last.get(Greek::Delta));
        let native_gamma = first.get(Greek::Gamma).zip(last.get(Greek::Gamma));
        let missing_delta = delta && native_delta.is_none();
        let missing_gamma = gamma && native_gamma.is_none();
        // Both legs must use scalar stencils when either lacks the native derivative.
        let (first, last) = if missing_delta || missing_gamma {
            (
                derivatives(spot_samples(first_vol, first_time, first.price())?),
                derivatives(spot_samples(last_vol, last_time, last.price())?),
            )
        } else {
            ((0.0, 0.0), (0.0, 0.0))
        };
        let deltas = native_delta.unwrap_or((first.0, last.0));
        let gammas = native_gamma.unwrap_or((first.1, last.1));
        Ok(((deltas.0, gammas.0), (deltas.1, gammas.1)))
    };
    if spot_ok && (want(Greek::Delta) || want(Greek::Gamma) || (want(Greek::Speed) && speed_ok)) {
        let measures = spot_request(false, want(Greek::Speed) && speed_ok);
        let (high, low) = pair(h, vol, time, measures)?;
        let (up, down) = (high.price(), low.price());
        let (delta, gamma) = derivatives((up, p0, down));
        if want(Greek::Delta) {
            result.set(request, Greek::Delta, delta)?;
        }
        if want(Greek::Gamma) {
            result.set(request, Greek::Gamma, gamma)?;
        }
        if want(Greek::Speed) && speed_ok {
            let speed =
                if let (Some(high), Some(low)) = (high.get(Greek::Gamma), low.get(Greek::Gamma)) {
                    Some((high - low) / h / 2.0)
                } else if scalar_speed_ok {
                    let (up2, down2) = pair(two_h, vol, time, GreeksRequest::new([]))?;
                    let (up2, down2) = (up2.price(), down2.price());
                    Some(((up2 - up) - (up - down) + (down - down2)) / h / h / two_h)
                } else {
                    None
                };
            if let Some(speed) = speed {
                result.set(request, Greek::Speed, speed)?;
            }
        }
    }
    if v > 0.0
        && vol > v
        && (2.0 * v).is_finite()
        && (want(Greek::Vega)
            || want(Greek::Volga)
            || (spot_ok && (want(Greek::Vanna) || want(Greek::Zomma))))
    {
        let measures = spot_request(spot_ok && want(Greek::Vanna), spot_ok && want(Greek::Zomma));
        let prices = if want(Greek::Vega) || want(Greek::Volga) {
            Some(evaluate_pair(
                &shifted(spot, vol + v, 0.0, time)?,
                &shifted(spot, vol - v, 0.0, time)?,
                measures,
            )?)
        } else {
            None
        };
        if let Some((up, down)) = &prices {
            result.set(
                request,
                Greek::Vega,
                (up.price() - down.price()) / (2.0 * v),
            )?;
            result.set(
                request,
                Greek::Volga,
                ((up.price() - p0) - (p0 - down.price())) / v / v,
            )?;
        }
        if spot_ok && (want(Greek::Vanna) || want(Greek::Zomma)) {
            let (high, low) = paired_derivatives(
                vol + v,
                time,
                vol - v,
                time,
                want(Greek::Vanna),
                want(Greek::Zomma),
                prices,
            )?;
            result.set(request, Greek::Vanna, (high.0 - low.0) / (2.0 * v))?;
            result.set(request, Greek::Zomma, (high.1 - low.1) / (2.0 * v))?;
        }
    }
    let has_deterministic_prefix = (want(Greek::Rho) || want(Greek::DividendRho))
        && context.deterministic_until(option.expiry_time())? > time;
    let rate_derivative = |low: &PricingContext, high: &PricingContext, bump| {
        for scenario in [low, high] {
            match rate_applicability(scenario) {
                Err(crate::Error::UnsupportedOperation(_)) => return Ok(None),
                result => result?,
            }
        }
        if has_deterministic_prefix && !option.rate_stencil_available(low, high)? {
            return Ok(None);
        }
        match evaluate_pair(high, low, GreeksRequest::new([])) {
            Ok((high, low)) => Ok(Some((high.price() - low.price()) / (2.0 * bump))),
            Err(crate::Error::UnsupportedOperation(_)) => Ok(None),
            Err(error) => Err(error),
        }
    };
    if want(Greek::Rho) {
        let r = symmetric_shift(model.risk_free_curve().shift_origin(), settings.rate_shift);
        if r > 0.0 && (2.0 * r).is_finite() {
            let low = shifted(spot, vol, -r, time)?;
            let high = shifted(spot, vol, r, time)?;
            if let Some(value) = rate_derivative(&low, &high, r)? {
                result.set(request, Greek::Rho, value)?;
            }
        }
    }
    if want(Greek::DividendRho) {
        let dividend = model.dividend_curve().shift_origin();
        let q = symmetric_shift(dividend, settings.rate_shift);
        if q > 0.0 && (2.0 * q).is_finite() {
            let evaluate = |shift| -> Result<PricingContext> {
                let model = model.replace(BlackScholesMertonParameterChanges {
                    dividend_yield: Some(model.dividend_curve().shifted(shift)?.into()),
                    ..Default::default()
                })?;
                context.replace(PricingContextChanges {
                    model_parameters: Some(model.into()),
                    ..Default::default()
                })
            };
            let low = evaluate(-q)?;
            let high = evaluate(q)?;
            if let Some(value) = rate_derivative(&low, &high, q)? {
                result.set(request, Greek::DividendRho, value)?;
            }
        }
    }
    if want(Greek::Theta) || want(Greek::Charm) || want(Greek::Color) {
        if let Some((before, after)) = time_stencil(option, context, settings)? {
            let years = before.years_until(after);
            let mut mixed_spot_ok = spot_ok && (want(Greek::Charm) || want(Greek::Color));
            if mixed_spot_ok {
                for at in [before, after] {
                    if at != time && option.at_spot_discontinuity(&shifted(spot, vol, 0.0, at)?, h)
                    {
                        mixed_spot_ok = false;
                        break;
                    }
                }
            }
            let measures = spot_request(
                mixed_spot_ok && want(Greek::Charm),
                mixed_spot_ok && want(Greek::Color),
            );
            let prices = if want(Greek::Theta) {
                let evaluate = |at| {
                    if at == time
                        && Greek::ALL
                            .into_iter()
                            .all(|g| !measures.has(g) || available.has(g))
                    {
                        return Ok(result.clone());
                    }
                    native(&shifted(spot, vol, 0.0, at)?, measures)
                };
                Some((evaluate(after)?, evaluate(before)?))
            } else {
                None
            };
            if let Some((after, before)) = &prices {
                result.set(
                    request,
                    Greek::Theta,
                    (after.price() - before.price()) / years,
                )?;
            }
            if mixed_spot_ok {
                let (first, last) = paired_derivatives(
                    vol,
                    before,
                    vol,
                    after,
                    want(Greek::Charm),
                    want(Greek::Color),
                    prices.map(|(after, before)| (before, after)),
                )?;
                result.set(request, Greek::Charm, (last.0 - first.0) / years)?;
                result.set(request, Greek::Color, (last.1 - first.1) / years)?;
            }
        }
    }
    let spot_undefined = option.at_spot_discontinuity(context, 0.0);
    let unavailable = GreeksRequest::new(Greek::ALL.into_iter().filter(|&greek| {
        let spot_derivative = matches!(
            greek,
            Greek::Delta
                | Greek::Gamma
                | Greek::Speed
                | Greek::Vanna
                | Greek::Zomma
                | Greek::Charm
                | Greek::Color
        );
        let volatility_derivative = matches!(
            greek,
            Greek::Vega | Greek::Volga | Greek::Vanna | Greek::Zomma
        );
        !(spot_derivative && spot_undefined || volatility_derivative && model.volatility() == 0.0)
    }));
    Ok(result.with_unavailable_stencils(unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlackScholesMertonParameters, Date, EuropeanOption, OptionType};

    fn inputs() -> (EuropeanOption, PricingContext) {
        let start = Date::new(2025, 1, 1).unwrap().start_of_day();
        let end = Date::new(2026, 1, 1).unwrap().start_of_day();
        (
            EuropeanOption::new(OptionType::Call, 2.0, start, end).unwrap(),
            PricingContext::new(
                BlackScholesMertonParameters::new(0.05, 0.02, 0.2).unwrap(),
                2.0,
                start,
            )
            .unwrap(),
        )
    }

    #[test]
    fn native_greeks_return_without_repricing() {
        let (option, context) = inputs();
        let request = GreeksRequest::new([Greek::Delta]);
        let mut central = PricingResult::new(4.0).unwrap();
        central.set(request, Greek::Delta, 1.0).unwrap();
        let result = complete_greeks(
            &option,
            &context,
            request,
            Default::default(),
            true,
            central,
            |_, _| panic!("native result already satisfies the request"),
        )
        .unwrap();
        assert_eq!(result.price(), 4.0);
        assert_eq!(result.require(Greek::Delta).unwrap(), 1.0);
    }

    #[test]
    fn combined_greeks_share_bumped_prices_and_preserve_scalar_fallbacks() -> Result<()> {
        let (option, context) = inputs();
        let context = context.replace(PricingContextChanges {
            valuation_time: Some(context.valuation_time().add_days(2)?),
            ..Default::default()
        })?;
        for native_spot_greeks in [false, true] {
            for available in [false, true] {
                for expected in [
                    &[
                        (Greek::Vega, 1.6),
                        (Greek::Volga, 8.0),
                        (Greek::Vanna, 1.6),
                        (Greek::Zomma, 0.8),
                    ][..],
                    &[
                        (Greek::Theta, 4.0),
                        (Greek::Charm, 4.0),
                        (Greek::Color, 2.0),
                    ][..],
                ] {
                    let request = GreeksRequest::new(expected.iter().map(|&(greek, _)| greek));
                    let calls = std::cell::Cell::new(0);
                    let evaluate = |context: &PricingContext, measures| {
                        calls.set(calls.get() + 1);
                        let spot = context.spot_price();
                        let weight = context.bsm_parameters()?.volatility().powi(2)
                            + option
                                .effective_time()
                                .years_until(context.valuation_time());
                        let mut result = PricingResult::new(spot * spot * weight)?;
                        if available {
                            result.set(measures, Greek::Delta, 2.0 * spot * weight)?;
                            result.set(measures, Greek::Gamma, 2.0 * weight)?;
                        }
                        Ok(result)
                    };
                    let central = evaluate(&context, request)?;
                    calls.set(0);
                    let result = complete_greeks(
                        &option,
                        &context,
                        request,
                        NumericalShiftSettings {
                            spot_shift: Some(0.25),
                            volatility_shift: Some(0.125),
                            ..Default::default()
                        },
                        native_spot_greeks,
                        central,
                        evaluate,
                    )?;
                    assert_eq!(
                        calls.get(),
                        if native_spot_greeks && available {
                            2
                        } else {
                            6
                        }
                    );
                    for &(greek, expected) in expected {
                        assert!((result.require(greek)? - expected).abs() < 1e-10);
                    }
                    assert_eq!(result.get(Greek::Delta), None);
                    assert_eq!(result.get(Greek::Gamma), None);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn speed_reuses_bumped_prices_with_native_gamma_and_scalar_fallbacks() {
        let (option, context) = inputs();
        let request = GreeksRequest::new([Greek::Speed]);
        let shifts = NumericalShiftSettings {
            spot_shift: Some(0.25),
            ..Default::default()
        };
        for native_spot_greeks in [false, true] {
            for available_legs in [0, 1, 2] {
                let calls = std::cell::Cell::new(0);
                let result = complete_greeks(
                    &option,
                    &context,
                    request,
                    shifts,
                    native_spot_greeks,
                    PricingResult::new(8.0).unwrap(),
                    |bumped, measures| {
                        calls.set(calls.get() + 1);
                        let spot = bumped.spot_price();
                        let mut result = PricingResult::new(spot.powi(3))?;
                        if available_legs == 2 || available_legs == 1 && spot > context.spot_price()
                        {
                            result.set(measures, Greek::Gamma, 6.0 * spot)?;
                        }
                        Ok(result)
                    },
                )
                .unwrap();
                assert_eq!(
                    calls.get(),
                    if native_spot_greeks && available_legs == 2 {
                        2
                    } else {
                        4
                    }
                );
                assert_eq!(result.price(), 8.0);
                assert_eq!(result.require(Greek::Speed).unwrap(), 6.0);
                assert_eq!(result.get(Greek::Delta), None);
                assert_eq!(result.get(Greek::Gamma), None);
            }
        }
    }

    #[test]
    #[expect(
        clippy::cast_precision_loss,
        reason = "test times and counts are within exact f64 integer precision."
    )]
    fn selected_scalar_greeks_match_polynomial_derivatives() {
        let (option, context) = inputs();
        let context = context
            .replace(PricingContextChanges {
                model_parameters: Some(
                    BlackScholesMertonParameters::new(0.125, 0.0, 0.5)
                        .unwrap()
                        .into(),
                ),
                valuation_time: Some(Date::new(2025, 1, 3).unwrap().start_of_day()),
                ..Default::default()
            })
            .unwrap();
        for request in [
            GreeksRequest::new([Greek::Volga]),
            GreeksRequest::new([Greek::DividendRho]),
            GreeksRequest::new([Greek::Vega, Greek::Volga]),
            GreeksRequest::new([Greek::Vega, Greek::Volga, Greek::Vanna, Greek::Zomma]),
            GreeksRequest::new([Greek::Theta, Greek::Charm, Greek::Color]),
            GreeksRequest::all(),
        ] {
            let evaluate = |context: &PricingContext, _| {
                let days = option
                    .effective_time()
                    .micros_until(context.valuation_time()) as f64
                    / 86_400_000_000.0;
                let spot = context.spot_price();
                let model = context.bsm_parameters()?;
                PricingResult::new(
                    spot.powi(3) * (1.0 + model.volatility().powi(2))
                        + spot.powi(2) * days
                        + model.flat_risk_free_rate()?
                        + 3.0 * model.flat_dividend_yield()?,
                )
            };
            let result = complete_greeks(
                &option,
                &context,
                request,
                NumericalShiftSettings {
                    spot_shift: Some(0.25),
                    volatility_shift: Some(0.125),
                    rate_shift: 0.125,
                    time_shift: Some(std::time::Duration::from_secs(86_400)),
                },
                false,
                evaluate(&context, request).unwrap(),
                evaluate,
            )
            .unwrap();
            assert_eq!(result.price(), 18.125);
            for (greek, expected) in [
                (Greek::Delta, 23.078_125),
                (Greek::Gamma, 19.0),
                (Greek::Speed, 7.5),
                (Greek::Vega, 8.0),
                (Greek::Volga, 16.0),
                (Greek::Vanna, 12.0625),
                (Greek::Zomma, 12.0),
                (Greek::Theta, 1.46e+3),
                (Greek::Charm, 1.46e+3),
                (Greek::Color, 7.3e+2),
                (Greek::Rho, 1.0),
                (Greek::DividendRho, 3.0),
            ] {
                if request.has(greek) {
                    assert!((result.require(greek).unwrap() - expected).abs() < 1e-12);
                } else {
                    assert_eq!(result.get(greek), None);
                }
            }
        }
    }

    #[test]
    fn missing_native_gamma_falls_back_to_scalar_derivatives() {
        let (option, context) = inputs();
        let request = GreeksRequest::new([Greek::Zomma]);
        let evaluate = |context: &PricingContext, _| {
            PricingResult::new(
                context.spot_price().powi(2) * context.bsm_parameters()?.volatility().powi(2),
            )
        };
        let result = complete_greeks(
            &option,
            &context,
            request,
            NumericalShiftSettings {
                spot_shift: Some(0.25),
                volatility_shift: Some(0.125),
                ..Default::default()
            },
            true,
            evaluate(&context, request).unwrap(),
            evaluate,
        )
        .unwrap();
        assert!((result.require(Greek::Zomma).unwrap() - 0.8).abs() < 1e-12);
        assert_eq!(result.get(Greek::Gamma), None);
    }
}
