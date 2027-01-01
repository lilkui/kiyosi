use super::flat_rates;
use crate::engines::analytic::barrier::{hit_value, resolved_price};
use crate::instruments::monitoring::validate_life;
use crate::numerics::{checked, log_ratio, scaled_cash, scaled_signed_cash};
use crate::{
    BarrierOption, Error, OptionType, PricingContext, PricingEngine, RebateTiming, Result,
};

/// Configures the spatial resolution and integration extent for event-date quadrature.
///
/// Gaussian grid pricing returns [`Error::InvalidInput`] when the estimated grid or
/// transition workspace exceeds 256 MiB, or when scheduled rollback exceeds one
/// billion node and cell visits.
/// Simpson integration rejects more than 250 million panels across all sections.
/// Check spatial and domain convergence separately; see [`QuadratureBarrierEngine::new`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadratureSettings {
    /// Sets the base number of asset intervals (at least four).
    ///
    /// Scheduled integration may insert event boundaries. Continuous integration
    /// rounds up to an even number of Simpson panels.
    pub asset_step_count: i32,
    /// Sets the finite positive integration extent in standard deviations.
    pub integration_standard_deviations: f64,
}
impl Default for QuadratureSettings {
    fn default() -> Self {
        Self {
            asset_step_count: 512,
            integration_standard_deviations: 8.0,
        }
    }
}
impl QuadratureSettings {
    /// Validates the spatial resolution and extent. See [`QuadratureBarrierEngine::new`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] below four steps or for a non-finite
    /// or nonpositive extent.
    pub fn validate(&self) -> Result<()> {
        if self.asset_step_count < 4 {
            return Err(Error::InvalidInput(
                "asset_step_count must be at least 4".into(),
            ));
        }
        crate::error::finite(
            self.integration_standard_deviations,
            true,
            "integration_standard_deviations",
        )?;
        Ok(())
    }
}

/// Prices single-barrier contracts by flat-rate quadrature with exact observation dates.
///
/// Uses Simpson integration for continuous monitoring and Gaussian integration of piecewise cubic interpolants
/// between scheduled observations, including schedules ending before expiry.
/// Owns its settings; shared instances support concurrent pricing. See [`Self::new`].
///
/// # Greeks
///
/// Computes requested scalar numerical Greeks with shared bump defaults.
///
/// Expiry Greeks follow terminal payoffs. Before expiry at positive BSM volatility,
/// spot derivatives can be undefined where a touch changes cash flows. Rate
/// and volatility Greeks follow the resolved payoff. Stencils crossing observations
/// or spot barriers that change cash flows can leave measures absent.
/// See [`Self::new`] for an example.
///
/// ## Errors
///
/// Checks flat-rate applicability before shift validation and propagates
/// [`crate::numerical_greeks`] and [`Self::price`] errors.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuadratureBarrierEngine {
    settings: QuadratureSettings,
}
impl QuadratureBarrierEngine {
    /// Creates an engine after validating the spatial resolution and extent.
    ///
    /// # Errors
    ///
    /// Propagates [`QuadratureSettings::validate`] errors.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::*;
    /// use kiyosi::engines::QuadratureSettings;
    /// # fn main() -> Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = BarrierOption::new(BarrierOptionTerms::new(OptionType::Call, 100.0,
    ///     start, Date::new(2026, 1, 1)?.start_of_day(), 120.0, BarrierType::UpAndOut))?;
    /// let context = PricingContext::new(BlackScholesMertonParameters::new(0.04, 0.01, 0.2)?,
    ///     100.0, start.into())?;
    /// let engine = QuadratureBarrierEngine::new(QuadratureSettings {
    ///     asset_step_count: 1024, integration_standard_deviations: 10.0,
    /// })?;
    /// assert_eq!(engine.settings().asset_step_count, 1024);
    /// assert!(engine.price(&option, &context)? > 0.0);
    /// let result = engine.price_with_greeks(&option, &context,
    ///     GreeksRequest::new([Greek::Delta]))?;
    /// assert!(result.get(Greek::Delta).is_some());
    /// # Ok(()) }
    /// ```
    pub fn new(settings: QuadratureSettings) -> Result<Self> {
        settings.validate()?;
        Ok(Self { settings })
    }
    /// Returns owned settings. See [`Self::new`] for an example.
    pub fn settings(&self) -> QuadratureSettings {
        self.settings
    }
}
impl PricingEngine<BarrierOption> for QuadratureBarrierEngine {
    fn prepare_request(&self) -> Result<Option<Box<dyn PricingEngine<BarrierOption> + '_>>> {
        Ok(Some(Box::new(BarrierPricer {
            settings: self.settings,
            prepared: std::cell::RefCell::new(None),
        })))
    }
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        flat_rates(context).map(|_| ())
    }
    /// Prices after validating flat rates, inclusive life and strictly prior history.
    ///
    /// Current boundary hits settle before future monitoring; prior at-hit rebates are paid.
    /// Settled cash flows do not require curve coverage through expiry.
    /// Resolved vanilla payoffs use analytic pricing. See [`Self::new`] for an example.
    ///
    /// # Errors
    ///
    /// Missing required history returns [`crate::Error::MissingHistory`];
    /// see the [caller-supplied history contract](crate).
    ///
    /// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves. Returns
    /// [`Error::InvalidInput`] outside life, for impossible history,
    /// or outside required curve coverage. Unrepresentable grids,
    /// transitions or results return [`Error::ComputationFailure`].
    /// Exhausted at-hit rebate integration returns [`Error::NonConvergence`].
    fn price(&self, option: &BarrierOption, context: &PricingContext) -> Result<f64> {
        price(option, context, context, self.settings, None)
    }
}

