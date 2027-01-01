use super::{Payoff, RollbackWork, flat_rates};
use crate::numerics::{log_ratio, scaled_cash as scaled};

mod barrier;
mod batch;
pub use barrier::CoxRossRubinsteinBarrierEngine;
pub use batch::BinomialVanilla;

use crate::{
    AmericanOption, DigitalOption, Error, EuropeanOption, Greek, GreeksRequest,
    ImpliedVolatilitySettings, OptionType, PricingContext, PricingEngine, PricingResult, Result,
    instruments::OptionContract,
};

/// Configures the number of CRR time steps for digital and barrier options.
///
/// See [`Self::validate`] for a settings example.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BinomialSettings {
    /// Sets the number of steps, from 1 through 1,000,000 inclusive. Defaults to 256.
    /// Pricing paths that roll back every tree level allow at most 16,000 steps.
    pub step_count: i32,
}

impl Default for BinomialSettings {
    fn default() -> Self {
        Self { step_count: 256 }
    }
}

impl BinomialSettings {
    const MAX_FULL_ROLLBACK_STEPS: i32 = 16_000;

    /// Validates the step count.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] outside 1 through 1,000,000 steps.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::engines::BinomialSettings;
    /// # fn main() -> kiyosi::Result<()> {
    /// let settings = BinomialSettings { step_count: 1024 };
    /// settings.validate()?;
    /// # Ok(()) }
    /// ```
    pub fn validate(&self) -> Result<()> {
        if !(1..=1_000_000).contains(&self.step_count) {
            return Err(Error::InvalidInput(
                "step_count must be between 1 and 1000000".into(),
            ));
        }
        Ok(())
    }

    fn validate_rollback(self) -> Result<()> {
        // A 16,000-step rollback visits just over 128 million nodes per layer.
        if self.step_count > Self::MAX_FULL_ROLLBACK_STEPS {
            return Err(Error::InvalidInput(
                "binomial rollback requires step_count at most 16000".into(),
            ));
        }
        Ok(())
    }
}

/// Configures the step count and American rollback tolerance of a vanilla CRR tree.
///
/// See [`CoxRossRubinsteinVanillaEngine::new`] for an example.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BinomialVanillaSettings {
    /// Sets the number of steps, from 1 through 1,000,000 inclusive. Defaults to 256.
    pub step_count: i32,
    /// Bounds discarded American lattice tails in absolute price units.
    ///
    /// A positive finite tolerance applies to American prices, Greeks, and
    /// implied-volatility requests. The bound uses the probability of paths
    /// exiting the retained lattice and a discounted payoff bound. Grid
    /// discretization and floating-point errors are separate. Greek stencils can
    /// tighten the bound, and a wide band uses full rollback. The default,
    /// `None`, selects full rollback when needed.
    pub rollback_tolerance: Option<f64>,
}

impl Default for BinomialVanillaSettings {
    fn default() -> Self {
        Self {
            step_count: BinomialSettings::default().step_count,
            rollback_tolerance: None,
        }
    }
}

/// Prices European and American vanilla contracts with a flat-rate CRR tree.
///
/// Returns node delta/gamma and completes other requested Greeks numerically.
/// Values own their settings; shared instances support concurrent pricing.
/// See [`Self::price`] for an example.
///
/// Prices a supported vanilla contract.
///
/// See [`Self::price`] for an example.
///
/// # Errors
///
/// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves before life
/// validation, [`Error::InvalidInput`] outside permitted valuation bounds or above
/// 16,000 steps for a tree requiring rollback, and
/// [`Error::ComputationFailure`] for unstable probabilities, asset nodes or values.
///
/// # Greeks
///
/// Returns node delta/gamma and numerically completes missing requested Greeks.
///
/// Expiry Greeks follow terminal payoffs; time Greeks are absent. One-step gamma uses scalar differences.
/// Bumps use [`crate::NumericalShiftSettings`]; feasible bumped failures propagate.
///
/// ## Errors
///
/// Checks flat-rate applicability before shift validation, then reuses
/// [`Self::price`] and [`crate::numerical_greeks`] errors.
///
/// ## Examples
///
/// ```rust
/// use kiyosi::PricingEngine;
/// use kiyosi::{AmericanOption, CoxRossRubinsteinVanillaEngine,
///     BlackScholesMertonParameters, Date, OptionType, PricingContext, Greek, GreeksRequest};
/// # fn main() -> kiyosi::Result<()> {
/// let start = Date::new(2025, 1, 1)?.start_of_day();
/// let option = AmericanOption::new(OptionType::Put, 100.0, start, Date::new(2026, 1, 1)?.start_of_day())?;
/// let context = PricingContext::new(
///     BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
/// let result = CoxRossRubinsteinVanillaEngine::default().price_with_greeks(
///     &option, &context, GreeksRequest::new([Greek::Delta]))?;
/// assert!(result.require(Greek::Delta)? < 0.0);
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CoxRossRubinsteinVanillaEngine {
    settings: BinomialSettings,
    rollback_tolerance: Option<f64>,
}

impl CoxRossRubinsteinVanillaEngine {
    /// Creates an engine with validated step count and rollback tolerance.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] outside 1 through 1,000,000 steps or for a
    /// nonpositive or nonfinite tolerance. Pricing checks work limits for the
    /// actual rollback path.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{CoxRossRubinsteinVanillaEngine, engines::BinomialVanillaSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// let settings = BinomialVanillaSettings {
    ///     step_count: 20_000,
    ///     rollback_tolerance: Some(1e-6),
    /// };
    /// let engine = CoxRossRubinsteinVanillaEngine::new(settings)?;
    /// assert_eq!(engine.settings(), settings);
    /// # Ok(()) }
    /// ```
    pub fn new(settings: BinomialVanillaSettings) -> Result<Self> {
        let tree = BinomialSettings {
            step_count: settings.step_count,
        };
        tree.validate()?;
        if let Some(tolerance) = settings.rollback_tolerance {
            crate::error::finite(tolerance, true, "rollback_tolerance")?;
        }
        Ok(Self {
            settings: tree,
            rollback_tolerance: settings.rollback_tolerance,
        })
    }

