use super::barrier::{evaluate_after_prefix, uses_local_diffusion};
use super::{
    Curve, Diffusion, FiniteDifferenceBinaryBarrierEngine, FiniteDifferenceDoubleTouchEngine,
    FiniteDifferenceSettings, Greek, GreeksRequest, NumericalShiftSettings, Payoff, PricingContext,
    PricingEngine, PricingResult, Result, SpatialGrid, TimeGrid, barrier_upper, diffusion,
    local_volatility, payoff::boundary_value, scaled, step, unstable, validate_work,
};
use crate::Timestamp;
use crate::engines::deterministic::{self, BarrierWindow, continuation_context};
use crate::instruments::binary_barrier::{Contract, Settlement};
use crate::instruments::monitoring::validate_life;
use crate::{
    AnalyticDigitalEngine, BinaryBarrierOption, DigitalOption, DoubleTouchOption, ObservationMode,
    SettlementTiming, TouchOption,
};

macro_rules! binary_pricing {
    ($engine:ty, $option:ty) => {
        impl PricingEngine<$option> for $engine {
            fn greek_method(
                &self,
                option: &$option,
                context: &PricingContext,
            ) -> Result<crate::GreekMethod> {
                if uses_exact_expiry_fixing(&option.contract(), context, self.settings) {
                    return Ok(crate::GreekMethod::Numerical);
                }
                local_volatility::greek_method(option, context)
            }

            fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
                local_volatility::validate_model(context)
            }
            fn volatility_affects_price(&self, option: &$option, context: &PricingContext) -> bool {
                let contract = option.contract();
                settlement_through_prefix(&contract, context, &mut None).is_ok_and(
                    |(settlement, window)| match settlement {
                        Settlement::Pending => {
                            !window.hit_discount_is_fixed(contract.monitoring, context)
                                && contract.volatility_affects_pending_price(window.start)
                        }
                        Settlement::AtExpiry => contract.digital.is_some(),
                        Settlement::Value(_) => false,
                    },
                )
            }
            fn price(&self, option: &$option, context: &PricingContext) -> Result<f64> {
                Ok(native(
                    &option.contract(),
                    context,
                    self.settings,
                    GreeksRequest::new([]),
                    Default::default(),
                )?
                .0
                .price())
            }
            fn price_with_greeks_with_settings(
                &self,
                option: &$option,
                context: &PricingContext,
                request: GreeksRequest,
                shifts: crate::NumericalShiftSettings,
            ) -> Result<PricingResult> {
                <Self as PricingEngine<$option>>::validate_applicability(self, context)?;
                let contract = option.contract();
                super::barrier_analysis(
                    option,
                    context,
                    self.settings,
                    request,
                    shifts,
                    |context, settings, request| {
                        native(&contract, context, settings, request, shifts)
                    },
                )
            }
        }
    };
}
binary_pricing!(FiniteDifferenceBinaryBarrierEngine, BinaryBarrierOption);
binary_pricing!(FiniteDifferenceBinaryBarrierEngine, TouchOption);
binary_pricing!(FiniteDifferenceDoubleTouchEngine, DoubleTouchOption);

fn uses_exact_expiry_fixing(
    contract: &Contract<'_>,
    context: &PricingContext,
    settings: FiniteDifferenceSettings,
) -> bool {
    let expiry = contract.monitoring.expiry_time();
    let valuation = context.valuation_time();
    settings.asset_upper_boundary.is_none()
        && settings.scheme != super::FiniteDifferenceScheme::ExplicitEuler
        && contract.upper_barrier.is_none()
        && context.bsm_parameters().is_ok()
        && valuation < expiry
        && contract.monitoring.touch_state() != Some(crate::BarrierTouchState::Touched)
        && (contract.monitoring.future_observation_times(valuation) == [expiry]
            || !contract.monitoring.continuous() && contract.payoff_requires_touch())
}