fn price(
    option: &BarrierOption,
    context: &PricingContext,
    grid_context: &PricingContext,
    settings: QuadratureSettings,
    prepared: Option<&mut Option<PreparedCurve>>,
) -> Result<f64> {
    flat_rates(context)?;
    if crate::engines::deterministic::enabled(context) {
        return crate::engines::deterministic::barrier(option, context);
    }
    validate_life(option, context)?;
    if let Some(value) = resolved_price(option, context)? {
        return Ok(value);
    }
    context.validate_curve_horizon(option.expiry_time())?;
    if option.observation_mode() == crate::ObservationMode::Continuous {
        continuous_price(option, context, settings, option.rebate(), 0.0)
    } else {
        scheduled_price(option, context, grid_context, settings, prepared)
    }
}

struct BarrierPricer {
    settings: QuadratureSettings,
    prepared: std::cell::RefCell<Option<PreparedCurve>>,
}
impl PricingEngine<BarrierOption> for BarrierPricer {
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        flat_rates(context).map(|_| ())
    }
    fn price(&self, option: &BarrierOption, context: &PricingContext) -> Result<f64> {
        price(
            option,
            context,
            context,
            self.settings,
            Some(&mut self.prepared.borrow_mut()),
        )
    }
    fn price_numerical_scenario(
        &self,
        option: &BarrierOption,
        center: &PricingContext,
        scenario: &PricingContext,
    ) -> Result<(f64, Option<u64>)> {
        let value = price(
            option,
            scenario,
            center,
            self.settings,
            Some(&mut self.prepared.borrow_mut()),
        )?;
        Ok((value, None))
    }
}