    /// Returns the complete engine settings. See [`Self::new`] for an example.
    pub fn settings(&self) -> BinomialVanillaSettings {
        BinomialVanillaSettings {
            step_count: self.settings.step_count,
            rollback_tolerance: self.rollback_tolerance,
        }
    }

    fn banded_greeks(
        &self,
        option: &impl OptionContract,
        payoff: Payoff,
        context: &PricingContext,
        request: GreeksRequest,
        shifts: crate::NumericalShiftSettings,
        absolute_tolerance: f64,
    ) -> Result<PricingResult> {
        let tolerance = stencil_tolerance(option, context, request, shifts, absolute_tolerance)?;
        let evaluate = |context: &PricingContext, stencil| {
            self.banded_native(option, payoff, context, tolerance, stencil, None)
        };
        crate::risk::numerical::complete_greeks_with_pair(
            option,
            context,
            request,
            shifts,
            true,
            evaluate(context, request)?,
            evaluate,
            |scenario| flat_rates(scenario).map(|_| ()),
            |_, _, _| Ok(None),
        )
    }

    fn banded_native(
        self,
        option: &impl OptionContract,
        payoff: Payoff,
        context: &PricingContext,
        tolerance: f64,
        request: GreeksRequest,
        budget: Option<&RollbackWork>,
    ) -> Result<PricingResult> {
        let exact = || native(option, payoff, context, self.settings, request, budget);
        let dt = time_step(option, context, self.settings)?;
        let (rate, dividend) = flat_rates(context)?;
        if dt == 0.0
            || crate::engines::deterministic::enabled(context)
            || tolerance == 0.0
            || super::no_early_exercise(payoff.sign > 0.0, rate, dividend)
        {
            return exact();
        }
        let spot = context.spot_price();
        let steps = self.settings.step_count.unsigned_abs() as usize;
        let (width, up, down, discount, p) = parameters(context, dt)?;
        let h = spot * (up - 1.0);
        let tolerance = if request.has(Greek::Gamma) {
            tolerance * h.min(1.0).powi(2) * 0.125
        } else if request.has(Greek::Delta) {
            tolerance * h.min(1.0) * 0.25
        } else {
            tolerance
        };
        let (center, log_payoff_bound, log_step_discount) = if payoff.sign > 0.0 {
            // In share units, a call is bounded by one share. The tilted
            // up probability is p * up / forward_growth. Keep the original
            // exercise amounts and transition probabilities for the solve.
            let carry = (rate - dividend) * dt;
            let center = (p.ln() + (width - carry)).exp().min(1.0);
            (center, spot.ln() + 2.0 * width, -dividend * dt)
        } else {
            (p, payoff.strike.ln(), discount.log_factor)
        };
        let band = [
            center,
            std::f64::consts::LN_2
                + log_payoff_bound
                + f64::from(self.settings.step_count) * log_step_discount.max(0.0)
                - tolerance.ln(),
        ];
        let Some(values) =
            banded_american(steps, payoff, [spot, width, up, p], discount, band, budget)?
        else {
            return exact();
        };
        values.with_greeks(payoff.sign, spot, [up, down, up * up], request, steps)
    }

    fn price_vanilla(
        &self,
        option: &impl OptionContract,
        payoff: Payoff,
        context: &PricingContext,
        budget: Option<&RollbackWork>,
    ) -> Result<f64> {
        let request = GreeksRequest::new([]);
        let result =
            if let Some(tolerance) = self.rollback_tolerance.filter(|_| payoff.is_american()) {
                flat_rates(context)?;
                self.banded_native(option, payoff, context, tolerance, request, budget)?
            } else {
                native(option, payoff, context, self.settings, request, budget)?
            };
        Ok(result.price())
    }
}

fn stencil_tolerance(
    option: &impl OptionContract,
    context: &PricingContext,
    request: GreeksRequest,
    shifts: crate::NumericalShiftSettings,
    tolerance: f64,
) -> Result<f64> {
    let model = context.natural_bsm_parameters()?;
    let sigma = model.volatility();
    let vol = crate::risk::numerical::symmetric_shift(sigma, shifts.volatility_shift_at(sigma));
    let spot = context.spot_price();
    let bump = crate::risk::numerical::symmetric_shift(spot, shifts.spot_shift_at(spot));
    let time = if [Greek::Theta, Greek::Charm, Greek::Color]
        .into_iter()
        .any(|g| request.has(g))
        && context.valuation_time() < option.expiry_time()
    {
        crate::risk::numerical::time_stencil(option, context, shifts)?
            .map_or(0.0, |(before, after)| before.years_until(after))
    } else {
        0.0
    };
    let scale = [
        (Greek::Speed, bump),
        (Greek::Theta, time),
        (Greek::Charm, time),
        (Greek::Color, time),
        (Greek::Vega, vol),
        (Greek::Vanna, vol),
        (Greek::Zomma, vol),
        (Greek::Volga, vol * vol),
        (
            Greek::Rho,
            crate::risk::numerical::symmetric_shift(
                model.risk_free_curve().shift_origin(),
                shifts.rate_shift,
            ),
        ),
        (
            Greek::DividendRho,
            crate::risk::numerical::symmetric_shift(
                model.dividend_curve().shift_origin(),
                shifts.rate_shift,
            ),
        ),
    ]
    .into_iter()
    .filter(|&(greek, span)| request.has(greek) && span > 0.0)
    .fold(1.0_f64, |smallest, (_, span)| smallest.min(0.25 * span));
    Ok(tolerance * scale)
}

