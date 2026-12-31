//! Algorithm-specific engine settings, batch traits, and pricing results.
//!
//! Use [`crate::PricingEngine`] to price contracts with the concrete engines
//! at the crate root. See [`crate::FiniteDifferenceVanillaEngine::new`] for
//! configuring an engine and [`FiniteDifferenceEngine::solve`] for reusing a
//! solution across spot prices.

use crate::{
    BinaryPayoff, DigitalOption, Error, Greek, GreeksRequest, NumericalShiftSettings, OptionType,
    PricingContext, PricingEngine, PricingResult, Result, instruments::OptionContract,
};
use std::borrow::Cow;
use std::sync::{
    OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering},
};

pub(crate) mod analytic;
pub(crate) mod binomial;
mod curve;
pub(crate) mod deterministic;
pub(crate) mod finite_difference;
pub(crate) mod monte_carlo;
pub(crate) mod quadrature;

pub use analytic::heston::HestonIntegrationSettings;
pub use binomial::{BinomialSettings, BinomialVanilla, BinomialVanillaSettings};
pub use finite_difference::heston::HestonFiniteDifferenceSettings;
pub use finite_difference::{
    FiniteDifferenceEngine, FiniteDifferenceScheme, FiniteDifferenceSettings,
    FiniteDifferenceSolution, VanillaBatchEngine,
};
pub use monte_carlo::{
    MonteCarloEstimate, MonteCarloGridSettings, MonteCarloSampling, MonteCarloSettings,
    MonteCarloUncertaintyStatus, configure_monte_carlo_pool,
};
pub use quadrature::{QuadratureSettings, QuadratureVanillaSettings};

fn validate_strikes(strikes: &[f64]) -> Result<()> {
    for &strike in strikes {
        crate::cancellation::check()?;
        crate::error::finite(strike, true, "strike")?;
    }
    Ok(())
}

fn quote_distinct_strikes(
    strikes: &[f64],
    quote: impl FnOnce(&[f64]) -> Result<Vec<f64>>,
) -> Result<Vec<f64>> {
    let groups = StrikeGroups::new(strikes)?;
    if groups.indices.is_empty() {
        return quote(strikes);
    }
    groups.restore(quote(&groups.unique()?)?)
}

struct StrikeGroups<'a> {
    strikes: &'a [f64],
    indices: Vec<usize>,
}

impl<'a> StrikeGroups<'a> {
    fn new(strikes: &'a [f64]) -> Result<Self> {
        let mut indices = Vec::new();
        if strikes.is_sorted_by(|a, b| a < b) {
            return Ok(Self { strikes, indices });
        }
        indices
            .try_reserve_exact(strikes.len())
            .map_err(Self::workspace_error)?;
        indices.extend(0..strikes.len());
        indices.sort_unstable_by(|&i, &j| strikes[i].total_cmp(&strikes[j]));
        crate::cancellation::check()?;
        Ok(Self { strikes, indices })
    }

    fn workspace_error(_: std::collections::TryReserveError) -> Error {
        Error::ComputationFailure("cannot reserve strike batch workspace".into())
    }

    fn groups(&self) -> impl Iterator<Item = &[usize]> {
        self.indices
            .chunk_by(|&i, &j| self.strikes[i].to_bits() == self.strikes[j].to_bits())
    }

    fn unique(&self) -> Result<Cow<'a, [f64]>> {
        if self.indices.is_empty() {
            return Ok(Cow::Borrowed(self.strikes));
        }
        let mut unique = Vec::new();
        unique
            .try_reserve_exact(self.strikes.len())
            .map_err(Self::workspace_error)?;
        for group in self.groups() {
            crate::cancellation::check()?;
            unique.push(self.strikes[group[0]]);
        }
        Ok(Cow::Owned(unique))
    }

    fn restore(&self, quotes: impl IntoIterator<Item = f64>) -> Result<Vec<f64>> {
        let mut prices = Vec::new();
        prices
            .try_reserve_exact(self.strikes.len())
            .map_err(Self::workspace_error)?;
        if self.indices.is_empty() {
            for quote in quotes {
                crate::cancellation::check()?;
                prices.push(quote);
            }
            return Ok(prices);
        }
        prices.resize(self.strikes.len(), 0.0);
        for (group, quote) in self.groups().zip(quotes) {
            for chunk in group.chunks(1024) {
                crate::cancellation::check()?;
                for &index in chunk {
                    prices[index] = quote;
                }
            }
        }
        Ok(prices)
    }
}