fn native(
    contract: &Contract<'_>,
    context: &PricingContext,
    settings: FiniteDifferenceSettings,
    request: GreeksRequest,
    shifts: NumericalShiftSettings,
) -> Result<(PricingResult, Option<f64>)> {
    let request = local_volatility::validate_request(context, request)?;
    validate_life(contract.monitoring, context)?;
    let digital = |digital: &DigitalOption, request| {
        Ok(super::native(
            digital,
            Payoff::digital(digital),
            context,
            settings,
            request,
            shifts,
            false,
        )?
        .0)
    };
    let mut asset_upper = None;
    let result = evaluate_contract(
        contract,
        context,
        request,
        shifts,
        BinaryPlan {
            exact_expiry_fixing: uses_exact_expiry_fixing(contract, context, settings),
            window: None,
        },
        uses_local_diffusion(context).then_some(digital),
        |context, request, shifts, forced| {
            let (grid, upper) = diffusion::with_diffusion!(context, |diffusion| solve_grid(
                contract,
                context,
                settings,
                diffusion,
                context.spot_price(),
                forced
            ))?;
            asset_upper = Some(upper);
            grid.evaluate(contract, context, request, shifts)
        },
    )?;
    Ok((result, asset_upper))
}

#[derive(Clone, Copy, PartialEq)]
struct BinaryPlan {
    exact_expiry_fixing: bool,
    window: Option<BarrierWindow>,
}

fn evaluate_contract(
    contract: &Contract<'_>,
    context: &PricingContext,
    request: GreeksRequest,
    shifts: NumericalShiftSettings,
    mut plan: BinaryPlan,
    digital_continuation: Option<
        impl FnOnce(&DigitalOption, GreeksRequest) -> Result<PricingResult>,
    >,
    pending: impl FnOnce(
        &PricingContext,
        GreeksRequest,
        NumericalShiftSettings,
        Option<Timestamp>,
    ) -> Result<PricingResult>,
) -> Result<PricingResult> {
    let expiry = contract.monitoring.expiry_time();
    if deterministic::enabled_until(context, expiry)? {
        return PricingResult::new(deterministic::binary(contract, context)?);
    }
    let (settlement, window) = priced_settlement(contract, context, &mut plan.window)?;
    match settlement {
        Settlement::Value(value) => PricingResult::new(value),
        // A redundant touch must use the same formula on both sides of a spot bump.
        Settlement::AtExpiry if plan.exact_expiry_fixing && contract.payoff_requires_touch() => {
            PricingResult::new(contract.expiry_fixing_price(context)?)
        }
        Settlement::AtExpiry => {
            let spot = context.spot_price();
            if context.valuation_time() == expiry {
                return PricingResult::new(contract.digital.map_or_else(
                    || contract.payout.unwrap_or(spot),
                    |digital| Payoff::digital(digital).value(spot),
                ));
            }
            let Some(digital) = contract.digital else {
                return PricingResult::new(deterministic::touch_value_at_expiry(
                    contract, context,
                )?);
            };
            if let Some(continuation) = digital_continuation {
                let h = crate::risk::numerical::symmetric_shift(spot, shifts.spot_shift_at(spot));
                let request = if contract.spot_discontinuity(context, h) {
                    GreeksRequest::new([])
                } else {
                    request
                };
                return continuation(digital, request);
            }
            PricingResult::new(
                AnalyticDigitalEngine
                    .price(digital, diffusion::analytic_context(context)?.as_ref())?,
            )
        }
        Settlement::Pending if plan.exact_expiry_fixing => {
            PricingResult::new(contract.expiry_fixing_price(context)?)
        }
        Settlement::Pending => evaluate_after_prefix(
            context,
            window.start,
            request,
            shifts,
            |radius| contract.spot_discontinuity(context, radius),
            |context, request, shifts| pending(context, request, shifts, window.forced_by),
        ),
    }
}

fn priced_settlement(
    contract: &Contract<'_>,
    context: &PricingContext,
    cached: &mut Option<BarrierWindow>,
) -> Result<(Settlement, BarrierWindow)> {
    let (settlement, window) = settlement_through_prefix(contract, context, cached)?;
    if let (Settlement::Pending, Some(amount)) = (&settlement, contract.payout) {
        if let Some(value) = super::barrier::forced_pair_price(
            contract.monitoring,
            contract.upper_barrier,
            context,
            window,
            amount,
        )? {
            return Ok((Settlement::Value(value), window));
        }
    }
    Ok((settlement, window))
}