struct AmericanTreeValues {
    price: f64,
    first: [f64; 2],
    second: [f64; 3],
    exercised: bool,
}

impl AmericanTreeValues {
    fn with_greeks(
        self,
        sign: f64,
        spot: f64,
        jumps: [f64; 3],
        request: GreeksRequest,
        steps: usize,
    ) -> Result<PricingResult> {
        if self.exercised {
            let mut result = PricingResult::new(self.price)?;
            result.set(request, Greek::Delta, sign)?;
            result.set(request, Greek::Gamma, 0.0)?;
            return Ok(result);
        }
        tree_result(
            self.price,
            self.first,
            self.second,
            spot,
            jumps,
            request,
            steps,
        )
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The configured maximum of one million tree steps bounds the lattice indices."
)]
fn banded_american(
    steps: usize,
    payoff: Payoff,
    [spot, width, up, p]: [f64; 4],
    discount: StepDiscount,
    [center, log_bound]: [f64; 2],
    budget: Option<&RollbackWork>,
) -> Result<Option<AmericanTreeValues>> {
    // Each side of the centered walk has a maximal Hoeffding bound of
    // exp(-2*r²/steps). Two extra nodes cover the first two Greek levels.
    let radius = (0.5 * steps as f64 * log_bound.max(0.0)).sqrt().ceil() + 2.0;
    if !radius.is_finite() || 2.0 * radius >= steps as f64 {
        return Ok(None);
    }
    let radius = radius as usize;
    let capacity = 2 * radius + 2;
    if steps.saturating_mul(capacity) > 128_000_000 {
        return Ok(None);
    }
    let range = |level: usize| {
        let center = (center * level as f64) as usize;
        center.saturating_sub(radius)..(center + radius + 1).min(level + 1)
    };
    let mut later = range(steps);
    let mut values = vec![0.0; capacity];
    let mut next = vec![0.0; capacity];
    let asset =
        |level: usize, lower: usize| scaled(spot, (2.0 * lower as f64 - level as f64) * width);
    let step_up = up * up;
    let mut node_spot = asset(steps, later.start);
    if !step_up.is_normal() || !node_spot.is_normal() {
        return Ok(None);
    }
    if let Some(budget) = budget {
        budget.charge(steps as u64 * capacity as u64)?;
    }
    for value in &mut values[..later.len()] {
        *value = payoff.value(node_spot);
        node_spot *= step_up;
    }
    let mut first = [0.0; 2];
    let mut second = [0.0; 3];
    let mut exercised = false;
    for level in (0..steps).rev() {
        if level + 1 == 1 {
            first.copy_from_slice(&values[..2]);
        } else if level + 1 == 2 {
            second.copy_from_slice(&values[..3]);
        }
        crate::cancellation::check()?;
        let current = range(level);
        node_spot = asset(level, current.start);
        if !node_spot.is_normal() {
            return Ok(None);
        }
        let child = |node| {
            if later.contains(&node) {
                values[node - later.start]
            } else {
                0.0
            }
        };
        for (node, value) in current.clone().zip(&mut next) {
            let continuation = discount.rollback(child(node), child(node + 1), p);
            let exercise = payoff.value(node_spot);
            if level == 0 {
                // Use the original spot at the root, as in the full rollback.
                exercised = exercise > 0.0 && exercise > continuation;
            }
            *value = continuation.max(exercise);
            if !value.is_finite() {
                return Err(unstable());
            }
            node_spot *= step_up;
        }
        std::mem::swap(&mut values, &mut next);
        later = current;
    }
    Ok(Some(AmericanTreeValues {
        price: values[0],
        first,
        second,
        exercised,
    }))
}

fn time_step(
    option: &impl OptionContract,
    context: &PricingContext,
    settings: BinomialSettings,
) -> Result<f64> {
    let expiry = option.expiry_time();
    context.validate_curve_coverage(expiry)?;
    let valuation = context.valuation_time();
    crate::instruments::monitoring::validate_life(option, context)?;
    Ok(valuation.years_until(expiry) / f64::from(settings.step_count))
}

fn prepare_implied(
    option: &impl OptionContract,
    context: &PricingContext,
    tree: BinomialSettings,
    mut settings: ImpliedVolatilitySettings,
) -> Result<ImpliedVolatilitySettings> {
    let (rate, dividend) = flat_rates(context)?;
    let dt = time_step(option, context, tree)?;
    if dt > 0.0 {
        let carry = (rate - dividend) * dt;
        let root = dt.sqrt();
        let valid = |volatility| tree_parameters(rate, carry, volatility * root, dt).is_ok();
        let lower = settings.lower_bound;
        if valid(lower) {
            return Ok(settings);
        }
        // The solver checks zero separately; positive trials need distinct factors.
        let minimum = carry.abs().max(f64::EPSILON) / root;
        if minimum.is_finite() {
            let minimum = if valid(minimum) {
                minimum
            } else {
                libm::nextafter(minimum, f64::INFINITY)
            };
            settings.lower_bound = settings.lower_bound.max(minimum);
        }
        let ceiling = settings.lower_bound.min(settings.upper_bound);
        let admissible_ceiling = if valid(ceiling) {
            Some(ceiling)
        } else if valid(settings.upper_bound) {
            Some(settings.upper_bound)
        } else {
            None
        };
        if let Some(ceiling) = admissible_ceiling {
            settings.lower_bound =
                first_admissible_volatility(lower, ceiling, |volatility| Ok(valid(volatility)))?;
        } else if settings.lower_bound > settings.upper_bound {
            return Err(Error::RootNotBracketed(
                "volatility bounds exclude the tree domain".into(),
            ));
        }
    }
    Ok(settings)
}

