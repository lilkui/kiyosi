use std::borrow::Cow;

use super::{
    Curve, FiniteDifferenceScheme, FiniteDifferenceSettings, PricingContext, Result, SpatialGrid,
    Stepper, TimeGrid, local_volatility, prepare_rate_curves, validate_work, validate_workspace,
};
use crate::{
    BlackScholesMertonParameterChanges, Error, LocalVolatilitySurface, ModelParameters,
    PricingContextChanges, Timestamp, VarianceTimeConvention,
};

pub(super) fn uses_business_time(context: &PricingContext) -> bool {
    !context
        .model_parameters()
        .variance_time_convention()
        .uses_actual365_clock()
}

pub(super) fn variance_refinement_steps(
    context: &PricingContext,
    expiry: Timestamp,
    settings: FiniteDifferenceSettings,
    variance_time: f64,
) -> i32 {
    let clock = context.model_parameters().variance_time_convention();
    let Some(calendar) = clock.calendar().filter(|_| uses_business_time(context)) else {
        return 0;
    };
    if settings.scheme == FiniteDifferenceScheme::ExplicitEuler {
        return 0;
    }
    // Retain the calendar-time grid for carry. Add variance steps only when
    // that grid gives most of its resolution to closed dates.
    let steps = settings.time_step_count.min(64);
    let trading_time = variance_time * (f64::from(calendar.trading_days_per_year()) / 365.0);
    let elapsed = context.valuation_time().years_until(expiry);
    if trading_time * f64::from(settings.time_step_count) < elapsed * f64::from(steps) {
        steps
    } else {
        0
    }
}

// Analytic continuations accept the Actual/365 Fixed convention at their API boundary.
pub(super) fn analytic_context(context: &PricingContext) -> Result<Cow<'_, PricingContext>> {
    if let ModelParameters::BlackScholesMerton(model) = context.model_parameters() {
        let clock = model.variance_time_convention();
        if clock.calendar().is_some() && clock.uses_actual365_clock() {
            let model = model.replace(BlackScholesMertonParameterChanges {
                variance_time_convention: Some(VarianceTimeConvention::Actual365Fixed),
                ..Default::default()
            })?;
            return Ok(Cow::Owned(context.replace(PricingContextChanges {
                model_parameters: Some(model.into()),
                ..Default::default()
            })?));
        }
    }
    Ok(Cow::Borrowed(context))
}

// Dispatch outside the solver so each diffusion keeps its compile-time specialization.
macro_rules! with_diffusion {
    ($context:ident, |$diffusion:ident| $price:expr) => {{
        $crate::engines::finite_difference::diffusion::with_diffusion!(
            $context,
            None::<$crate::Timestamp>,
            |$diffusion| $price
        )
    }};
    ($context:ident, $horizon:expr, |$diffusion:ident| $price:expr) => {{
        use $crate::engines::finite_difference::{diffusion::LocalDiffusion, local_volatility};
        let horizon = $horizon;
        let business_time =
            $crate::engines::finite_difference::diffusion::uses_business_time($context);
        if let Some(model) = local_volatility::local_model($context) {
            let surface = model.surface();
            let base = LocalDiffusion::new($context, surface);
            if business_time {
                let $diffusion =
                    $crate::engines::finite_difference::diffusion::BusinessDiffusion::new(
                        $context, base,
                    );
                $price
            } else {
                let constant = if let Some(expiry) = horizon {
                    surface.constant_volatility_between($context.valuation_time(), expiry)?
                } else {
                    surface.constant_volatility()
                };
                if let Some($diffusion) = constant {
                    $price
                } else {
                    let $diffusion = base;
                    $price
                }
            }
        } else {
            let base = $context.bsm_parameters()?.volatility();
            if business_time {
                let $diffusion =
                    $crate::engines::finite_difference::diffusion::BusinessDiffusion::new(
                        $context, base,
                    );
                $price
            } else {
                let $diffusion = base;
                $price
            }
        }
    }};
}
pub(super) use with_diffusion;

pub(super) trait Diffusion: Copy {
    const LOCAL: bool;
    fn sigma(self, time: f64, spot: f64) -> f64;

    fn variance_rate(self, _time: f64) -> f64 {
        1.0
    }

    // Roll back in grid order. Calendar transitions are grid knots, so each
    // interval has a single variance rate, including split damping steps.
    fn boundary_clock(self, expiry: f64) -> impl FnMut(f64) -> f64 {
        let mut later = expiry;
        let mut remaining = 0.0;
        move |current| {
            if !Self::LOCAL || self.surface().is_some() {
                return expiry - current;
            }
            remaining += (later - current) * self.variance_rate(current.midpoint(later));
            later = current;
            remaining
        }
    }