fn settlement_through_prefix(
    contract: &Contract<'_>,
    context: &PricingContext,
    cached: &mut Option<BarrierWindow>,
) -> Result<(Settlement, BarrierWindow)> {
    let prefix = deterministic::barrier_prefix(
        contract.monitoring,
        contract.upper_barrier,
        context,
        contract.timing == SettlementTiming::AtHit,
        cached,
    )?;
    if let Some(hit) = prefix
        .hit
        .filter(|_| contract.timing == SettlementTiming::AtHit)
    {
        return Ok((
            Settlement::Value(hit.discounted_payout(contract.payout)),
            prefix.window,
        ));
    }
    let settlement = contract.settlement_with_state(
        (prefix.prior, prefix.touched, prefix.finished),
        context.spot_price(),
    );
    if let (Settlement::Pending, Some(digital)) = (&settlement, contract.digital) {
        if super::barrier::fixings_preclude_payoff(
            contract.monitoring,
            contract.upper_barrier,
            digital.option_type(),
            digital.strike(),
            context,
            prefix.window.start,
        )? {
            return Ok((Settlement::Value(0.0), prefix.window));
        }
    }
    Ok((settlement, prefix.window))
}

fn solve_grid<D: Diffusion>(
    contract: &Contract<'_>,
    context: &PricingContext,
    settings: FiniteDifferenceSettings,
    diffusion: D,
    minimum_spot: f64,
    forced: Option<Timestamp>,
) -> Result<(BinaryGrid, f64)> {
    let option = contract.monitoring;
    let expiry = option.expiry_time();
    let upper_barrier = contract.upper_barrier;
    let knock_in = option.barrier_type().is_knock_in();
    let at_hit = contract.timing == SettlementTiming::AtHit;
    let spot = context.spot_price();
    let terminal = |asset| {
        contract.digital.map_or_else(
            || contract.payout.unwrap_or(asset),
            |digital| Payoff::digital(digital).value(asset),
        )
    };
    let scheduled = option.observation_mode() == ObservationMode::Scheduled;
    let up = option.barrier_type().is_up();
    let digital_knock_in = knock_in && contract.digital.is_some();
    let local_in = D::LOCAL && digital_knock_in;
    let fixed_upper = if scheduled {
        None
    } else {
        upper_barrier.or(up.then_some(option.barrier_level()))
    };
    let horizon = if let Some(time) = forced {
        time
    } else if scheduled && at_hit {
        option
            .observation_times()
            .last()
            .copied()
            .unwrap_or(option.expiry_time())
    } else {
        expiry
    };
    let time = context.valuation_time().years_until(horizon);
    let (risk, dividend) = diffusion::rate_curves(context, horizon, settings)?;
    let width = super::diffusion_log_width(context, horizon, &risk, &dividend)?;
    let strike = contract
        .digital
        .map_or(option.barrier_level(), DigitalOption::strike);
    let far_barrier = upper_barrier.unwrap_or(option.barrier_level());
    let upper = fixed_upper
        .filter(|_| !local_in)
        .or(settings.asset_upper_boundary)
        .unwrap_or_else(|| barrier_upper(spot, strike, far_barrier, width));
    if (fixed_upper.is_none() || local_in) && upper <= spot.max(strike).max(far_barrier) {
        return Err(super::invalid_grid(
            "finite-difference upper bound must exceed spot and contract levels",
        ));
    }
    let full_lower = super::grid::spot_floor(
        minimum_spot,
        strike.min(option.barrier_level()),
        (1.5 * width).max(std::f64::consts::LN_2),
    );
    let lower = if !scheduled && (!up || upper_barrier.is_some()) {
        option.barrier_level()
    } else {
        full_lower
    };
    let grid_upper = fixed_upper.unwrap_or(upper);
    let mut space = SpatialGrid::new(
        settings.asset_step_count,
        [lower, grid_upper],
        option.barrier_level(),
    )?;
    if settings.scheme != super::FiniteDifferenceScheme::ExplicitEuler {
        space.resolve_barriers(
            [Some(option.barrier_level()), upper_barrier],
            contract.digital.map(DigitalOption::strike),
            time,
            [&risk, &dividend],
            |level| diffusion.sigma(0.0, level),
        )?;
    }
    let times = option.future_observation_times(context.valuation_time());
    let observations = diffusion::observation_times(
        context.valuation_time(),
        horizon,
        &times[..times.partition_point(|&time| time <= horizon)],
    )?;
    let grid = diffusion::time_grid(context, horizon, settings, &risk, &dividend, &observations)?;
    let implicit_fallback = !scheduled
        && upper_barrier.is_some()
        && settings.scheme == super::FiniteDifferenceScheme::Rannacher;
    if !local_in {
        let mut steps =
            grid.rollback_steps(settings.scheme, &observations)? + u64::from(implicit_fallback);
        if digital_knock_in {
            steps += grid.rollback_steps(settings.scheme, &observations)?;
        }
        validate_work(space.count as u64, steps)?;
    }
    let theta = settings.scheme.theta();
    if !D::LOCAL {
        grid.validate_stability(&space, diffusion.sigma(0.0, 0.0), theta, &risk, &dividend)?;
    }
    let knocked = |asset| {
        upper_barrier.is_some_and(|upper| asset >= upper)
            || if up {
                asset >= option.barrier_level()
            } else {
                asset <= option.barrier_level()
            }
    };
    let discount = |current, end| {
        if contract.payout.is_some() {
            risk.log_factor(current, end)
        } else {
            dividend.log_factor(current, end)
        }
    };
    let base = |asset, current| {
        let tau = time - current;
        if tau == 0.0 {
            return terminal(asset);
        }
        let log = discount(current, time);
        if let Some(digital) = contract.digital {
            boundary_value(
                Payoff::digital(digital),
                asset,
                [
                    risk.log_factor(current, time),
                    dividend.log_factor(current, time),
                ],
                diffusion,
                tau,
            )
        } else {
            scaled(contract.payout.unwrap_or(asset), log)
        }
    };
    let hit = |asset, current, event| {
        if contract.digital.is_some() || !knock_in {
            0.0
        } else {
            scaled(
                contract.payout.unwrap_or(asset),
                discount(current, if at_hit { event } else { time }),
            )
        }
    };
    let surviving = |asset| {
        if contract.digital.is_none() && knock_in {
            0.0
        } else {
            terminal(asset)
        }
    };
    let levels: Vec<_> = std::iter::once(option.barrier_level())
        .chain(upper_barrier)
        .collect();
    let breaks: Vec<_> = levels
        .iter()
        .copied()
        .chain(contract.digital.map(DigitalOption::strike))
        .collect();
    let edges = |current, events: bool| {
        let next = observations.get(observations.partition_point(|&event| event < current));
        let value = |asset| {
            if !events {
                return base(asset, current);
            }
            if knocked(asset) && (!scheduled || next.is_some()) {
                hit(asset, current, next.copied().unwrap_or(current))
            } else if contract.digital.is_none() && knock_in {
                0.0
            } else {
                base(asset, current)
            }
        };
        [value(space.asset(0)), value(space.upper)]
    };
    let observe = |values: &mut [f64], current| {
        super::barrier::project_event(
            &space,
            &breaks,
            &levels,
            values,
            upper_barrier.is_none(),
            |asset| knocked(asset).then(|| hit(asset, current, current)),
            |values, asset| space.linear(values, asset),
        );
    };
    let march = |events: bool| -> Result<Vec<f64>> {
        let values: Vec<_> = (0..=space.count)
            .map(|i| {
                super::grid::project_payoff(&space, &breaks, i, |asset| {
                    if !events || forced.is_some() {
                        terminal(asset)
                    } else if (!scheduled || observations.last() == Some(&time)) && knocked(asset) {
                        hit(asset, time, time)
                    } else {
                        surviving(asset)
                    }
                })
            })
            .collect();
        step::march(
            values,
            &space,
            &grid,
            diffusion,
            settings.scheme,
            [&risk, &dividend],
            // Both legs of knock-in parity must restart damping on the same dates.
            &observations,
            implicit_fallback,
            |current| edges(current, events),
            |values, current| {
                if events {
                    observe(values, current);
                }
            },
        )
    };
    let mut values = if local_in {
        local_digital_knock_in(
            contract,
            settings,
            &space,
            &grid,
            diffusion,
            [&risk, &dividend],
            &observations,
            [full_lower, upper],
        )?
    } else {
        march(true)?
    };
    if digital_knock_in && !D::LOCAL {
        for (value, vanilla) in values.iter_mut().zip(march(false)?) {
            *value = vanilla - *value;
        }
    }
    let grid = BinaryGrid {
        grid: super::solution::Grid::new(space, values),
        discount: [risk.log_factor(0.0, time), dividend.log_factor(0.0, time)],
    };
    Ok((grid, upper))
}