fn first_admissible_volatility(
    lower: f64,
    ceiling: f64,
    admissible: impl Fn(f64) -> Result<bool>,
) -> Result<f64> {
    // Nonnegative float bits are ordered. The lower endpoint is inadmissible.
    let (mut low, mut high) = (lower.abs().to_bits(), ceiling.to_bits());
    while high - low > 1 {
        crate::cancellation::check()?;
        let mid = low.midpoint(high);
        if admissible(f64::from_bits(mid))? {
            high = mid;
        } else {
            low = mid;
        }
    }
    Ok(f64::from_bits(high))
}

fn unstable() -> Error {
    Error::ComputationFailure("binomial tree produced unstable parameters, nodes or values".into())
}

// Relative binomial weights start at the mode, preserving underflowed tail probabilities.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Bounded step counts fit f64 and the binomial mode is floored."
)]
fn binomial_log_weights(steps: usize, p: f64) -> Result<(Vec<f64>, f64)> {
    let mode = steps.min(((steps + 1) as f64 * p) as usize);
    let log_odds = p.ln() - (-p).ln_1p();
    let mut weights = vec![0.0; steps + 1];
    for node in (1..=mode).rev() {
        if node % 256 == 0 {
            crate::cancellation::check()?;
        }
        weights[node - 1] =
            weights[node] + (node as f64 / (steps - node + 1) as f64).ln() - log_odds;
    }
    for node in mode..steps {
        if node % 256 == 0 {
            crate::cancellation::check()?;
        }
        weights[node + 1] =
            weights[node] + ((steps - node) as f64 / (node + 1) as f64).ln() + log_odds;
    }
    let normalization: f64 = weights.iter().map(|w| w.exp()).sum();
    Ok((weights, normalization))
}

fn european_levels(
    values: &[f64],
    p: f64,
    log_discount: f64,
    level: usize,
) -> Result<(f64, [f64; 3])> {
    terminal_levels(values.len() - 1, p, log_discount, level, |index| {
        values[index].ln()
    })
}

#[expect(
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "Exact probability endpoints select degenerate trees and bounded node counts fit f64."
)]
fn terminal_levels(
    steps: usize,
    p: f64,
    log_discount: f64,
    level: usize,
    log_payoff: impl Fn(usize) -> f64,
) -> Result<(f64, [f64; 3])> {
    if p == 0.0 || p == 1.0 {
        let first = if p == 1.0 { steps - level } else { 0 };
        let discounted = |index, remaining| {
            let payoff = log_payoff(index);
            if payoff == f64::NEG_INFINITY {
                0.0
            } else {
                (payoff + remaining as f64 * log_discount).exp()
            }
        };
        return Ok((
            discounted(if p == 1.0 { steps } else { 0 }, steps),
            std::array::from_fn(|node| {
                if node <= level {
                    discounted(first + node, steps - level)
                } else {
                    0.0
                }
            }),
        ));
    }
    let (weights, normalization) = binomial_log_weights(steps, p)?;
    // Sum positive terms in log space so neither large totals nor tiny weights lose a finite price.
    let weighted = |offset: usize, removed: usize| -> Result<f64> {
        let term = |index: usize| {
            let from_lower = p <= 0.5;
            let first = if from_lower {
                Some(index)
            } else {
                index.checked_sub(removed)
            };
            let Some(first) = first.filter(|&i| i <= steps - removed) else {
                return f64::NEG_INFINITY;
            };
            let mut log_ratio = 0.0;
            for r in 0..removed {
                let count = if from_lower {
                    steps - index - r
                } else {
                    index - r
                };
                log_ratio += (count as f64 / (steps - r) as f64
                    * (0.5 / if from_lower { 1.0 - p } else { p }))
                .ln();
            }
            log_payoff(first + offset) + weights[index] + log_ratio
        };
        let maximum = (0..=steps).try_fold(f64::NEG_INFINITY, |maximum, i| -> Result<f64> {
            if i % 256 == 0 {
                crate::cancellation::check()?;
            }
            Ok(maximum.max(term(i)))
        })?;
        if maximum == f64::NEG_INFINITY {
            return Ok(0.0);
        }
        let sum = (0..=steps).try_fold(0.0, |sum, i| -> Result<f64> {
            if i % 256 == 0 {
                crate::cancellation::check()?;
            }
            Ok(sum + (term(i) - maximum).exp())
        })?;
        Ok((maximum
            + (sum / normalization).ln()
            + removed as f64 * std::f64::consts::LN_2
            + (steps - removed) as f64 * log_discount)
            .exp())
    };
    let mut nodes = [0.0; 3];
    for (node, value) in nodes.iter_mut().enumerate() {
        if level > 0 && node <= level {
            *value = weighted(node, level)?;
        }
    }
    Ok((weighted(0, 0)?, nodes))
}

// Normalize relative to the mode, so a million-step tree only visits its
// probability band. Successive outward weight ratios decrease monotonically.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Tree sizes and floored binomial modes are bounded and fit exactly in f64."
)]
fn binomial_upper_tail(
    steps: usize,
    probability: f64,
    first: usize,
    visits: &mut u64,
) -> Option<f64> {
    if first == 0 {
        return Some(1.0);
    }
    if first > steps {
        return Some(0.0);
    }
    let complement = 1.0 - probability;
    let mode = (((steps + 1) as f64 * probability) as usize).min(steps);
    let radius = 8.0 * (steps as f64 * probability * complement).sqrt();
    if first.abs_diff(mode) as f64 > radius {
        return None;
    }
    let mut total = crate::numerics::Sum::default();
    let mut tail = crate::numerics::Sum::default();
    *visits += 1;
    total.add(1.0);
    if mode >= first {
        tail.add(1.0);
    }
    let mut visit = |indices: &mut dyn Iterator<Item = usize>, ratio: &dyn Fn(usize) -> f64| {
        let mut weight = 1.0;
        for i in indices {
            *visits += 1;
            let ratio = ratio(i);
            weight *= ratio;
            // Bound all remaining terms by a geometric series. The small
            // tail controls the absolute tolerance when evaluating a rare event.
            if ratio < 1.0 && weight <= f64::EPSILON * (1.0 - ratio) * tail.total() {
                break;
            }
            total.add(weight);
            if i >= first {
                tail.add(weight);
            }
        }
    };
    visit(&mut (mode + 1..=steps), &|i| {
        (steps - i + 1) as f64 * probability / (i as f64 * complement)
    });
    visit(&mut (0..mode).rev(), &|i| {
        (i + 1) as f64 * complement / ((steps - i) as f64 * probability)
    });
    Some(tail.total() / total.total())
}