fn invalid_transition() -> Error {
    Error::ComputationFailure("quadrature transition is not representable".into())
}
pub(in crate::engines) fn continuous_price(
    option: &BarrierOption,
    context: &PricingContext,
    settings: QuadratureSettings,
    rebate: f64,
    shift: f64,
) -> Result<f64> {
    let (rate, dividend) = flat_rates(context)?;
    let time = context.valuation_time().years_until(option.expiry_time());
    let sigma = context.natural_bsm_parameters()?.volatility();
    let width = sigma * time.sqrt();
    let drift = (rate - dividend - 0.5 * sigma * sigma) * time;
    let barrier = log_ratio(option.barrier_level(), context.spot_price()) + shift;
    let carry = (rate - dividend) * time;
    let mean_distance = |level| {
        context.log_forward_moneyness(option.expiry_time(), level, carry) - (0.5 * width) * width
    };
    let strike_mean = mean_distance(option.strike());
    let barrier_mean = mean_distance(option.barrier_level());
    if width <= 0.0 || !width.is_finite() || !drift.is_finite() {
        return Err(invalid_transition());
    }
    let extent = settings.integration_standard_deviations;
    let upper = extent
        + if option.option_type() == OptionType::Call {
            width
        } else {
            0.0
        };
    let strike_normal = -strike_mean / width;
    let barrier_normal = -barrier_mean / width;
    let knock_in = option.barrier_type().is_knock_in();
    let up = option.barrier_type().is_up();
    let sign = if option.option_type() == OptionType::Call {
        1.0
    } else {
        -1.0
    };
    let log_discount = -rate * time;
    let integrand = |z: f64, distance: f64, to_barrier: f64, log_measure: f64| {
        let live = if up {
            to_barrier >= 0.0
        } else {
            to_barrier <= 0.0
        };
        let exponent = if live {
            -2.0 * (barrier / width) * ((to_barrier + shift) / width)
        } else {
            0.0
        };
        let log_survival = if live {
            (-exponent.exp_m1()).ln()
        } else {
            f64::NEG_INFINITY
        };
        let log_density =
            log_measure + log_discount - 0.5 * z * z - 0.5 * (2.0 * std::f64::consts::PI).ln();
        let mut value = 0.0;
        if sign * distance > 0.0 {
            let log_payoff = option.strike().ln()
                + if distance > 0.0 {
                    distance + (-(-distance).exp_m1()).ln()
                } else {
                    (-distance.exp_m1()).ln()
                };
            value =
                (log_payoff + if knock_in { exponent } else { log_survival } + log_density).exp();
        }
        if rebate != 0.0 && (knock_in || option.rebate_timing() == RebateTiming::AtExpiry) {
            value += scaled_cash(
                rebate,
                if knock_in { log_survival } else { exponent } + log_density,
            );
        }
        value
    };
    let band = log_ratio(option.barrier_level(), option.strike());
    let band_normal = band / width;
    if !knock_in
        && rebate == 0.0
        && up == (sign > 0.0)
        && sign * band_normal > 0.0
        && strike_normal.min(strike_normal + band_normal) >= -extent
        && strike_normal.max(strike_normal + band_normal) <= upper
    {
        // Keep the paying interval and both distances even when its normal endpoints round together.
        let log_measure = band_normal.abs().ln();
        return checked(integrate_barrier_band(
            strike_normal,
            band_normal,
            settings.asset_step_count,
            |z, fraction| integrand(z, fraction * band, (1.0 - fraction) * band, log_measure),
        )?);
    }
    let (mut lower, mut upper) = (-extent, upper);
    if shift != 0.0 && !knock_in && rebate == 0.0 {
        if up {
            upper = upper.min(barrier_normal);
        } else {
            lower = lower.max(barrier_normal);
        }
    }
    if lower >= upper {
        return Ok(0.0);
    }
    let mut breaks = vec![lower, upper];
    for point in [strike_normal, barrier_normal] {
        if point > lower && point < upper {
            breaks.push(point);
        }
    }
    breaks.sort_by(f64::total_cmp);
    breaks.dedup();
    let mut result = crate::numerics::Sum::default();
    result.add(super::simpson(&breaks, settings.asset_step_count, |z| {
        integrand(
            z,
            width.mul_add(z, strike_mean),
            (-width).mul_add(z, -barrier_mean),
            0.0,
        )
    })?);
    if !knock_in && option.rebate_timing() == RebateTiming::AtHit && rebate != 0.0 {
        result.add(hit_value(
            rebate,
            barrier,
            barrier_mean - shift,
            drift / time,
            sigma,
            time,
            rate,
        )?);
    }
    checked(result.total())
}