#[derive(PartialEq)]
struct BinaryGrid {
    grid: super::solution::Grid,
    discount: [f64; 2],
}
impl BinaryGrid {
    fn evaluate(
        &self,
        contract: &Contract<'_>,
        context: &PricingContext,
        request: GreeksRequest,
        shifts: NumericalShiftSettings,
    ) -> Result<PricingResult> {
        let spot = context.spot_price();
        let sample = self.grid.sample(spot);
        let scale = scaled(
            contract.payout.unwrap_or(spot),
            if contract.payout.is_some() {
                self.discount[0]
            } else {
                self.discount[1]
            },
        );
        let mut result =
            PricingResult::new(crate::numerics::checked_with_scale(sample[0], scale)?)?;
        let h = crate::risk::numerical::symmetric_shift(spot, shifts.spot_shift_at(spot));
        if !contract.spot_discontinuity(context, h) {
            result.set(request, Greek::Delta, sample[1])?;
            result.set(request, Greek::Gamma, sample[2])?;
            if request.has(Greek::Speed) {
                if let Some(speed) = self.grid.speed(spot, h) {
                    result.set(request, Greek::Speed, speed)?;
                }
            }
        }
        Ok(result)
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared grids, diffusion and event inputs"
)]
fn local_digital_knock_in<D: Diffusion>(
    contract: &Contract<'_>,
    settings: FiniteDifferenceSettings,
    space: &SpatialGrid,
    grid: &TimeGrid,
    diffusion: D,
    [risk, dividend]: [&Curve; 2],
    observations: &[f64],
    bounds: [f64; 2],
) -> Result<Vec<f64>> {
    let digital = contract.digital.ok_or_else(unstable)?;
    let payoff = Payoff::digital(digital);
    let time = *grid.times.last().ok_or_else(unstable)?;
    let scheduled = contract.monitoring.observation_mode() == ObservationMode::Scheduled;
    let level = contract.monitoring.barrier_level();
    let full = SpatialGrid::knock_in_continuation(
        settings,
        bounds,
        digital.strike(),
        diffusion.sigma(0.0, digital.strike()) * time.sqrt(),
    )?;
    let knocked = |asset| {
        if contract.monitoring.barrier_type().is_up() {
            asset >= level
        } else {
            asset <= level
        }
    };
    let breaks = [level, digital.strike()];
    let continuation = (0..=full.count)
        .map(|i| {
            super::grid::project_payoff(&full, &[digital.strike()], i, |asset| payoff.value(asset))
        })
        .collect();
    let values = (0..=space.count)
        .map(|i| {
            super::grid::project_payoff(space, &breaks, i, |asset| {
                if (!scheduled || observations.last() == Some(&time)) && knocked(asset) {
                    payoff.value(asset)
                } else {
                    0.0
                }
            })
        })
        .collect();
    let full_edges = |current| {
        bounds.map(|asset| {
            boundary_value(
                payoff,
                asset,
                [
                    risk.log_factor(current, time),
                    dividend.log_factor(current, time),
                ],
                diffusion,
                time - current,
            )
        })
    };
    let edges = |current, continuation: &[f64]| {
        let remaining = !scheduled || observations.last().is_some_and(|&event| event >= current);
        let value = |asset| {
            if knocked(asset) && remaining {
                full.linear(continuation, asset)
            } else {
                0.0
            }
        };
        [value(space.asset(0)), value(space.upper)]
    };
    let observe = |values: &mut [f64], continuation: &[f64], _| {
        super::barrier::project_event(
            space,
            &breaks,
            &[level],
            values,
            true,
            |asset| knocked(asset).then(|| full.linear(continuation, asset)),
            |values, asset| space.linear(values, asset),
        );
    };
    step::march_with_continuation(
        values,
        space,
        continuation,
        &full,
        grid,
        diffusion,
        settings.scheme,
        [risk, dividend],
        if scheduled { observations } else { &[] },
        false,
        full_edges,
        edges,
        observe,
    )
}