fn node_cmp(spot: f64, level: f64, log_gap: f64, growth: f64) -> std::cmp::Ordering {
    let distance = log_gap + growth;
    // Adjacent levels can round to the same log gap. Resolve ties in price units.
    if distance.abs() <= 4.0 * f64::EPSILON * (log_gap.abs() + growth.abs()).max(1.0) {
        scaled(spot, growth).total_cmp(&level)
    } else {
        distance.total_cmp(&0.0)
    }
}

fn terminal_node_pays(payoff: Payoff, spot: f64, moneyness: f64, growth: f64) -> bool {
    if payoff.is_digital() {
        let order = node_cmp(spot, payoff.strike, moneyness, growth);
        if payoff.sign > 0.0 {
            order.is_gt()
        } else {
            order.is_lt()
        }
    } else {
        payoff.sign * (moneyness + growth) > 0.0
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Validated binomial counts fit exactly in f64."
)]
fn terminal_tail_levels(
    payoff: Payoff,
    spot: f64,
    steps: usize,
    [width, p, log_discount]: [f64; 3],
    level: usize,
    visits: &mut u64,
) -> Option<(f64, [f64; 3])> {
    // Use the full log-space sum for rare tails or extreme asset ranges.
    if !(0.1..=0.9).contains(&p) || steps as f64 * width + spot.ln().abs() > 600.0 {
        return None;
    }
    let moneyness = log_ratio(spot, payoff.strike);
    let log_growth = p
        .mul_add(width.exp_m1(), (1.0 - p) * (-width).exp_m1())
        .ln_1p();
    let tilted = p * (width - log_growth).exp();
    let call = payoff.sign > 0.0;
    let mut price_at = |offset: usize, removed: usize| {
        let n = steps - removed;
        // Locate the paying suffix, reversing the node order for a put.
        let mut low = 0;
        let mut high = n + 1;
        while low < high {
            let mid = low.midpoint(high);
            let node = offset + if call { mid } else { n - mid };
            let growth = (2.0 * node as f64 - steps as f64) * width;
            if terminal_node_pays(payoff, spot, moneyness, growth) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        if low > n {
            return Some(0.0);
        }
        let mut tail =
            |prob| binomial_upper_tail(n, if call { prob } else { 1.0 - prob }, low, visits);
        let discount = n as f64 * log_discount;
        if let Some(payout) = payoff.payout() {
            return Some(scaled(payout, discount + tail(p)?.ln())).filter(|x| x.is_finite());
        }
        let forward = (2.0 * offset as f64 - removed as f64) * width + n as f64 * log_growth;
        let asset = scaled(spot * tail(tilted)?, discount + forward);
        if payoff.is_digital() {
            return Some(asset).filter(|x| x.is_finite());
        }
        let cash = scaled(payoff.strike * tail(p)?, discount);
        let price = payoff.sign * (asset - cash);
        (price.is_finite() && price > 1e-5 * asset.max(cash)).then_some(price)
    };
    let price = price_at(0, 0)?;
    let mut nodes = [0.0; 3];
    if level > 0 {
        for (offset, node) in nodes.iter_mut().enumerate().take(level + 1) {
            *node = price_at(offset, level)?;
        }
    }
    Some((price, nodes))
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Validated positive i32 step counts bound tree indices and fit exactly in f64."
)]
fn native(
    option: &impl OptionContract,
    payoff: Payoff,
    context: &PricingContext,
    settings: BinomialSettings,
    request: GreeksRequest,
    budget: Option<&RollbackWork>,
) -> Result<PricingResult> {
    let (rate, dividend) = flat_rates(context)?;
    let dt = time_step(option, context, settings)?;
    if crate::engines::deterministic::enabled(context) {
        return PricingResult::new(crate::engines::deterministic::vanilla(
            option, payoff, context,
        )?);
    }
    let spot = context.spot_price();
    if dt == 0.0 {
        return PricingResult::new(payoff.value(spot));
    }
    let no_early_exercise =
        !payoff.is_american() || super::no_early_exercise(payoff.sign > 0.0, rate, dividend);
    if !no_early_exercise {
        settings.validate_rollback()?;
    }
    let (width, up, down, discount, p) = parameters(context, dt)?;
    let steps = settings.step_count as usize;
    let tail_level = if request.has(Greek::Gamma) {
        2.min(steps)
    } else {
        usize::from(request.has(Greek::Delta))
    };
    if no_early_exercise {
        crate::cancellation::check()?;
        // When even the least favorable node pays, differencing slopes only adds roundoff.
        let linear = tail_level > 0
            && !payoff.is_digital()
            && payoff.sign * log_ratio(spot, payoff.strike) >= steps as f64 * width;
        let tail_level = if linear { 0 } else { tail_level };
        let mut visits = 0;
        let terminal = terminal_tail_levels(
            payoff,
            spot,
            steps,
            [width, p, discount.log_factor],
            tail_level,
            &mut visits,
        );
        if let Some(budget) = budget {
            budget.charge(visits)?;
        }
        let (price, second) = if let Some(terminal) = terminal {
            terminal
        } else {
            if let Some(budget) = budget {
                budget.charge(steps as u64 + 1)?;
            }
            let log_spot = spot.ln();
            let log_strike = payoff.strike.ln();
            let log_moneyness = log_ratio(spot, payoff.strike);
            let cash = payoff.payout().map(f64::ln);
            let log_payoffs = (0..=steps)
                .map(|node| {
                    if node % 256 == 0 {
                        crate::cancellation::check()?;
                    }
                    let growth = (2.0 * node as f64 - steps as f64) * width;
                    if !terminal_node_pays(payoff, spot, log_moneyness, growth) {
                        return Ok(f64::NEG_INFINITY);
                    }
                    let log_asset = log_spot + growth;
                    if payoff.is_digital() {
                        return Ok(cash.unwrap_or(log_asset));
                    }
                    // Weight the terminal payoff before exponentiating any remote node.
                    let distance = payoff.sign * (log_moneyness + growth);
                    let paying_leg = if payoff.sign > 0.0 {
                        log_asset
                    } else {
                        log_strike
                    };
                    Ok(paying_leg + (-(-distance).exp_m1()).ln())
                })
                .collect::<Result<Vec<_>>>()?;
            terminal_levels(steps, p, discount.log_factor, tail_level, |node| {
                log_payoffs[node]
            })?
        };
        let price = if payoff.is_american() {
            price.max(payoff.value(spot))
        } else {
            price
        };
        if linear {
            let mut result = PricingResult::new(price)?;
            let delta = payoff.sign * (-dividend * dt * (steps - 1) as f64).exp();
            result.set(request, Greek::Delta, delta)?;
            if steps >= 2 {
                result.set(request, Greek::Gamma, 0.0)?;
            }
            return Ok(result);
        }
        let first = if tail_level == 2 {
            [
                discount.rollback(second[0], second[1], p),
                discount.rollback(second[1], second[2], p),
            ]
        } else {
            [second[0], second[1]]
        };
        return tree_result(
            price,
            first,
            second,
            spot,
            [up, down, up * up],
            request,
            steps,
        );
    }
    let [values] = full_american(
        [payoff],
        [spot, up, down],
        settings.step_count,
        |lower, upper| discount.rollback(lower, upper, p),
        budget,
    )?;
    values.with_greeks(payoff.sign, spot, [up, down, up * up], request, steps)
}