pub(in crate::engines) fn integrate_barrier_band(
    strike_normal: f64,
    band_normal: f64,
    steps: i32,
    integrand: impl Fn(f64, f64) -> f64,
) -> Result<f64> {
    super::simpson(&[0.0, 1.0], steps, |fraction| {
        integrand(band_normal.mul_add(fraction, strike_normal), fraction)
    })
}

pub(in crate::engines) fn expiry_barrier_price(
    option: &BarrierOption,
    context: &PricingContext,
) -> Result<f64> {
    let valuation = context.valuation_time();
    let expiry = option.expiry_time();
    let time = valuation.years_until(expiry);
    let model = context.natural_bsm_parameters()?;
    let risk = model.risk_free_curve().log_factor(valuation, expiry)?;
    let dividend = model.dividend_curve().log_factor(valuation, expiry)?;
    let deviation = model.volatility() * time.sqrt();
    if deviation <= 0.0 || !deviation.is_finite() {
        return Err(invalid_transition());
    }
    let forward = context.log_forward_moneyness(expiry, option.strike(), dividend - risk);
    checked(integrate_terminal(
        &terminal_layer(option),
        forward - (0.5 * deviation) * deviation,
        option.strike(),
        0.0,
        deviation,
        risk,
    ))
}

fn terminal_layer(option: &BarrierOption) -> Vec<super::gaussian::TerminalPiece> {
    let barrier = log_ratio(option.barrier_level(), option.strike());
    let mut edges = vec![
        f64::NEG_INFINITY,
        0.0_f64.min(barrier),
        0.0_f64.max(barrier),
        f64::INFINITY,
    ];
    edges.dedup();
    edges
        .windows(2)
        .map(|edges| {
            let point = if edges[0] == f64::NEG_INFINITY {
                edges[1] - 1.0
            } else if edges[1] == f64::INFINITY {
                edges[0] + 1.0
            } else {
                edges[0].midpoint(edges[1])
            };
            let hit = if option.barrier_type().is_up() {
                point > barrier
            } else {
                point < barrier
            };
            let mut cash = 0.0;
            let mut asset = 0.0;
            if hit == option.barrier_type().is_knock_in() {
                let sign = if option.option_type() == OptionType::Call {
                    1.0
                } else {
                    -1.0
                };
                if sign * point > 0.0 {
                    cash = -sign * option.strike();
                    asset = sign;
                }
            } else {
                cash = option.rebate();
            }
            super::gaussian::TerminalPiece {
                lower: edges[0],
                upper: edges[1],
                cash,
                asset,
            }
        })
        .collect()
}

use super::gaussian::{
    CubicInterpolation, Layer, TerminalPiece, TransitionCache, integrate_terminal,
    integration_nodes,
};

fn event_limit(
    option: &BarrierOption,
    remaining: f64,
    context: &PricingContext,
    high: bool,
) -> Result<[f64; 2]> {
    let (rate, dividend) = flat_rates(context)?;
    let hit = option.barrier_type().is_up() == high;
    if hit == option.barrier_type().is_knock_in() {
        let sign = if option.option_type() == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        return Ok(if (sign > 0.0) == high {
            [
                -sign * scaled_signed_cash(option.strike(), -rate * remaining),
                sign * (-dividend * remaining).exp(),
            ]
        } else {
            [0.0; 2]
        });
    }
    let discount =
        if !option.barrier_type().is_knock_in() && option.rebate_timing() == RebateTiming::AtHit {
            0.0
        } else {
            -rate * remaining
        };
    Ok([scaled_signed_cash(option.rebate(), discount), 0.0])
}