trait BinaryInstrument: crate::instruments::OptionContract {
    fn saved_contract(&self) -> Contract<'_>;
}
macro_rules! saved_binary {
    ($option:ty) => {
        impl BinaryInstrument for $option {
            fn saved_contract(&self) -> Contract<'_> {
                self.contract()
            }
        }
    };
}
saved_binary!(BinaryBarrierOption);
saved_binary!(TouchOption);
saved_binary!(DoubleTouchOption);

#[derive(PartialEq)]
struct BinaryState {
    grid: Option<BinaryGrid>,
    digital: Option<super::VanillaState>,
    plan: BinaryPlan,
}
impl<I: BinaryInstrument> super::solution::Backend<I> for BinaryState {
    fn query_work(&self, option: &I, context: &PricingContext) -> usize {
        super::solution::monitoring_query_work(option.saved_contract().monitoring, context)
    }

    fn evaluate(
        &self,
        instrument: &I,
        context: &PricingContext,
        request: GreeksRequest,
        shifts: NumericalShiftSettings,
    ) -> Result<PricingResult> {
        let contract = instrument.saved_contract();
        evaluate_contract(
            &contract,
            context,
            request,
            shifts,
            self.plan,
            self.digital.as_ref().map(|saved| {
                move |digital: &DigitalOption, request| {
                    super::solution::Backend::evaluate(saved, digital, context, request, shifts)
                }
            }),
            |context, request, shifts, _| {
                self.grid
                    .as_ref()
                    .ok_or_else(unstable)?
                    .evaluate(&contract, context, request, shifts)
            },
        )
    }
}