fn full_american<const N: usize>(
    payoffs: [Payoff; N],
    [spot, up, down]: [f64; 3],
    step_count: i32,
    rollback: impl Fn(f64, f64) -> f64,
    budget: Option<&RollbackWork>,
) -> Result<[AmericanTreeValues; N]> {
    let steps = step_count.unsigned_abs() as usize;
    let up_squared = up * up;
    let mut asset = spot * down.powi(step_count);
    if !up_squared.is_finite() || !asset.is_normal() {
        return Err(unstable());
    }
    let exercise =
        |asset: f64| payoffs.map(|payoff| (payoff.sign * (asset - payoff.strike)).max(0.0));
    let mut values = Vec::with_capacity(steps + 1);
    for node in 0..=steps {
        if node % 256 == 0 {
            crate::cancellation::check()?;
        }
        if !asset.is_finite() {
            return Err(unstable());
        }
        values.push(exercise(asset));
        asset *= up_squared;
    }
    if let Some(budget) = budget {
        budget.charge(rollback_nodes(steps) * N as u64)?;
    }

    let mut second = [[0.0; N]; 3];
    let mut lowest = spot * down.powi(step_count - 1);
    for level in (1..steps).rev() {
        crate::cancellation::check()?;
        if level == 1 {
            second.copy_from_slice(&values[..3]);
        }
        let mut asset = lowest;
        for node in 0..=level {
            let intrinsic = exercise(asset);
            let value = std::array::from_fn(|lane| {
                rollback(values[node][lane], values[node + 1][lane]).max(intrinsic[lane])
            });
            if value.iter().any(|v| !v.is_finite()) {
                return Err(unstable());
            }
            values[node] = value;
            asset *= up_squared;
        }
        lowest *= up;
    }

    crate::cancellation::check()?;
    let first = [values[0], values[1]];
    let intrinsic = exercise(spot);
    let lattice_intrinsic = exercise(lowest);
    let result: [_; N] = std::array::from_fn(|lane| {
        let continuation = rollback(first[0][lane], first[1][lane]);
        // Test immediate exercise against the original spot before using the rounded lattice root.
        let exercised = intrinsic[lane] > 0.0 && intrinsic[lane] > continuation;
        AmericanTreeValues {
            price: if exercised {
                intrinsic[lane]
            } else {
                continuation.max(lattice_intrinsic[lane])
            },
            first: first.map(|row| row[lane]),
            second: second.map(|row| row[lane]),
            exercised,
        }
    });
    if result.iter().any(|value| !value.price.is_finite()) {
        return Err(unstable());
    }
    Ok(result)
}

fn rollback_nodes(steps: usize) -> u64 {
    let steps = steps as u64;
    steps * (steps + 1) / 2
}

#[cfg(test)]
#[test]
fn european_probability_band_charges_visits_to_the_batch_budget() -> Result<()> {
    let start = crate::Date::new(2025, 1, 1)?.start_of_day();
    let option = EuropeanOption::new(OptionType::Call, 100.0, start, start.add_days(365)?)?;
    let context = PricingContext::new(
        crate::BlackScholesMertonParameters::new(0.03, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
        step_count: 1_000_000,
        ..Default::default()
    })?;
    let payoff = Payoff::vanilla(option.option_type(), option.strike(), false);
    let budget = RollbackWork::default();
    budget.charge(999_980_000)?;
    assert!(engine.price_vanilla(&option, payoff, &context, Some(&budget))? > 0.0);
    assert!(matches!(
        engine.price_vanilla(&option, payoff, &context, Some(&budget)),
        Err(Error::InvalidInput(message)) if message.contains("one billion grid updates")
    ));
    Ok(())
}