fn event_layer(
    option: &BarrierOption,
    context: &PricingContext,
    date: crate::Timestamp,
    nodes: &[f64],
    interpolation: &CubicInterpolation,
    continuation: &[f64],
) -> Result<Layer> {
    let remaining = date.years_until(option.expiry_time());
    let knock_in = option.barrier_type().is_knock_in();
    let (rate, _) = flat_rates(context)?;
    let rebate = scaled_signed_cash(
        option.rebate(),
        if !knock_in && option.rebate_timing() == RebateTiming::AtHit {
            0.0
        } else {
            -rate * remaining
        },
    );
    let fit = |values: &[f64]| {
        let mut cells = interpolation.interpolate(values);
        for (cell, ends) in cells.iter_mut().zip(values.windows(2)) {
            let [a, b, c, d] = *cell;
            // Negative Bézier control points can put a cubic below a zero payoff.
            if a.min(a + b / 3.0)
                .min(a + (2.0 * b + c) / 3.0)
                .min(a + b + c + d)
                < 0.0
            {
                let left = ends[0].max(0.0);
                let right = ends[1].max(0.0);
                *cell = [left, right - left, 0.0, 0.0];
            }
        }
        cells
    };
    let mut vanilla_curve = Vec::new();
    if knock_in || continuation.is_empty() {
        let vanilla = option.vanilla();
        let values = nodes
            .iter()
            .map(|&node| {
                let spot = scaled_signed_cash(option.strike(), node);
                if !spot.is_finite() || spot <= 0.0 {
                    return Err(Error::ComputationFailure(
                        "quadrature asset grid is not representable".into(),
                    ));
                }
                let shifted = context.replace(crate::PricingContextChanges {
                    spot_price: Some(spot),
                    valuation_time: Some(date),
                    ..Default::default()
                })?;
                crate::AnalyticEuropeanEngine.price(vanilla, &shifted)
            })
            .collect::<Result<Vec<_>>>()?;
        vanilla_curve = fit(&values);
    }
    let mut curve = if continuation.is_empty() {
        if knock_in {
            vec![[rebate, 0.0, 0.0, 0.0]; nodes.len() - 1]
        } else {
            vanilla_curve.clone()
        }
    } else {
        fit(continuation)
    };
    let barrier = log_ratio(option.barrier_level(), option.strike());
    for (cell, polynomial) in curve.iter_mut().enumerate() {
        let point = nodes[cell].midpoint(nodes[cell + 1]);
        if if option.barrier_type().is_up() {
            point > barrier
        } else {
            point < barrier
        } {
            *polynomial = if knock_in {
                vanilla_curve[cell]
            } else {
                [rebate, 0.0, 0.0, 0.0]
            };
        }
    }
    let low = event_limit(option, remaining, context, false)?;
    let high = event_limit(option, remaining, context, true)?;
    Ok(Layer {
        cells: curve,
        exact: vec![
            TerminalPiece {
                lower: f64::NEG_INFINITY,
                upper: nodes[0],
                cash: low[0],
                asset: low[1],
            },
            TerminalPiece {
                lower: nodes[nodes.len() - 1],
                upper: f64::INFINITY,
                cash: high[0],
                asset: high[1],
            },
        ],
    })
}