    // Return the earliest and latest of the last two active intervals.
    // A single active interval occupies both slots. An empty window starts at end.
    fn damping_steps(self, grid: &TimeGrid, end: usize) -> Result<[usize; 2]> {
        let mut last = end;
        for step in (0..end).rev() {
            crate::cancellation::check()?;
            let middle = grid.times[step] + 0.5 * grid.widths[step];
            if self.variance_rate(middle) > 0.0 {
                if last < end {
                    return Ok([step, last]);
                }
                last = step;
            }
        }
        Ok([last, last])
    }

    fn surface(&self) -> Option<(&LocalVolatilitySurface, Timestamp)> {
        None
    }

    fn stepper(self, count: usize) -> Stepper {
        if self.surface().is_some() {
            Stepper::new_local(count)
        } else {
            Stepper::new()
        }
    }

    #[expect(clippy::too_many_arguments, reason = "shared numerical step inputs")]
    fn advance(
        self,
        stepper: &mut Stepper,
        old: &[f64],
        next: &mut [f64],
        space: &SpatialGrid,
        middle: f64,
        key: [f64; 4],
        edges: [f64; 2],
    ) -> Result<()> {
        self.advance_layers(stepper, [old], [next], space, middle, key, [edges])
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared operator and layer inputs"
    )]
    fn advance_layers<const N: usize>(
        self,
        stepper: &mut Stepper,
        old: [&[f64]; N],
        mut next: [&mut [f64]; N],
        space: &SpatialGrid,
        middle: f64,
        key: [f64; 4],
        edges: [[f64; 2]; N],
    ) -> Result<()> {
        self.advance_batch(stepper, &old, &mut next, space, middle, key, &edges)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared operator and layer inputs"
    )]
    fn advance_batch(
        self,
        stepper: &mut Stepper,
        old: &[&[f64]],
        next: &mut [&mut [f64]],
        space: &SpatialGrid,
        middle: f64,
        key: [f64; 4],
        edges: &[[f64; 2]],
    ) -> Result<()> {
        let scale = self.variance_rate(middle).sqrt();
        if let Some((surface, origin)) = self.surface() {
            stepper.advance_local(
                old,
                next,
                space,
                surface,
                (origin, middle, scale),
                key,
                edges,
            )
        } else {
            let sigma = self.sigma(middle, 0.0) * scale;
            for ((old, next), &edges) in old.iter().zip(next).zip(edges) {
                stepper.advance(old, next, space, sigma, key, edges)?;
            }
            Ok(())
        }
    }
}

impl Diffusion for f64 {
    const LOCAL: bool = false;
    fn sigma(self, _: f64, _: f64) -> f64 {
        self
    }
}

#[derive(Clone, Copy)]
pub(super) struct LocalDiffusion<'a> {
    surface: &'a LocalVolatilitySurface,
    origin: Timestamp,
}

impl<'a> LocalDiffusion<'a> {
    pub fn new(context: &PricingContext, surface: &'a LocalVolatilitySurface) -> Self {
        Self {
            surface,
            origin: context.valuation_time(),
        }
    }
}

impl Diffusion for LocalDiffusion<'_> {
    const LOCAL: bool = true;

    fn surface(&self) -> Option<(&LocalVolatilitySurface, Timestamp)> {
        Some((self.surface, self.origin))
    }

    fn sigma(self, time: f64, spot: f64) -> f64 {
        self.surface.at_year(self.origin, time, spot)
    }
}

#[derive(Clone, Copy)]
pub(super) struct BusinessDiffusion<'a, D> {
    base: D,
    context: &'a PricingContext,
}

impl<'a, D> BusinessDiffusion<'a, D> {
    pub fn new(context: &'a PricingContext, base: D) -> Self {
        Self { base, context }
    }
}

impl<D: Diffusion> Diffusion for BusinessDiffusion<'_, D> {
    const LOCAL: bool = true;

    fn surface(&self) -> Option<(&LocalVolatilitySurface, Timestamp)> {
        self.base.surface()
    }

    fn sigma(self, time: f64, spot: f64) -> f64 {
        self.base.sigma(time, spot)
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "A validated timestamp horizon bounds the elapsed day offset to i64"
    )]
    fn variance_rate(self, time: f64) -> f64 {
        let start = self.context.valuation_time();
        let elapsed_days = (start.date().start_of_day().years_until(start) + time) * 365.0;
        start
            .date()
            .add_days(elapsed_days.floor() as i64)
            .map_or(f64::NAN, |date| {
                self.context
                    .model_parameters()
                    .variance_time_convention()
                    .variance_rate(date)
            })
    }
}