#[cfg(test)]
#[test]
fn european_terminal_sum_charges_every_node_to_the_batch_budget() -> Result<()> {
    let start = crate::Date::new(2025, 1, 1)?.start_of_day();
    let option = EuropeanOption::new(OptionType::Call, 650.0, start, start.add_days(365)?)?;
    let context = PricingContext::new(
        crate::BlackScholesMertonParameters::new(0.03, 0.02, 0.2)?,
        100.0,
        start,
    )?;
    let payoff = Payoff::vanilla(option.option_type(), option.strike(), false);
    for step_count in [255, 256] {
        let engine = CoxRossRubinsteinVanillaEngine::new(BinomialVanillaSettings {
            step_count,
            ..Default::default()
        })?;
        let budget = RollbackWork::default();
        budget.charge(1_000_000_000 - u64::from(step_count.unsigned_abs() + 1))?;
        let price = engine.price_vanilla(&option, payoff, &context, Some(&budget))?;
        assert!(price > 0.0);
        assert!(matches!(
            engine.price_vanilla(&option, payoff, &context, Some(&budget)),
            Err(Error::InvalidInput(message)) if message.contains("one billion grid updates")
        ));
    }
    Ok(())
}

fn tree_result(
    price: f64,
    first: [f64; 2],
    second: [f64; 3],
    spot: f64,
    [up, down, up_squared]: [f64; 3],
    request: GreeksRequest,
    steps: usize,
) -> Result<PricingResult> {
    let mut result = PricingResult::new(price)?;
    if request.has(Greek::Delta) {
        let denominator = spot * (up - down);
        if denominator.is_finite() && denominator != 0.0 {
            result.set(request, Greek::Delta, (first[1] - first[0]) / denominator)?;
        }
    }
    if request.has(Greek::Gamma) && steps >= 2 && up_squared.is_finite() {
        let slope = |change: f64, width: f64| {
            let spacing = spot * width;
            if spacing.is_infinite() {
                change / width / spot
            } else {
                change / spacing
            }
        };
        let high = slope(second[2] - second[1], up_squared - 1.0);
        let low = slope(second[1] - second[0], 1.0 - down * down);
        let gamma = slope(high - low, 0.5 * (up_squared - down * down));
        if gamma.is_finite() {
            result.set(request, Greek::Gamma, gamma)?;
        }
    }
    Ok(result)
}

macro_rules! vanilla_pricing {
    ($option:ty, $american:expr) => {
        impl PricingEngine<$option> for CoxRossRubinsteinVanillaEngine {
            fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
                flat_rates(context).map(|_| ())
            }

            fn greek_method(
                &self,
                option: &$option,
                context: &PricingContext,
            ) -> Result<crate::GreekMethod> {
                <Self as PricingEngine<$option>>::validate_applicability(self, context)?;
                Ok(crate::GreekMethod::for_valuation(
                    option,
                    context,
                    if crate::engines::deterministic::enabled(context) {
                        crate::GreekMethod::Numerical
                    } else {
                        crate::GreekMethod::Mixed
                    },
                ))
            }

            fn price(&self, option: &$option, context: &PricingContext) -> Result<f64> {
                self.price_vanilla(
                    option,
                    Payoff::vanilla(option.option_type(), option.strike(), $american),
                    context,
                    None,
                )
            }

            fn price_with_greeks_with_settings(
                &self,
                option: &$option,
                context: &PricingContext,
                request: GreeksRequest,
                settings: crate::NumericalShiftSettings,
            ) -> Result<PricingResult> {
                context.natural_bsm_parameters()?;
                flat_rates(context)?;
                settings.validate()?;
                if let Some(tolerance) = self.rollback_tolerance.filter(|_| $american) {
                    time_step(option, context, self.settings)?;
                    return self.banded_greeks(
                        option,
                        Payoff::vanilla(option.option_type(), option.strike(), true),
                        context,
                        request,
                        settings,
                        tolerance,
                    );
                }
                let evaluate = |context: &PricingContext, request| {
                    native(
                        option,
                        Payoff::vanilla(option.option_type(), option.strike(), $american),
                        context,
                        self.settings,
                        request,
                        None,
                    )
                };
                crate::risk::numerical::complete_greeks_with_pair(
                    option,
                    context,
                    request,
                    settings,
                    true,
                    evaluate(context, request)?,
                    evaluate,
                    |scenario| flat_rates(scenario).map(|_| ()),
                    |_, _, _| Ok(None),
                )
            }
            fn prepare_implied_volatility(
                &self,
                option: &$option,
                context: &PricingContext,
                settings: ImpliedVolatilitySettings,
            ) -> Result<ImpliedVolatilitySettings> {
                prepare_implied(option, context, self.settings, settings)
            }
        }
    };
}
vanilla_pricing!(EuropeanOption, false);
vanilla_pricing!(AmericanOption, true);

/// Prices European cash-or-nothing and asset-or-nothing contracts with a CRR tree.
///
/// The default uses 257 steps so there is no terminal node at the initial spot.
/// A digital price is sensitive to how the strike aligns with the terminal nodes.
/// Supports only node delta/gamma; other requested Greeks are absent.
/// Values own their settings; shared instances support concurrent pricing.
/// See [`Self::price_with_greeks`] for an example.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoxRossRubinsteinDigitalEngine {
    settings: BinomialSettings,
}

impl Default for CoxRossRubinsteinDigitalEngine {
    fn default() -> Self {
        Self {
            settings: BinomialSettings { step_count: 257 },
        }
    }
}