fn prepare_solution<I: BinaryInstrument + Clone + PartialEq + Send + Sync + 'static>(
    option: &I,
    context: &PricingContext,
    settings: FiniteDifferenceSettings,
    range: std::ops::RangeInclusive<f64>,
) -> Result<super::FiniteDifferenceSolution> {
    local_volatility::validate_model(context)?;
    super::solution::validate_range(&range)?;
    crate::cancellation::check()?;
    let contract = option.saved_contract();
    let anchor = super::solution::at_spot(context, *range.end())?;
    validate_life(contract.monitoring, &anchor)?;
    let mut pending = None;
    let mut cached = None;
    let mut digital = false;
    let exact_expiry_fixing = uses_exact_expiry_fixing(&contract, context, settings);
    let needs_continuation =
        uses_local_diffusion(context) && !(exact_expiry_fixing && contract.payoff_requires_touch());
    let mut levels = deterministic::barrier_probe_levels(
        contract.monitoring,
        contract.upper_barrier,
        context,
        &range,
    )?;
    levels.extend(contract.digital.map(DigitalOption::strike));
    for spot in super::solution::probes(&range, levels) {
        let probe = super::solution::at_spot(context, spot)?;
        let (settlement, window) = priced_settlement(&contract, &probe, &mut cached)?;
        match settlement {
            Settlement::Pending => pending = Some(window),
            Settlement::AtExpiry => {
                digital |= needs_continuation
                    && contract.digital.is_some()
                    && context.valuation_time() < contract.monitoring.expiry_time();
            }
            Settlement::Value(_) => {}
        }
    }
    let digital = if digital {
        let digital = contract.digital.ok_or_else(unstable)?;
        Some(super::prepare_vanilla_state(
            digital,
            Payoff::digital(digital),
            &anchor,
            settings,
            false,
            *range.start(),
        )?)
    } else {
        None
    };
    let grid = if let Some(window) = pending.filter(|_| !exact_expiry_fixing) {
        if crate::engines::deterministic::enabled_until(context, contract.monitoring.expiry_time())?
        {
            None
        } else {
            let (rolled, carry, _) = continuation_context(&anchor, window.start)?;
            let rolled = rolled.as_ref();
            Some(
                diffusion::with_diffusion!(rolled, |diffusion| solve_grid(
                    &contract,
                    rolled,
                    settings,
                    diffusion,
                    scaled(*range.start(), carry),
                    window.forced_by
                ))?
                .0,
            )
        }
    } else {
        None
    };
    let state = BinaryState {
        grid,
        digital,
        plan: BinaryPlan {
            exact_expiry_fixing,
            window: cached,
        },
    };
    super::FiniteDifferenceSolution::with_anchor_check(option, context, range, state, &anchor)
}
macro_rules! binary_solution {
    ($engine:ty, $option:ty) => {
        impl super::FiniteDifferenceEngine<$option> for $engine {
            fn solve(
                &self,
                option: &$option,
                context: &PricingContext,
                range: std::ops::RangeInclusive<f64>,
            ) -> Result<super::FiniteDifferenceSolution> {
                prepare_solution(option, context, self.settings, range)
            }
        }
    };
}
binary_solution!(FiniteDifferenceBinaryBarrierEngine, BinaryBarrierOption);
binary_solution!(FiniteDifferenceBinaryBarrierEngine, TouchOption);
binary_solution!(FiniteDifferenceDoubleTouchEngine, DoubleTouchOption);