pub(super) fn rate_curves(
    context: &PricingContext,
    horizon: Timestamp,
    settings: FiniteDifferenceSettings,
) -> Result<(Curve, Curve)> {
    prepare_rate_curves(context, horizon, |steps, curve_bytes| {
        let steps = steps.max(u64::from(settings.time_step_count.unsigned_abs()));
        validate_grid(settings, steps, curve_bytes)
    })
}

fn validate_grid(settings: FiniteDifferenceSettings, steps: u64, curve_bytes: u64) -> Result<()> {
    let assets = u64::from(settings.asset_step_count.unsigned_abs());
    validate_workspace(settings.scheme, assets + 1, steps, curve_bytes)?;
    let startup = if settings.scheme == FiniteDifferenceScheme::Rannacher {
        steps.min(2)
    } else {
        0
    };
    validate_work(assets, steps + startup)
}

pub(super) fn time_grid(
    context: &PricingContext,
    horizon: Timestamp,
    settings: FiniteDifferenceSettings,
    risk: &Curve,
    dividend: &Curve,
    events: &[f64],
) -> Result<TimeGrid> {
    time_grid_with(context, horizon, settings, risk, dividend, events, false)
}

pub(super) fn aligned_time_grid(
    context: &PricingContext,
    horizon: Timestamp,
    settings: FiniteDifferenceSettings,
    risk: &Curve,
    dividend: &Curve,
    events: &[f64],
) -> Result<TimeGrid> {
    time_grid_with(context, horizon, settings, risk, dividend, events, true)
}

fn time_grid_with(
    context: &PricingContext,
    horizon: Timestamp,
    settings: FiniteDifferenceSettings,
    risk: &Curve,
    dividend: &Curve,
    events: &[f64],
    aligned: bool,
) -> Result<TimeGrid> {
    let start = context.valuation_time();
    let time = start.years_until(horizon);
    let clock = context.model_parameters().variance_time_convention();
    let mut knots = events.to_vec();
    if let Some(model) = local_volatility::local_model(context) {
        let surface = model.surface();
        let times = surface.times();
        let surface_end = times[times.len() - 1];
        // The interpolator clamps to the last row, whose volatility is multiplied
        // by zero on uncovered closed dates. Carry and discounting still run.
        if surface_end < horizon && clock.variance_start(surface_end, horizon)? < horizon {
            surface.validate_time(horizon)?;
        }
        let after_start = &times[times.partition_point(|&time| time <= start)..];
        let interior = &after_start[..after_start.partition_point(|&time| time < horizon)];
        knots.extend(interior.iter().map(|&time| start.years_until(time)));
    }
    knots.extend(
        clock
            .transitions(start, horizon)?
            .into_iter()
            .map(|t| start.years_until(t)),
    );
    let curve_bytes = risk.workspace_bytes() + dividend.workspace_bytes();
    let steps = settings.time_step_count;
    let validate = |steps| validate_grid(settings, steps, curve_bytes);
    if aligned {
        TimeGrid::aligned(time, steps, risk, dividend, &knots, validate)
    } else {
        TimeGrid::with_events(time, steps, risk, dividend, &knots, validate)
    }
}

pub(super) fn observation_times(
    valuation: Timestamp,
    expiry: Timestamp,
    events: &[Timestamp],
) -> Result<Vec<f64>> {
    validate_event_resolution(valuation, expiry, events)?;
    Ok(events
        .iter()
        .filter(|&&time| time > valuation)
        .map(|&time| valuation.years_until(time))
        .collect())
}

pub(super) fn validate_event_resolution(
    valuation: Timestamp,
    expiry: Timestamp,
    events: &[Timestamp],
) -> Result<()> {
    let mut previous = valuation;
    let mut previous_years = 0.0;
    for &time in events
        .iter()
        .chain(std::iter::once(&expiry))
        .filter(|&&time| time > valuation)
    {
        let years = valuation.years_until(time);
        if time != previous && years <= previous_years {
            return Err(Error::ComputationFailure(
                "finite-difference event times are not representably distinct".into(),
            ));
        }
        previous = time;
        previous_years = years;
    }
    Ok(())
}