impl CoxRossRubinsteinDigitalEngine {
    /// Creates an engine after validating the step count.
    ///
    /// See [`BinomialSettings::validate`] for a settings example.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] outside 1 through 1,000,000 steps.
    pub fn new(settings: BinomialSettings) -> Result<Self> {
        settings.validate()?;
        Ok(Self { settings })
    }

    /// Returns owned settings. See [`Self::new`] for an example.
    pub fn settings(&self) -> BinomialSettings {
        self.settings
    }

    fn native(
        self,
        option: &DigitalOption,
        context: &PricingContext,
        request: GreeksRequest,
    ) -> Result<PricingResult> {
        native(
            option,
            Payoff::digital(option),
            context,
            self.settings,
            request,
            None,
        )
    }
}

impl PricingEngine<DigitalOption> for CoxRossRubinsteinDigitalEngine {
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        flat_rates(context).map(|_| ())
    }

    fn greek_method(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
    ) -> Result<crate::GreekMethod> {
        <Self as PricingEngine<DigitalOption>>::validate_applicability(self, context)?;
        Ok(crate::engines::spot_greek_method(
            option,
            context,
            crate::GreekMethod::Native,
        ))
    }

    /// Prices a European digital, settling strictly in the money at expiry.
    ///
    /// See [`Self::price_with_greeks`] for an example.
    ///
    /// # Errors
    ///
    /// Reuses [`CoxRossRubinsteinVanillaEngine::price`] errors and validation order.
    fn price(&self, option: &DigitalOption, context: &PricingContext) -> Result<f64> {
        context.natural_bsm_parameters()?;
        Ok(self
            .native(option, context, GreeksRequest::new([]))?
            .price())
    }

    /// Returns requested node delta/gamma; all other Greeks are absent.
    ///
    /// Terminal stencils use the request's spot shift. See [`Self::price_with_greeks`]
    /// for estimation with default shifts.
    /// One-step gamma is absent before expiry. Expiry spot Greeks follow terminal payoffs.
    ///
    /// # Errors
    ///
    /// Checks flat-rate applicability before shift validation, then reuses
    /// [`Self::price`] errors. Requested measures other than delta and gamma
    /// have [`crate::GreekStatus::Unsupported`]; empty requests select price only.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{PricingEngine, CoxRossRubinsteinDigitalEngine, DigitalOption,
    ///     BlackScholesMertonParameters, Date, OptionType, PricingContext, Greek, GreeksRequest};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0,
    ///     start, Date::new(2026, 1, 1)?.start_of_day())?;
    /// let context = PricingContext::new(
    ///     BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
    /// let result = CoxRossRubinsteinDigitalEngine::default().price_with_greeks(
    ///     &option, &context, GreeksRequest::all())?;
    /// assert!(result.require(Greek::Delta)? > 0.0);
    /// assert!(result.get(Greek::Vega).is_none());
    /// # Ok(()) }
    /// ```
    fn price_with_greeks_with_settings(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
        request: GreeksRequest,
        settings: crate::NumericalShiftSettings,
    ) -> Result<PricingResult> {
        super::greeks(self, option, context, request, settings, || {
            self.native(option, context, request)
        })
    }
    fn prepare_implied_volatility(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
        settings: ImpliedVolatilitySettings,
    ) -> Result<ImpliedVolatilitySettings> {
        prepare_implied(option, context, self.settings, settings)
    }
}

#[derive(Clone, Copy)]
struct StepDiscount {
    log_factor: f64,
    factor: f64,
}

impl StepDiscount {
    #[inline]
    fn rollback(self, lower: f64, upper: f64, probability: f64) -> f64 {
        if self.factor.is_normal() {
            self.rollback_normal(lower, upper, probability)
        } else {
            self.rollback_scaled(lower, upper, probability)
        }
    }

    fn rollback_normal(self, lower: f64, upper: f64, probability: f64) -> f64 {
        self.factor * ((1.0 - probability) * lower + probability * upper)
    }

    #[cold]
    #[inline(never)]
    fn rollback_scaled(self, lower: f64, upper: f64, probability: f64) -> f64 {
        // Combine each node with its probability and discount before restoring its scale.
        scaled(lower, self.log_factor + (-probability).ln_1p())
            + scaled(upper, self.log_factor + probability.ln())
    }
}

fn parameters(context: &PricingContext, dt: f64) -> Result<(f64, f64, f64, StepDiscount, f64)> {
    let (rate, dividend) = flat_rates(context)?;
    let width = context.natural_bsm_parameters()?.volatility() * dt.sqrt();
    tree_parameters(rate, (rate - dividend) * dt, width, dt)
}

#[expect(
    clippy::float_cmp,
    reason = "Exactly collapsed up/down factors make the tree unrepresentable."
)]
fn tree_parameters(
    rate: f64,
    carry: f64,
    width: f64,
    dt: f64,
) -> Result<(f64, f64, f64, StepDiscount, f64)> {
    let up = width.exp();
    let down = 1.0 / up;
    let log_factor = -rate * dt;
    let span = (2.0 * width).exp_m1();
    let p = if span.is_finite() {
        (carry + width).exp_m1() / span
    } else {
        // Divide both terms by exp(2 * width). The scaled denominator rounds to one.
        (carry - width).exp() * -(-(carry + width)).exp_m1()
    };
    if !up.is_finite()
        || !down.is_finite()
        || up == down
        || !log_factor.is_finite()
        || !(0.0..=1.0).contains(&p)
        || (p == 0.0 && carry != -width)
    {
        return Err(unstable());
    }
    Ok((
        width,
        up,
        down,
        StepDiscount {
            log_factor,
            factor: log_factor.exp(),
        },
        p,
    ))
}