struct PreparedCurve {
    option: BarrierOption,
    model: crate::BlackScholesMertonParameters,
    valuation: crate::Timestamp,
    first_date: crate::Timestamp,
    nodes: Vec<f64>,
    layer: Layer,
    drift: f64,
    deviation: f64,
    discount: f64,
}
fn scheduled_price(
    option: &BarrierOption,
    context: &PricingContext,
    grid_context: &PricingContext,
    settings: QuadratureSettings,
    prepared: Option<&mut Option<PreparedCurve>>,
) -> Result<f64> {
    let current = log_ratio(context.spot_price(), option.strike());
    let mean = |date, drift, deviation| {
        context
            .exact_factor_log_forward_moneyness(date, option.strike())
            .map_or(current + drift, |forward| {
                forward - (0.5 * deviation) * deviation
            })
    };
    let evaluate = |nodes: &[f64], layer: &Layer, date, drift, deviation, discount| {
        checked(layer.evaluate(
            nodes,
            mean(date, drift, deviation),
            option.strike(),
            0.0,
            deviation,
            discount,
        ))
    };
    if let Some(curve) = prepared.as_deref().and_then(Option::as_ref) {
        if curve.option == *option
            && curve.model == *context.natural_bsm_parameters()?
            && curve.valuation == context.valuation_time()
        {
            return evaluate(
                &curve.nodes,
                &curve.layer,
                curve.first_date,
                curve.drift,
                curve.deviation,
                curve.discount,
            );
        }
    }
    let dates = option
        .monitoring
        .future_observation_times(context.valuation_time());
    if dates == [option.expiry_time()] {
        return expiry_barrier_price(option, context);
    }
    let (rate, dividend) = flat_rates(context)?;
    let sigma = context.natural_bsm_parameters()?.volatility();
    let drift_rate = rate - dividend - 0.5 * sigma * sigma;
    let transition = |time| super::transition(time, drift_rate, sigma, rate);
    // Fix the integration nodes across the stencil so a moving node cannot
    // cross the barrier. Transition probabilities still use the scenario.
    let (grid_rate, grid_dividend) = flat_rates(grid_context)?;
    let grid_sigma = grid_context.natural_bsm_parameters()?.volatility();
    let horizon = grid_context
        .valuation_time()
        .years_until(option.expiry_time());
    let drift = (grid_rate - grid_dividend - 0.5 * grid_sigma * grid_sigma) * horizon;
    let extent = settings.integration_standard_deviations * grid_sigma * horizon.sqrt();
    let anchor = log_ratio(grid_context.spot_price(), option.strike());
    let barrier = log_ratio(option.barrier_level(), option.strike());
    let lower = 0.0_f64.min(barrier).min(anchor) + drift.min(0.0) - extent;
    let upper = 0.0_f64.max(barrier).max(anchor) + drift.max(0.0) + extent;
    let nodes = integration_nodes(lower, upper, settings.asset_step_count, &[0.0, barrier], 1)?;
    let terminal_pieces = usize::from(dates.last() == Some(&option.expiry_time()));
    let mut transitions =
        TransitionCache::new(&nodes, nodes.capacity(), 1, settings.asset_step_count)?;
    transitions.validate_scheduled_work(&nodes, dates, 1, terminal_pieces, 0, transition)?;
    let interpolation = CubicInterpolation::new(&nodes);
    let mut values = vec![0.0; nodes.len()];
    for event in (0..dates.len()).rev() {
        crate::cancellation::check()?;
        let final_event = event + 1 == dates.len();
        let layer = if final_event && dates[event] == option.expiry_time() {
            Layer {
                cells: Vec::new(),
                exact: terminal_layer(option),
            }
        } else {
            event_layer(
                option,
                context,
                dates[event],
                &nodes,
                &interpolation,
                if final_event { &[] } else { &values },
            )?
        };
        let time = if event == 0 {
            context.valuation_time().years_until(dates[event])
        } else {
            dates[event - 1].years_until(dates[event])
        };
        let (drift, deviation, discount) = transition(time)?;
        if event == 0 {
            let value = evaluate(&nodes, &layer, dates[0], drift, deviation, discount)?;
            if let Some(prepared) = prepared {
                *prepared = Some(PreparedCurve {
                    option: option.clone(),
                    model: context.natural_bsm_parameters()?.clone(),
                    valuation: context.valuation_time(),
                    first_date: dates[0],
                    nodes,
                    layer,
                    drift,
                    deviation,
                    discount,
                });
            }
            return Ok(value);
        }
        if layer.cells.is_empty() {
            values.fill(0.0);
        } else {
            transitions.get(time, &nodes, drift, deviation)?.integrate(
                &nodes,
                &layer.cells,
                discount,
                &mut values,
            )?;
        }
        for (value, &node) in values.iter_mut().zip(&nodes) {
            *value += integrate_terminal(
                &layer.exact,
                node,
                option.strike(),
                drift,
                deviation,
                discount,
            );
        }
        if values.iter().any(|value| !value.is_finite()) {
            return Err(Error::ComputationFailure(
                "quadrature continuation is non-finite".into(),
            ));
        }
    }
    Err(Error::ComputationFailure(
        "quadrature has no future observation".into(),
    ))
}