fn validate_rollback_work(spatial_steps: u64, time_steps: u64) -> Result<()> {
    if spatial_steps.saturating_mul(time_steps) > 1_000_000_000 {
        return Err(Error::InvalidInput(
            "rollback exceeds one billion grid updates; reduce grid step counts".into(),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct RollbackWork(AtomicU64);

impl RollbackWork {
    fn charge(&self, work: u64) -> Result<()> {
        let mut used = self.0.load(Ordering::Relaxed);
        loop {
            let total = used.saturating_add(work);
            validate_rollback_work(1, total)?;
            match self
                .0
                .compare_exchange_weak(used, total, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return Ok(()),
                Err(current) => used = current,
            }
        }
    }
}

fn rollback_pool() -> Option<(&'static rayon::ThreadPool, usize)> {
    static PROCESS: AtomicU32 = AtomicU32::new(0);
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let available = std::thread::available_parallelism().ok()?.get().min(4);
    if available < 2 {
        return None;
    }
    let pid = std::process::id();
    if PROCESS
        .compare_exchange(0, pid, Ordering::Relaxed, Ordering::Relaxed)
        .is_err_and(|owner| owner != pid)
    {
        // A forked child can price serially even if the parent was initializing the pool.
        return None;
    }
    let pool = POOL
        .get_or_init(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(available)
                .thread_name(|index| format!("kiyosi-rollback-{index}"))
                .build()
                .ok()
        })
        .as_ref()?;
    Some((pool, available.min(pool.current_num_threads())))
}

fn flat_rates(context: &PricingContext) -> Result<(f64, f64)> {
    let model = context.natural_bsm_parameters()?;
    Ok((model.flat_risk_free_rate()?, model.flat_dividend_yield()?))
}

fn spot_greek_method(
    option: &impl OptionContract,
    context: &PricingContext,
    native: crate::GreekMethod,
) -> crate::GreekMethod {
    let method = if deterministic::enabled(context) {
        crate::GreekMethod::NumericalWithSpotControl
    } else {
        native
    };
    crate::GreekMethod::for_valuation(option, context, method)
}

fn greeks<I: OptionContract>(
    engine: &impl PricingEngine<I>,
    option: &I,
    context: &PricingContext,
    request: GreeksRequest,
    shifts: NumericalShiftSettings,
    native: impl FnOnce() -> Result<PricingResult>,
) -> Result<PricingResult> {
    engine.validate_applicability(context)?;
    shifts.validate()?;
    let supported = GreeksRequest::new([Greek::Delta, Greek::Gamma]);
    if deterministic::enabled(context) {
        let supported_request = GreeksRequest::new(
            [Greek::Delta, Greek::Gamma]
                .into_iter()
                .filter(|&greek| request.has(greek)),
        );
        return crate::numerical_greeks(engine, option, context, supported_request, shifts)
            .map(|result| result.with_request(request, supported));
    }
    let result = native()?.with_request(request, supported);
    crate::risk::numerical::expiry_greeks(option, context, shifts, result, |context| {
        engine.price(option, context)
    })
}

// With flat rates of these signs, discounted intrinsic value dominates immediate exercise.
fn no_early_exercise(call: bool, rate: f64, dividend: f64) -> bool {
    if call {
        rate >= 0.0 && dividend <= 0.0
    } else {
        rate <= 0.0 && dividend >= 0.0
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Payoff {
    strike: f64,
    sign: f64,
    kind: PayoffKind,
}

#[derive(Clone, Copy, PartialEq)]
enum PayoffKind {
    European,
    American,
    Digital(BinaryPayoff),
}

impl Payoff {
    fn vanilla(option_type: OptionType, strike: f64, american: bool) -> Self {
        Self {
            strike,
            sign: if option_type == OptionType::Call {
                1.0
            } else {
                -1.0
            },
            kind: if american {
                PayoffKind::American
            } else {
                PayoffKind::European
            },
        }
    }

    fn digital(option: &DigitalOption) -> Self {
        Self {
            kind: PayoffKind::Digital(
                option
                    .payout()
                    .map_or(BinaryPayoff::Asset, BinaryPayoff::Cash),
            ),
            ..Self::vanilla(option.option_type(), option.strike(), false)
        }
    }

    fn is_american(self) -> bool {
        matches!(self.kind, PayoffKind::American)
    }

    fn is_digital(self) -> bool {
        matches!(self.kind, PayoffKind::Digital(_))
    }

    fn payout(self) -> Option<f64> {
        match self.kind {
            PayoffKind::Digital(BinaryPayoff::Cash(amount)) => Some(amount),
            _ => None,
        }
    }

    fn value(self, spot: f64) -> f64 {
        match self.kind {
            PayoffKind::Digital(payment) => {
                if self.sign * (spot - self.strike) > 0.0 {
                    match payment {
                        BinaryPayoff::Cash(amount) => amount,
                        BinaryPayoff::Asset => spot,
                    }
                } else {
                    0.0
                }
            }
            PayoffKind::European | PayoffKind::American => {
                (self.sign * (spot - self.strike)).max(0.0)
            }
        }
    }
}
