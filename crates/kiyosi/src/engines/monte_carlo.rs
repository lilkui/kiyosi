use std::{
    f64::consts::TAU,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

use rayon::prelude::*;

use super::{greeks, quote_distinct_strikes};
use crate::numerics::discounted_product;
use crate::{
    Error, EuropeanOption, GreeksRequest, NumericalShiftSettings, OptionType, PricingContext,
    PricingEngine, PricingResult, Result,
};

const BLOCK_SIZE: usize = 256;
const PATH_CHECK_INTERVAL: usize = 1024;
const DEFAULT_STEP_COUNT: i32 = 50;
const SCHEDULED_WORKSPACE_BUDGET: usize = 1 << 30;
const TERMINAL_PEAK_SCALING_WIDTH: f64 = 25.0;

macro_rules! impl_resolved_seed {
    () => {
        /// Returns a replayable engine, drawing a seed only when none is configured.
        ///
        /// The returned engine preserves all other sampling settings. See
        /// [`crate::MonteCarloVanillaEngine::with_resolved_seed`] for an example.
        ///
        /// # Errors
        ///
        /// Returns [`crate::Error::Io`] if system entropy is unavailable.
        pub fn with_resolved_seed(&self) -> crate::Result<Self> {
            Ok(Self {
                settings: self.settings.with_resolved_seed()?,
            })
        }
    };
}

macro_rules! prepare_seeded_request {
    ($engine:expr, $settings:expr) => {{
        if $settings.seed.is_some() {
            Ok(None)
        } else {
            Ok(Some(Box::new($engine.with_resolved_seed()?)))
        }
    }};
}

mod accumulator;
mod american;
pub(crate) use american::AmericanPathCache;
mod asian;
pub use asian::MonteCarloAsianEngine;
mod autocallable;
mod barrier;
mod digital;
mod double_barrier;
mod sobol;
pub(crate) use sobol::RequestCache;

pub use accumulator::MonteCarloAccumulatorEngine;
pub use autocallable::MonteCarloAutocallableEngine;
pub use barrier::MonteCarloBarrierEngine;
pub use digital::MonteCarloDigitalEngine;

/// Checks the workspace limit shared by the American and arithmetic Asian strike batches.
///
/// See [`MonteCarloVanillaEngine::price_strikes`] and
/// [`MonteCarloAsianEngine::price_strikes`] for pricing examples.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] if the strike count exceeds the workspace limit.
#[doc(hidden)]
pub fn validate_monte_carlo_strike_batch_size(count: usize) -> Result<()> {
    // Allow for the input vector, sorted indices and both quote vectors.
    // Python drops the input before export. Allow up to 32 bytes for a boxed
    // float, two pointers in the staging list and one in the result tuple.
    const BYTES_PER_STRIKE: usize = 64;
    if count > SCHEDULED_WORKSPACE_BUDGET / BYTES_PER_STRIKE {
        return Err(Error::InvalidInput(
            "Monte Carlo strike batch workspace exceeds 1 GiB".into(),
        ));
    }
    Ok(())
}

/// Selects terminal sampling independently of antithetic pairing.
///
/// See [`MonteCarloVanillaEngine::new`] for a Sobol example.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonteCarloSampling {
    /// Uses pseudorandom PCG32 streams (the default).
    #[default]
    PseudoRandom,
    /// Uses seeded Sobol points with linear matrix scrambling (LMS) and a digital shift.
    Sobol,
}

/// Configures terminal, Asian, barrier, autocallable, accumulator or American CPU sampling.
///
/// Grid sizes belong to [`MonteCarloGridSettings`].
///
/// See [`MonteCarloVanillaEngine::new`] for an example.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonteCarloSettings {
    /// Sets the exact path count, from 1 through 10,000,000; defaults to 131,072.
    pub path_count: i32,
    /// Selects a reproducible stream, or system entropy when absent (the default).
    pub seed: Option<u64>,
    /// Caps CPU workers per call; defaults to 0 (automatic).
    ///
    /// One runs on the calling thread. Positive caps are also limited by
    /// available CPUs and simulation blocks.
    /// Parallel calls share a library-owned pool. This cap limits active work,
    /// not pool creation; [`configure_monte_carlo_pool`] caps created workers.
    pub max_active_workers: i32,
    /// Selects pseudorandom (default) or Sobol sampling; Sobol requires power-of-two paths.
    pub sampling: MonteCarloSampling,
    /// Pairs Z and -Z (default `false`), keeping exact paths and one unpaired path if odd.
    pub antithetic: bool,
}

impl Default for MonteCarloSettings {
    fn default() -> Self {
        Self {
            path_count: 131_072,
            seed: None,
            max_active_workers: 0,
            sampling: MonteCarloSampling::PseudoRandom,
            antithetic: false,
        }
    }
}

/// Configures sampling and the time grid for vanilla or Asian Monte Carlo engines.
///
/// Engine construction validates sampling and product-specific grid limits.
/// See [`MonteCarloVanillaEngine::settings`] for a complete configuration round-trip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonteCarloGridSettings {
    /// Sets the shared path, seed, thread and sampling controls.
    pub sampling: MonteCarloSettings,
    /// Sets integration or exercise intervals; defaults to 50.
    ///
    /// Vanilla construction accepts 1 through 10,000; Asian construction requires
    /// at least 2. American exercise pricing also requires at least 2.
    pub step_count: i32,
}

impl Default for MonteCarloGridSettings {
    fn default() -> Self {
        Self {
            sampling: MonteCarloSettings::default(),
            step_count: DEFAULT_STEP_COUNT,
        }
    }
}

impl From<MonteCarloSettings> for MonteCarloGridSettings {
    fn from(sampling: MonteCarloSettings) -> Self {
        Self {
            sampling,
            ..Default::default()
        }
    }
}

impl MonteCarloSettings {
    fn validate_solver_seed(self) -> Result<()> {
        if self.seed.is_none() {
            return Err(Error::InvalidInput(
                "implied-parameter solvers require an explicit seed; call with_resolved_seed() before solving".into(),
            ));
        }
        Ok(())
    }

    fn with_resolved_seed(self) -> Result<Self> {
        Ok(Self {
            seed: Some(self.resolved_seed()?),
            ..self
        })
    }

    fn resolved_seed(self) -> Result<u64> {
        if let Some(seed) = self.seed {
            return Ok(seed);
        }
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|error| Error::Io(error.into()))?;
        Ok(u64::from_ne_bytes(bytes))
    }

    /// Validates sampling controls without drawing randomness.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for paths outside 1 through 10,000,000,
    /// a negative worker cap, or a non-power-of-two Sobol path count.
    /// Each engine validates its own step count.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::engines::{MonteCarloSampling, MonteCarloSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// let settings = MonteCarloSettings {
    ///     path_count: 4096, sampling: MonteCarloSampling::Sobol, ..Default::default()
    /// };
    /// settings.validate()?;
    /// # Ok(()) }
    /// ```
    pub fn validate(&self) -> Result<()> {
        if !(1..=10_000_000).contains(&self.path_count) {
            return Err(Error::InvalidInput(
                "path_count must be between 1 and 10000000".into(),
            ));
        }
        if self.max_active_workers < 0 {
            return Err(Error::InvalidInput(
                "max_active_workers must be nonnegative".into(),
            ));
        }
        if self.sampling == MonteCarloSampling::Sobol
            && !self.path_count.unsigned_abs().is_power_of_two()
        {
            return Err(Error::InvalidInput(
                "path_count must be a power of two for Sobol sampling".into(),
            ));
        }
        Ok(())
    }

    fn validate_path_steps(self, dimensions: usize) -> Result<()> {
        if (self.path_count.unsigned_abs() as usize).saturating_mul(dimensions) > 1_000_000_000 {
            return Err(Error::InvalidInput(
                "Monte Carlo simulation exceeds one billion path steps; reduce paths or sampling dimensions"
                    .into(),
            ));
        }
        Ok(())
    }

    fn sample_count(self) -> usize {
        (self.path_count.unsigned_abs() as usize).div_ceil(if self.antithetic { 2 } else { 1 })
    }

    fn validate_scheduled_workspace<T>(self, dimensions: usize) -> Result<()> {
        self.validate_path_steps(dimensions)?;
        let blocks = self.sample_count().div_ceil(BLOCK_SIZE);
        // Each active worker owns one block's normal buffer and, for Sobol, its cursor.
        let workers = if self.max_active_workers == 0 {
            blocks
        } else {
            blocks.min(self.max_active_workers.unsigned_abs() as usize)
        };
        let mut bytes_per_step = size_of::<T>() + workers * size_of::<f64>();
        if self.sampling == MonteCarloSampling::Sobol {
            sobol::validate_dimensions(dimensions)?;
            bytes_per_step += sobol::SEQUENCE_BYTES_PER_DIMENSION + workers * size_of::<u64>();
        }
        if dimensions.saturating_mul(bytes_per_step) > SCHEDULED_WORKSPACE_BUDGET {
            return Err(Error::InvalidInput(
                "Monte Carlo transition and sampling workspace exceeds 1 GiB; reduce observations or active workers"
                    .into(),
            ));
        }
        Ok(())
    }

    fn scheduled_steps<T>(self, dimensions: usize) -> Result<Vec<T>> {
        self.validate_scheduled_workspace::<T>(dimensions)?;
        Ok(Vec::with_capacity(dimensions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strike_batch_limit_accounts_for_export_workspace() -> Result<()> {
        let limit = 1 << 24;
        validate_monte_carlo_strike_batch_size(limit)?;
        assert!(matches!(
            validate_monte_carlo_strike_batch_size(limit + 1),
            Err(Error::InvalidInput(message)) if message.contains("strike batch workspace")
        ));
        Ok(())
    }

    #[test]
    fn increasing_strikes_reach_the_pricer_without_copying() -> Result<()> {
        let strikes = [90.0, 100.0, 110.0];
        quote_distinct_strikes(&strikes, |unique| {
            assert!(std::ptr::eq(unique, strikes.as_slice()));
            Ok(vec![1.0, 2.0, 3.0])
        })?;
        Ok(())
    }

    #[test]
    fn strike_batch_quotes_each_strike_once_and_preserves_order() -> Result<()> {
        let prices = quote_distinct_strikes(&[110.0, 90.0, 110.0, 100.0, 90.0], |unique| {
            assert_eq!(unique, [90.0, 100.0, 110.0]);
            Ok(vec![1.0, 2.0, 3.0])
        })?;
        assert_eq!(prices, [3.0, 1.0, 3.0, 2.0, 1.0]);
        Ok(())
    }

    #[test]
    fn scheduled_workspace_counts_transitions_and_concurrent_sample_buffers() -> Result<()> {
        type BarrierStep = (f64, f64, f64, Option<(f64, Option<f64>)>);
        type WideStep = [f64; 64];
        let settings = MonteCarloSettings {
            path_count: 1,
            ..Default::default()
        };
        let limit = SCHEDULED_WORKSPACE_BUDGET / (size_of::<BarrierStep>() + size_of::<f64>());
        settings.validate_scheduled_workspace::<BarrierStep>(limit)?;
        assert!(matches!(
            settings.scheduled_steps::<BarrierStep>(limit + 1),
            Err(Error::InvalidInput(message)) if message.contains("workspace")
        ));

        let limit = SCHEDULED_WORKSPACE_BUDGET / (size_of::<WideStep>() + size_of::<f64>());
        let parallel = MonteCarloSettings {
            path_count: 257,
            max_active_workers: 2,
            ..settings
        };
        assert!(matches!(
            parallel.validate_scheduled_workspace::<WideStep>(limit),
            Err(Error::InvalidInput(message)) if message.contains("workspace")
        ));
        MonteCarloSettings {
            max_active_workers: 1,
            ..parallel
        }
        .validate_scheduled_workspace::<WideStep>(limit)?;
        MonteCarloSettings {
            antithetic: true,
            ..parallel
        }
        .validate_scheduled_workspace::<WideStep>(limit)?;
        Ok(())
    }

    #[test]
    fn cancelled_parallel_work_restores_worker_scopes() -> Result<()> {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let token = crate::CancellationToken::default();
        let visited = AtomicUsize::new(0);
        let inherited = AtomicBool::new(false);
        let mut blocks = vec![usize::MAX; 1024];
        let result = token.run(|| {
            run_blocks(&mut blocks, 2, |block| {
                visited.fetch_add(1, Ordering::Relaxed);
                if block == 0 {
                    token.cancel();
                    inherited.store(
                        matches!(
                            crate::cancellation::check(),
                            Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted
                        ),
                        Ordering::Relaxed,
                    );
                }
                Ok(block)
            })
        });
        assert!(
            matches!(result, Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted)
        );
        assert!(inherited.load(Ordering::Relaxed));
        assert!(visited.load(Ordering::Relaxed) < blocks.len());
        run_blocks(&mut blocks, 2, |block| {
            assert!(crate::cancellation::check().is_ok());
            Ok(block)
        })?;
        assert!(
            blocks
                .iter()
                .enumerate()
                .all(|(index, &block)| index == block)
        );
        Ok(())
    }

    #[test]
    fn cancellation_stops_sampling_before_all_paths_run() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let token = crate::CancellationToken::default();
        let samples = AtomicUsize::new(0);
        let result = token.run(|| {
            path_samples(
                MonteCarloSettings {
                    path_count: 4096,
                    seed: Some(42),
                    max_active_workers: 2,
                    ..Default::default()
                },
                1,
                false,
                |_| {
                    samples.fetch_add(1, Ordering::Relaxed);
                    token.cancel();
                    Ok([1.0])
                },
            )
        });
        assert!(
            matches!(result, Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted)
        );
        assert!(samples.load(Ordering::Relaxed) < 4096);
    }

    #[test]
    fn dense_sampling_cancels_between_path_chunks() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        for antithetic in [false, true] {
            let token = crate::CancellationToken::default();
            let payoffs = AtomicUsize::new(0);
            let result = token.run(|| {
                let sampled = path_samples(
                    MonteCarloSettings {
                        path_count: 64,
                        seed: Some(42),
                        antithetic,
                        max_active_workers: 1,
                        ..Default::default()
                    },
                    4096,
                    false,
                    |_| {
                        payoffs.fetch_add(1, Ordering::Relaxed);
                        token.cancel();
                        Ok([1.0])
                    },
                );
                assert!(matches!(&sampled, Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted));
                sampled
            });
            assert!(
                matches!(result, Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted)
            );
            assert_eq!(payoffs.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn sampling_failures_stop_work_and_leave_workers_usable() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for max_active_workers in [1, 2] {
            let settings = MonteCarloSettings {
                path_count: 65_536,
                seed: Some(42),
                max_active_workers,
                ..Default::default()
            };
            let calls = AtomicUsize::new(0);
            let error = path_samples::<1>(settings, 1, false, |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                Err(io::Error::from_raw_os_error(13).into())
            })
            .err()
            .expect("sampling must propagate the payoff error");
            assert!(matches!(error, Error::Io(native) if native.raw_os_error() == Some(13)));
            assert!(
                (1..=max_active_workers)
                    .contains(&i32::try_from(calls.load(Ordering::Relaxed)).unwrap())
            );
            let ([sample], _, _) = path_samples(settings, 1, false, |_| Ok([7.0]))?;
            assert_eq!(sample.count, 65_536);
            assert_eq!(sample.scale * sample.mean, 7.0);
        }
        Ok(())
    }

    #[test]
    fn lazy_paths_preserve_seeded_draws_after_early_exit() -> Result<()> {
        for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
            for antithetic in [false, true] {
                let settings = MonteCarloSettings {
                    path_count: if sampling == MonteCarloSampling::Sobol {
                        2048
                    } else {
                        2049
                    },
                    seed: Some(42),
                    sampling,
                    antithetic,
                    max_active_workers: 2,
                };
                let payoff = |next: &mut dyn FnMut() -> f64| {
                    let first = next();
                    [first
                        + (0..if first < 0.0 { 3 } else { 11 })
                            .map(|_| next())
                            .sum::<f64>()]
                };
                for dimensions in [13, 14, 257] {
                    let (eager, eager_pairs, _) =
                        path_samples(settings, dimensions, true, |normals| {
                            let mut values = normals.iter().copied();
                            Ok(payoff(&mut || values.next().unwrap()))
                        })?;
                    let (lazy, lazy_pairs, _) =
                        path_samples_lazy(settings, dimensions, true, false, |path| {
                            Ok(payoff(&mut || path.normal()))
                        })?;
                    for (eager, lazy) in [(&eager[0], &lazy[0]), (&eager_pairs[0], &lazy_pairs[0])]
                    {
                        assert_eq!(eager.count, lazy.count);
                        assert_eq!(eager.scale.to_bits(), lazy.scale.to_bits());
                        assert_eq!(eager.mean.to_bits(), lazy.mean.to_bits());
                        assert_eq!(eager.m2.to_bits(), lazy.m2.to_bits());
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn configured_seeds_are_preserved() {
        for seed in [0, 42, u64::MAX] {
            let settings = MonteCarloSettings {
                path_count: 256,
                seed: Some(seed),
                max_active_workers: 1,
                sampling: MonteCarloSampling::Sobol,
                antithetic: true,
            };
            assert_eq!(settings.resolved_seed().unwrap(), seed);
            assert_eq!(settings.with_resolved_seed().unwrap(), settings);
        }
    }

    #[test]
    fn unseeded_settings_pin_one_seed_and_preserve_other_controls() {
        let settings = MonteCarloSettings {
            path_count: 256,
            max_active_workers: 1,
            sampling: MonteCarloSampling::Sobol,
            antithetic: true,
            ..Default::default()
        };
        let seeded = settings.with_resolved_seed().unwrap();
        assert!(seeded.seed.is_some());
        assert_eq!(seeded.path_count, 256);
        assert_eq!(seeded.max_active_workers, 1);
        assert_eq!(seeded.sampling, MonteCarloSampling::Sobol);
        assert!(seeded.antithetic);
        assert_eq!(seeded.with_resolved_seed().unwrap(), seeded);
        assert_eq!(settings.seed, None);
    }

    #[test]
    fn moments_collect_variance_only_when_requested() {
        for variance in [false, true] {
            let mut sample = Moments::default();
            for value in [-2.0, 4.0, 8.0] {
                sample.add(value, variance);
            }
            let mut merged = Moments::default();
            for value in [-2.0, 4.0, 8.0] {
                let mut part = Moments::default();
                part.add(value, variance);
                merged.merge(part, variance);
            }
            for result in [sample, merged] {
                assert_eq!(result.count, 3);
                assert_eq!(result.scale, 8.0);
                assert!((result.mean - 5.0 / 12.0).abs() < 1e-15);
                let expected = if variance { 19.0 / 24.0 } else { 0.0 };
                assert!((result.m2 - expected).abs() < 1e-15);
            }
        }
    }

    #[test]
    fn pool_configuration_bounds_created_workers_and_preserves_initialized_state() {
        let state = WorkerPool::default();
        for invalid in [0, -1] {
            assert!(matches!(
                state.configure(invalid),
                Err(Error::InvalidInput(_))
            ));
        }
        state.configure(4).unwrap();
        state.configure(2).unwrap();
        let pool = state.get(8).unwrap();
        assert_eq!(pool.current_num_threads(), 2);
        assert!(Arc::ptr_eq(&pool, &state.get(16).unwrap()));
        state.configure(2).unwrap();
        assert!(matches!(
            state.configure(3),
            Err(Error::UnsupportedOperation(_))
        ));
        assert!(matches!(state.configure(0), Err(Error::InvalidInput(_))));
        assert!(Arc::ptr_eq(&pool, &state.get(8).unwrap()));
        let state = WorkerPool::default();
        state.configure(4).unwrap();
        assert_eq!(state.get(2).unwrap().current_num_threads(), 2);
    }

    #[test]
    fn pool_configuration_before_initialization_does_not_take_the_pool_lock() {
        let state = WorkerPool::default();
        let guard = state.pool.lock().unwrap();
        let result = thread::scope(|scope| {
            let (send, receive) = std::sync::mpsc::channel();
            let state = &state;
            scope.spawn(move || send.send(state.configure(2)).unwrap());
            let result = receive.recv_timeout(std::time::Duration::from_secs(5));
            drop(guard);
            result
        });
        result.unwrap().unwrap();
        assert_eq!(state.get(8).unwrap().current_num_threads(), 2);
    }

    #[test]
    #[expect(clippy::cast_sign_loss, reason = "test counts are nonnegative.")]
    fn statistics_mode_preserves_samples_and_mean_reductions() {
        for sampling in [MonteCarloSampling::PseudoRandom, MonteCarloSampling::Sobol] {
            for path_count in [1, 2, 256, 257, 512] {
                if sampling == MonteCarloSampling::Sobol && path_count == 257 {
                    continue;
                }
                for antithetic in [false, true] {
                    for max_active_workers in [1, 2] {
                        let settings = MonteCarloSettings {
                            path_count,
                            seed: Some(42),
                            max_active_workers,
                            sampling,
                            antithetic,
                        };
                        let payoff = |normals: &[f64]| Ok([normals[0], normals[1] * 1e150]);
                        let (means, unused_pairs, _) =
                            path_samples(settings, 2, false, payoff).unwrap();
                        let (samples, pairs, _) = path_samples(settings, 2, true, payoff).unwrap();
                        for i in 0..2 {
                            assert_eq!(means[i].count, path_count as usize);
                            assert_eq!(means[i].scale.to_bits(), samples[i].scale.to_bits());
                            assert_eq!(means[i].mean.to_bits(), samples[i].mean.to_bits());
                            assert_eq!(means[i].m2, 0.0);
                            assert_eq!(unused_pairs[i].count, 0);
                            let statistics = sampling == MonteCarloSampling::PseudoRandom
                                && (!antithetic || path_count % 2 == 0);
                            if statistics && antithetic {
                                assert_eq!(pairs[i].count, path_count as usize / 2);
                            } else {
                                assert_eq!(pairs[i].count, 0);
                            }
                            if !statistics || antithetic {
                                assert_eq!(samples[i].m2, 0.0);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn serial_blocks_stay_on_the_calling_thread() {
        let caller = thread::current().id();
        for count in [0, 1, 513] {
            let mut blocks = vec![(usize::MAX, caller); count];
            run_blocks(&mut blocks, 1, |block| Ok((block, thread::current().id()))).unwrap();
            assert_eq!(
                blocks,
                (0..count).map(|block| (block, caller)).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn parallel_chunks_keep_the_partial_final_block_with_one_full_block() {
        let mut blocks = [256, 256, 256, 256, 1];
        let work: Vec<_> = balanced_block_chunks(&mut blocks, 4)
            .map(|(start, chunk)| (start, chunk.iter().sum::<usize>()))
            .collect();
        assert_eq!(work, [(0, 256), (1, 256), (2, 256), (3, 257)]);
    }

    #[test]
    #[expect(clippy::cast_sign_loss, reason = "test counts are nonnegative.")]
    fn parallel_blocks_reuse_a_private_pool_and_respect_each_calls_cap() {
        let available = thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let pool = WORKER_POOL.get(available).unwrap();
        assert!(Arc::ptr_eq(&pool, &WORKER_POOL.get(available).unwrap()));
        let external = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        external.install(|| {
            let caller = thread::current().id();
            for max_active_workers in [0, 2, 4, i32::MAX] {
                let mut blocks = vec![(usize::MAX, caller, false); 513];
                run_blocks(&mut blocks, max_active_workers, |block| {
                    Ok((
                        block,
                        thread::current().id(),
                        pool.current_thread_index().is_some(),
                    ))
                })
                .unwrap();
                let mut workers = std::collections::HashSet::new();
                for (expected, (block, worker, in_pool)) in blocks.into_iter().enumerate() {
                    assert_eq!(block, expected);
                    assert_eq!(in_pool, available > 1);
                    assert_eq!(worker == caller, available == 1);
                    workers.insert(worker);
                }
                let cap = if max_active_workers == 0 {
                    available
                } else {
                    max_active_workers as usize
                };
                assert!(workers.len() <= cap.min(available));
            }
            assert_eq!(rayon::current_num_threads(), 1);
        });
    }

    #[test]
    fn block_panics_propagate_and_leave_the_pool_usable() {
        let panic = std::panic::catch_unwind(|| {
            run_blocks(&mut [0; 513], 2, |block| {
                if block == 3 {
                    std::panic::panic_any("Monte Carlo worker panic");
                }
                Ok(block)
            })
            .unwrap();
        })
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"Monte Carlo worker panic")
        );
        let mut blocks = [0; 513];
        run_blocks(&mut blocks, 2, Ok).unwrap();
        assert_eq!(blocks, std::array::from_fn(|block| block));
    }

    #[test]
    fn pool_creation_preserves_native_os_errors_after_partial_startup() {
        let error = build_pool(2, |worker| {
            if worker.index() == 1 {
                Err(io::Error::from_raw_os_error(13))
            } else {
                thread::Builder::new()
                    .spawn(move || worker.run())
                    .map(|_| ())
            }
        })
        .unwrap_err();
        let Error::Io(native) = error else {
            panic!("native I/O cause was lost")
        };
        assert_eq!(native.raw_os_error(), Some(13));
        assert_eq!(native.kind(), io::Error::from_raw_os_error(13).kind());
    }

    #[test]
    fn pool_creation_preserves_custom_io_payloads() {
        let error = build_pool(1, |_| {
            Err(io::Error::new(io::ErrorKind::Interrupted, std::fmt::Error))
        })
        .unwrap_err();
        let Error::Io(native) = error else {
            panic!("native I/O cause was lost")
        };
        assert_eq!(native.kind(), io::ErrorKind::Interrupted);
        assert!(native.get_ref().unwrap().is::<std::fmt::Error>());
    }
}

/// Prices European and American vanilla contracts with flat-rate CPU sampling.
///
/// European contracts sample the exact terminal distribution without stepping.
/// American contracts use least-squares Monte Carlo (Longstaff-Schwartz) with
/// strike-scaled quadratic regression of continuation values on a
/// uniform grid, reducing to linear or constant fits for rank-deficient samples.
/// Calls with nonpositive dividends and nonnegative rates, and puts with nonnegative
/// dividends and nonpositive rates, use terminal sampling with an immediate-exercise floor.
/// Sobol uses one dimension for terminal sampling or `step_count` for exercise
/// grids, and `ceil(path_count / 2)` points with antithetic pairing.
/// Fixed seeds reproduce results across thread counts within the same build.
/// Shared and distinct instances permit concurrent calls without mutation;
/// every call owns its buffers. Parallel calls reuse a library-owned Rayon pool,
/// sized from available CPU parallelism on first use and retained until process exit.
/// [`configure_monte_carlo_pool`] caps its size before initialization.
/// Concurrent calls share these workers; a per-call cap does not reserve workers.
/// Neither the application's global Rayon pool nor `RAYON_NUM_THREADS` configures
/// this pool. Serial calls run on the calling thread without initializing the pool.
/// Parallel requests in a child forked after the parent's first parallel request
/// return an error. Use a fresh process, such as Python's `spawn` start method.
/// See [`Self::price`] for an example.
///
/// Returns a discounted sample mean, or intrinsic value at expiry.
///
/// Near-strike payoffs retain small movements even when terminal spot rounds to strike.
/// Cancellation follows [`crate::CancellationToken`].
/// American Greek scenarios with a common grid share Brownian coordinates.
/// Large normalized exercise grids sample Brownian coordinates backward and
/// retain one date at a time. Extreme spot ranges use checkpointed windows.
/// Exercise workspace is capped at 1 GiB per request. Each rollback allows one
/// billion simulated path steps and
/// exercise updates combined, counting replayed steps and the exercise
/// updates of each sensitivity scenario. Concurrent requests own separate
/// workspaces.
/// Expired contracts and terminal-only American options do not allocate this grid.
///
/// # Errors
///
/// Returns [`Error::UnsupportedOperation`] for nonconstant rate curves before life
/// validation, [`Error::InvalidInput`] outside permitted valuation
/// bounds, or [`Error::ComputationFailure`] for unstable parameters, nonpositive
/// or non-finite terminal prices, or non-finite results.
/// Entropy and thread-creation failures retain their native [`std::io::Error`]
/// in [`Error::Io`].
/// American pricing before expiry returns [`Error::InvalidInput`]
/// for fewer than two exercise intervals, after life validation.
/// Exercise-grid pricing also returns [`Error::InvalidInput`] when the workspace
/// or work limit is exceeded, before entropy, worker or path allocation.
/// Failure to reserve the exercise-grid buffers returns [`Error::ComputationFailure`]
/// when the allocator reports the failure.
/// Non-finite American regression matrices, coefficients or continuation values
/// return [`Error::ComputationFailure`]; finite rank-deficient fits reduce their degree.
///
/// # Panics
///
/// Propagates worker panics after the call's parallel work has finished.
///
/// # Aborts
///
/// Allocation exhaustion follows the allocator's behavior (normally process abort).
///
/// # Examples
///
/// ```rust
/// use kiyosi::PricingEngine;
/// use kiyosi::{MonteCarloVanillaEngine, EuropeanOption, OptionType, Date,
///     BlackScholesMertonParameters, PricingContext, engines::MonteCarloSettings};
/// # fn main() -> kiyosi::Result<()> {
/// let start = Date::new(2025, 1, 1)?.start_of_day();
/// let option = EuropeanOption::new(OptionType::Call, 100.0, start, Date::new(2026, 1, 1)?.start_of_day())?;
/// let context = PricingContext::new(
///     BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
/// let engine = MonteCarloVanillaEngine::new(kiyosi::engines::MonteCarloGridSettings {
///     sampling: MonteCarloSettings { seed: Some(42), ..Default::default() },
///     ..Default::default()
/// })?;
/// assert!((engine.price(&option, &context)? - 9.227).abs() < 0.2);
/// let analysis = engine.price_with_greeks(&option, &context,
///     kiyosi::GreeksRequest::new([kiyosi::Greek::Delta]))?;
/// assert!(analysis.require(kiyosi::Greek::Delta)? > 0.0);
/// # Ok(()) }
/// ```
///
/// # Greeks
///
/// Returns finite-difference Greeks using shared normal samples.
///
/// Pins one request-local seed, including when the engine has no configured seed.
/// Replays identical normal draws for every feasible bump; no samples or state
/// survive the request. At expiry, time Greeks are absent and other Greeks follow terminal payoffs. Uses
/// [`NumericalShiftSettings`] and [`crate::numerical_greeks`] availability rules.
/// American options crossing the terminal sampling boundary use the exercise grid on both
/// rate legs. Before expiry, automatic American spot bumps are 8% of spot.
/// Exercise decisions amplify small-bump noise; check sampling error and bump bias.
/// Query the bump with [`PricingEngine::default_spot_shift`].
///
/// ## Errors
///
/// Rejects nonconstant rate curves before validating shifts, then propagates
/// [`crate::numerical_greeks`] and [`Self::price`] errors.
///
/// ## Examples
///
/// See [`Self::price`] for a shared-sample delta example.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonteCarloVanillaEngine {
    settings: MonteCarloGridSettings,
}

fn validate_step_count(step_count: i32, minimum: i32) -> Result<()> {
    if !(minimum..=10_000).contains(&step_count) {
        return Err(Error::InvalidInput(
            "step_count is outside the supported Monte Carlo range".into(),
        ));
    }
    Ok(())
}

/// Owns a Monte Carlo price, its optional sampling uncertainty and replay seed.
///
/// Uses unbiased sample variance and a two-sided asymptotic 95% normal confidence interval
/// for pseudorandom draws, or independent pair means with even antithetic counts;
/// sparse samples and heavy tails can make the interval unreliable.
/// Sobol always leaves uncertainty absent. Simulated payoffs with fewer than two
/// independent observations, odd antithetic counts or zero observed variance
/// also leave uncertainty absent.
/// Known pseudorandom settlements, fixed cash flows and resolved analytic branches
/// have zero uncertainty. Sampling uncertainty does not measure numerical integration
/// or model approximation error.
/// See [`MonteCarloVanillaEngine::price_with_statistics`] for an example.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonteCarloEstimate {
    price: f64,
    standard_error: Option<f64>,
    confidence_interval: Option<(f64, f64)>,
    uncertainty_status: MonteCarloUncertaintyStatus,
    seed: Option<u64>,
}

/// Explains uncertainty availability; see [`MonteCarloEstimate::uncertainty_status`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MonteCarloUncertaintyStatus {
    /// Reports a finite standard error, including known zero uncertainty.
    Available,
    /// Reports Sobol sampling, which has no independent-sample error estimator.
    UnsupportedSampling,
    /// Reports fewer than two independent samples or antithetic pair means.
    InsufficientObservations,
    /// Reports an odd antithetic path count with an unmatched observation.
    IncompleteAntitheticPair,
    /// Reports zero observed variance in sampled payoffs or antithetic pair means.
    /// See [`MonteCarloEstimate::uncertainty_status`].
    ZeroObservedVariance,
}

impl MonteCarloUncertaintyStatus {
    /// Returns the Python status string; see [`MonteCarloEstimate::uncertainty_status`].
    pub const fn name(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::UnsupportedSampling => "unsupported_sampling",
            Self::InsufficientObservations => "insufficient_observations",
            Self::IncompleteAntitheticPair => "incomplete_antithetic_pair",
            Self::ZeroObservedVariance => "zero_observed_variance",
        }
    }
}

impl MonteCarloEstimate {
    /// Creates an estimate from a finite mean, optional standard error and its status.
    ///
    /// Records the supplied sampling seed without drawing randomness. Use `None`
    /// when no sampling occurred. Computes the asymptotic 95% normal interval
    /// when uncertainty is available.
    /// See [`MonteCarloVanillaEngine::price_with_statistics`] for reporting units.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ComputationFailure`] for non-finite values, a negative
    /// standard error, inconsistent status or confidence bounds that overflow.
    pub fn from_statistics(
        price: f64,
        standard_error: Option<f64>,
        uncertainty_status: MonteCarloUncertaintyStatus,
        seed: Option<u64>,
    ) -> Result<Self> {
        if !price.is_finite()
            || standard_error.is_some_and(|error| !error.is_finite() || error < 0.0)
            || standard_error.is_some()
                != (uncertainty_status == MonteCarloUncertaintyStatus::Available)
        {
            return Err(unstable());
        }
        let confidence_interval = standard_error.map(|error| {
            let half_width = 1.959_963_984_540_054 * error;
            (price - half_width, price + half_width)
        });
        if confidence_interval
            .is_some_and(|(lower, upper)| !lower.is_finite() || !upper.is_finite())
        {
            return Err(unstable());
        }
        Ok(Self {
            price,
            standard_error,
            confidence_interval,
            uncertainty_status,
            seed,
        })
    }

    fn from_sampling(
        price: f64,
        standard_error: Option<f64>,
        settings: MonteCarloSettings,
        seed: Option<u64>,
    ) -> Result<Self> {
        if seed.is_some() && standard_error == Some(0.0) {
            return Self::from_statistics(
                price,
                None,
                MonteCarloUncertaintyStatus::ZeroObservedVariance,
                seed,
            );
        }
        let status = if standard_error.is_some() {
            MonteCarloUncertaintyStatus::Available
        } else if settings.sampling == MonteCarloSampling::Sobol {
            MonteCarloUncertaintyStatus::UnsupportedSampling
        } else if settings.antithetic && settings.path_count % 2 != 0 {
            MonteCarloUncertaintyStatus::IncompleteAntitheticPair
        } else {
            MonteCarloUncertaintyStatus::InsufficientObservations
        };
        Self::from_statistics(price, standard_error, status, seed)
    }

    /// Returns availability or the reason sampling uncertainty is absent.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::engines::{MonteCarloEstimate, MonteCarloUncertaintyStatus};
    /// # fn main() -> kiyosi::Result<()> {
    /// let result = MonteCarloEstimate::from_statistics(10.0, None,
    ///     MonteCarloUncertaintyStatus::InsufficientObservations, None)?;
    /// assert_eq!(result.uncertainty_status().name(), "insufficient_observations");
    /// # Ok(()) }
    /// ```
    pub fn uncertainty_status(&self) -> MonteCarloUncertaintyStatus {
        self.uncertainty_status
    }

    /// Returns the seed used to draw samples, or `None` when no sampling occurred.
    ///
    /// Replay with the same engine controls and inputs in the same build. See
    /// [`MonteCarloVanillaEngine::price_with_statistics`] for an example.
    pub fn seed(&self) -> Option<u64> {
        self.seed
    }

    /// Returns the finite sample mean. See [`MonteCarloVanillaEngine::price_with_statistics`].
    pub fn price(&self) -> f64 {
        self.price
    }
    /// Returns the standard error of the price estimate, if estimable. See [`Self`] for applicability.
    pub fn standard_error(&self) -> Option<f64> {
        self.standard_error
    }
    /// Returns the untruncated asymptotic 95% confidence interval, if estimable. See [`Self`].
    pub fn confidence_interval(&self) -> Option<(f64, f64)> {
        self.confidence_interval
    }
}

impl MonteCarloVanillaEngine {
    /// Returns a replayable engine, drawing a seed only when none is configured.
    ///
    /// The returned engine copies all other controls, including any integration or
    /// exercise grid. Save it before pricing to replay the calculation within the
    /// same build. See
    /// [`crate::MonteCarloVanillaEngine::with_resolved_seed`] for an example.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::Io`] if system entropy is unavailable.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::MonteCarloVanillaEngine;
    /// # fn main() -> kiyosi::Result<()> {
    /// let engine = MonteCarloVanillaEngine::default().with_resolved_seed()?;
    /// assert!(engine.settings().sampling.seed.is_some());
    /// assert_eq!(engine.with_resolved_seed()?, engine);
    /// # Ok(()) }
    /// ```
    pub fn with_resolved_seed(&self) -> crate::Result<Self> {
        let mut engine = *self;
        engine.settings.sampling = engine.settings.sampling.with_resolved_seed()?;
        Ok(engine)
    }

    /// Creates an engine from complete sampling and grid settings.
    ///
    /// European pricing samples the terminal distribution without using the grid.
    /// American exercise pricing requires at least two intervals and limits retained
    /// exercise workspace to 1 GiB per call; see [`Self::price`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for steps outside 1..=10,000, then
    /// for paths outside 1..=10,000,000,
    /// a negative thread cap, or a non-power-of-two Sobol count.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::MonteCarloVanillaEngine;
    /// use kiyosi::engines::{MonteCarloGridSettings, MonteCarloSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
    ///     sampling: MonteCarloSettings {
    ///         seed: Some(42), max_active_workers: 4, ..Default::default()
    ///     },
    ///     ..Default::default()
    /// })?;
    /// assert_eq!(engine.settings().sampling.path_count, 131_072);
    /// let sobol = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
    ///     sampling: MonteCarloSettings {
    ///         path_count: 32768, sampling: kiyosi::engines::MonteCarloSampling::Sobol,
    ///         antithetic: true, seed: Some(42), ..Default::default()
    ///     },
    ///     ..Default::default()
    /// })?;
    /// assert!(sobol.settings().sampling.antithetic);
    /// # Ok(()) }
    /// ```
    pub fn new(settings: MonteCarloGridSettings) -> Result<Self> {
        validate_step_count(settings.step_count, 1)?;
        settings.sampling.validate()?;
        Ok(Self { settings })
    }

    /// Returns complete sampling and exercise-grid settings.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{MonteCarloVanillaEngine, engines::MonteCarloGridSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
    ///     step_count: 100, ..Default::default()
    /// })?;
    /// assert_eq!(MonteCarloVanillaEngine::new(engine.settings())?, engine);
    /// let mut settings = engine.settings();
    /// settings.sampling.path_count = 4096;
    /// let changed = MonteCarloVanillaEngine::new(settings)?;
    /// assert_eq!(changed.settings().step_count, 100);
    /// # Ok(()) }
    /// ```
    pub fn settings(&self) -> MonteCarloGridSettings {
        self.settings
    }

    fn sample(
        &self,
        option: &EuropeanOption,
        context: &PricingContext,
        statistics: bool,
    ) -> Result<(Moments, Moments, f64, Option<u64>)> {
        let payoff = match EuropeanPayoff::new(option, context)? {
            EuropeanPayoff::Known(value) => {
                let mut sample = Moments::default();
                sample.add(value, false);
                return Ok((sample, Moments::default(), 0.0, None));
            }
            EuropeanPayoff::Sampled(payoff) => payoff,
        };
        if payoff.needs_peak_scaling() {
            // A wide distribution can underflow in units of spot. Scale these
            // samples to their observed peak, replaying the same draws for statistics.
            let settings = self.settings.sampling.with_resolved_seed()?;
            let log_payoff = |normal| {
                let distance = payoff.diffusion.mul_add(normal, payoff.moneyness);
                if distance > 0.0 {
                    payoff
                        .diffusion
                        .mul_add(normal, payoff.log_scale - payoff.half_variance)
                        + (-(-distance).exp_m1()).ln()
                } else {
                    f64::NEG_INFINITY
                }
            };
            // Prices below exp(-746) round to zero, even if every sample pays.
            let ([peak], _, _) = path_samples(settings, 1, false, |normals| {
                let log_value = log_payoff(normals[0]);
                if log_value > f64::MAX || log_value.is_nan() {
                    return Err(unstable());
                }
                Ok([(log_value + 746.0).max(0.0)])
            })?;
            let log_scale = peak.scale - 746.0;
            let ([total], [pairs], seed) = path_samples(settings, 1, statistics, |normals| {
                Ok([(log_payoff(normals[0]) - log_scale).exp()])
            })?;
            return Ok((total, pairs, log_scale, Some(seed)));
        }
        let ([total], [pairs], seed) =
            path_samples(self.settings.sampling, 1, statistics, |normals| {
                Ok([payoff.at_normal(normals[0])?])
            })?;
        Ok((total, pairs, payoff.log_scale, Some(seed)))
    }

    fn european_greek_prices<const N: usize>(
        &self,
        payoffs: &[TerminalPayoff],
    ) -> Result<(Vec<PricingResult>, u64)> {
        let (totals, _, seed) = path_samples(self.settings.sampling, 1, false, |normals| {
            let mut values = [0.0; N];
            for (value, payoff) in values.iter_mut().zip(payoffs) {
                *value = payoff.at_normal(normals[0])?;
            }
            Ok(values)
        })?;
        let results = totals
            .iter()
            .zip(payoffs)
            .map(|(sample, payoff)| {
                PricingResult::new(scaled_value(sample.scale, sample.mean, payoff.log_scale)?)
            })
            .collect::<Result<_>>()?;
        Ok((results, seed))
    }
}

enum EuropeanPayoff {
    Known(f64),
    Sampled(TerminalPayoff),
}

impl EuropeanPayoff {
    fn new(option: &EuropeanOption, context: &PricingContext) -> Result<Self> {
        let model = context.natural_bsm_parameters()?;
        context.validate_curve_coverage(option.expiry_time())?;
        let rate = model.flat_risk_free_rate()?;
        let dividend = model.flat_dividend_yield()?;
        let valuation = context.valuation_time();
        let expiry = option.expiry_time();
        crate::instruments::monitoring::validate_life(option, context)?;
        let sign = if option.option_type() == OptionType::Call {
            1.0
        } else {
            -1.0
        };
        let time = valuation.years_until(expiry);
        if time == 0.0 {
            return Ok(Self::Known(
                (sign * (context.spot_price() - option.strike())).max(0.0),
            ));
        }
        let sigma = model.volatility();
        if sigma == 0.0 {
            return crate::engines::deterministic::vanilla(
                option,
                crate::engines::Payoff::vanilla(option.option_type(), option.strike(), false),
                context,
            )
            .map(Self::Known);
        }
        let root_time = time.sqrt();
        let diffusion = sigma * root_time;
        let carry = (rate - dividend) * time;
        let half_variance = (0.5 * diffusion) * diffusion;
        let drift = carry - half_variance;
        if !drift.is_finite() || !diffusion.is_finite() {
            return Err(unstable());
        }
        let moneyness =
            context.log_forward_moneyness(expiry, option.strike(), carry) - half_variance;
        // Accumulate in units of the discounted paying leg so even an overflowing
        // individual payoff can contribute to a representable mean and standard error.
        let log_scale = if sign > 0.0 {
            context.spot_price().ln() - dividend * time
        } else {
            option.strike().ln() - rate * time
        };
        let (diffusion, moneyness, log_scale) =
            if !diffusion.is_normal() && moneyness.abs() < f64::MIN_POSITIVE {
                // The payoff is linear at these widths. Move a power of two into
                // its monetary scale before multiplying the volatility by root time.
                let unit = f64::MIN_POSITIVE.sqrt();
                (
                    (sigma / unit) * root_time,
                    moneyness / unit,
                    log_scale + unit.ln(),
                )
            } else {
                (diffusion, moneyness, log_scale)
            };
        Ok(Self::Sampled(TerminalPayoff {
            sign,
            diffusion,
            half_variance,
            moneyness,
            log_scale,
        }))
    }
}

struct TerminalPayoff {
    sign: f64,
    diffusion: f64,
    half_variance: f64,
    moneyness: f64,
    log_scale: f64,
}

impl TerminalPayoff {
    fn needs_peak_scaling(&self) -> bool {
        self.sign > 0.0 && self.diffusion > TERMINAL_PEAK_SCALING_WIDTH
    }

    fn at_normal(&self, normal: f64) -> Result<f64> {
        let distance = self.diffusion.mul_add(normal, self.moneyness);
        let payoff = if self.sign * distance <= 0.0 {
            0.0
        } else if self.sign < 0.0 {
            -distance.exp_m1()
        } else {
            -(-distance).exp_m1() * self.diffusion.mul_add(normal, -self.half_variance).exp()
        };
        if !payoff.is_finite() {
            return Err(unstable());
        }
        Ok(payoff)
    }
}

impl PricingEngine for MonteCarloVanillaEngine {
    fn price_with_seed(
        &self,
        option: &EuropeanOption,
        context: &PricingContext,
    ) -> Result<(f64, Option<u64>)> {
        let (sample, _, log_scale, seed) = self.sample(option, context, false)?;
        Ok((scaled_value(sample.scale, sample.mean, log_scale)?, seed))
    }

    /// Returns the price, standard error and asymptotic 95% confidence interval.
    ///
    /// Uses the same samples and reduction order as [`Self::price`].
    /// Leaves uncertainty absent for Sobol and insufficient independent samples;
    /// see [`MonteCarloEstimate`] for antithetic and expiry rules.
    ///
    /// # Errors
    ///
    /// Propagates [`Self::price`] errors and returns [`Error::ComputationFailure`]
    /// when uncertainty or interval endpoints are non-finite.
    ///
    /// # Panics
    ///
    /// Propagates worker panics after the call's parallel work, as in [`Self::price`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// # use kiyosi::{BlackScholesMertonParameters, Date, EuropeanOption, OptionType, PricingContext};
    /// use kiyosi::{MonteCarloVanillaEngine, PricingEngine};
    /// use kiyosi::engines::{MonteCarloGridSettings, MonteCarloSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// # let start = Date::new(2025, 1, 1)?.start_of_day();
    /// # let option = EuropeanOption::new(OptionType::Call, 100.0, start, Date::new(2026, 1, 1)?.start_of_day())?;
    /// # let context = PricingContext::new(BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
    /// let engine = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
    ///     sampling: MonteCarloSettings { seed: Some(42), ..Default::default() },
    ///     ..Default::default()
    /// })?;
    /// let estimate = engine.price_with_statistics(&option, &context)?;
    /// assert!(estimate.standard_error().is_some_and(|error| error > 0.0));
    /// assert!(estimate.confidence_interval().is_some());
    /// assert_eq!(estimate.seed(), Some(42));
    /// let replay = MonteCarloVanillaEngine::new(MonteCarloGridSettings {
    ///     sampling: MonteCarloSettings { seed: estimate.seed(), ..engine.settings().sampling },
    ///     ..engine.settings()
    /// })?;
    /// assert_eq!(replay.price_with_statistics(&option, &context)?, estimate);
    /// # Ok(()) }
    /// ```
    fn price_with_statistics(
        &self,
        option: &EuropeanOption,
        context: &PricingContext,
    ) -> Result<MonteCarloEstimate> {
        let (sample, pairs, log_scale, seed) = self.sample(option, context, true)?;
        estimate(
            self.settings.sampling,
            sample,
            pairs,
            log_scale,
            context.valuation_time() == option.expiry_time()
                || crate::engines::deterministic::enabled(context),
            seed,
        )
    }
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        crate::engines::flat_rates(context).map(|_| ())
    }
    fn validate_solver_seed(&self) -> Result<()> {
        self.settings.sampling.validate_solver_seed()
    }

    fn prepare_request(&self) -> Result<Option<Box<dyn PricingEngine + '_>>> {
        prepare_seeded_request!(self, self.settings.sampling)
    }
    fn price(&self, option: &EuropeanOption, context: &PricingContext) -> Result<f64> {
        Ok(self.price_with_seed(option, context)?.0)
    }

    fn price_with_greeks_with_settings(
        &self,
        option: &EuropeanOption,
        context: &PricingContext,
        request: GreeksRequest,
        settings: crate::NumericalShiftSettings,
    ) -> Result<PricingResult> {
        use crate::risk::numerical::{complete_greeks_with_pair, greek_scenarios};

        let scalar = || crate::numerical_greeks(self, option, context, request, settings);
        let rate_applicability = |scenario: &PricingContext| {
            <Self as PricingEngine>::validate_applicability(self, scenario)
        };
        context.bsm_parameters()?;
        rate_applicability(context)?;
        settings.validate()?;
        if request == GreeksRequest::new([]) {
            return scalar();
        }
        let EuropeanPayoff::Sampled(base) = EuropeanPayoff::new(option, context)? else {
            return scalar();
        };
        if base.needs_peak_scaling() {
            return scalar();
        }
        let scenarios =
            match greek_scenarios(option, context, request, settings, rate_applicability) {
                Ok(scenarios) if scenarios.len() > 1 => scenarios,
                Err(error @ Error::Io(_)) => return Err(error),
                _ => return scalar(),
            };
        let shifted_payoffs =
            scenarios
                .iter()
                .skip(1)
                .map(|scenario| match EuropeanPayoff::new(option, scenario) {
                    Ok(EuropeanPayoff::Sampled(payoff)) if !payoff.needs_peak_scaling() => {
                        Some(payoff)
                    }
                    _ => None,
                });
        let Some(payoffs) = std::iter::once(Some(base))
            .chain(shifted_payoffs)
            .collect::<Option<Vec<_>>>()
        else {
            return scalar();
        };
        let engine = self.with_resolved_seed()?;
        // The full stencil fits at most 21 scenarios. Smaller batches avoid
        // carrying that many moment accumulators for selectively requested Greeks.
        let result = match payoffs.len() {
            2..=3 => engine.european_greek_prices::<3>(&payoffs),
            4..=5 => engine.european_greek_prices::<5>(&payoffs),
            6..=9 => engine.european_greek_prices::<9>(&payoffs),
            10..=15 => engine.european_greek_prices::<15>(&payoffs),
            16..=21 => engine.european_greek_prices::<21>(&payoffs),
            _ => return scalar(),
        };
        let (prices, seed) = match result {
            Ok(prices) => prices,
            Err(error @ Error::Io(_)) => return Err(error),
            // Scalar evaluation preserves the first failing scenario.
            Err(_) => return crate::numerical_greeks(&engine, option, context, request, settings),
        };
        complete_greeks_with_pair(
            option,
            context,
            request,
            settings,
            false,
            prices[0].clone(),
            |scenario, _| {
                if let Some(index) = scenarios.iter().position(|key| key == scenario) {
                    return Ok(prices[index].clone());
                }
                PricingResult::new(engine.price(option, scenario)?)
            },
            rate_applicability,
            |_, _, _| Ok(None),
        )
        .map(|result| result.with_seed(Some(seed)))
    }
}

fn estimate(
    settings: MonteCarloSettings,
    sample: Moments,
    pairs: Moments,
    log_discount: f64,
    known: bool,
    seed: Option<u64>,
) -> Result<MonteCarloEstimate> {
    let price = scaled_value(sample.scale, sample.mean, log_discount)?;
    let standard_error = if settings.sampling == MonteCarloSampling::Sobol {
        None
    } else if known {
        Some(0.0)
    } else {
        sampling_standard_error(settings, sample, pairs, log_discount)?
    };
    MonteCarloEstimate::from_sampling(price, standard_error, settings, seed)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Sample counts are bounded by the validated path limit of ten million and fit exactly in f64."
)]
fn sampling_standard_error(
    settings: MonteCarloSettings,
    sample: Moments,
    pairs: Moments,
    log_discount: f64,
) -> Result<Option<f64>> {
    let uncertainty = if settings.antithetic { pairs } else { sample };
    if settings.sampling == MonteCarloSampling::Sobol
        || uncertainty.count < 2
        || settings.antithetic && settings.path_count % 2 != 0
    {
        return Ok(None);
    }
    let deviation =
        (uncertainty.m2.max(0.0) / (uncertainty.count - 1) as f64 / uncertainty.count as f64)
            .sqrt();
    scaled_value(uncertainty.scale, deviation, log_discount).map(Some)
}

pub(crate) fn path_means<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    payoff: impl Fn(&[f64]) -> Result<[f64; N]> + Sync,
) -> Result<([f64; N], Option<f64>, u64)> {
    path_sample_means(
        settings,
        statistics,
        path_samples(settings, dimensions, statistics, payoff)?,
    )
}

fn path_means_lazy<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    skip_dimensions: bool,
    payoff: impl Fn(&mut LazyPath<'_, '_>) -> Result<[f64; N]> + Sync,
) -> Result<([f64; N], Option<f64>, u64)> {
    path_sample_means(
        settings,
        statistics,
        path_samples_lazy(settings, dimensions, statistics, skip_dimensions, payoff)?,
    )
}

fn path_sample_means<const N: usize>(
    settings: MonteCarloSettings,
    statistics: bool,
    (moments, pairs, seed): ([Moments; N], [Moments; N], u64),
) -> Result<([f64; N], Option<f64>, u64)> {
    let mut means = [0.0; N];
    for (mean, moment) in means.iter_mut().zip(&moments) {
        *mean = scaled_value(moment.scale, moment.mean, 0.0)?;
    }
    let standard_error = if statistics {
        sampling_standard_error(settings, moments[0], pairs[0], 0.0)?
    } else {
        None
    };
    Ok((means, standard_error, seed))
}

fn path_samples<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    payoff: impl Fn(&[f64]) -> Result<[f64; N]> + Sync,
) -> Result<([Moments; N], [Moments; N], u64)> {
    sample_paths(
        settings,
        dimensions,
        statistics,
        dimensions,
        false,
        |draws, normals, paired| sample_normal_pair(draws, normals, paired, &payoff),
    )
}

fn sample_normal_pair<T>(
    draws: &mut NormalDraws<'_>,
    normals: &mut [f64],
    paired: bool,
    payoff: impl Fn(&[f64]) -> Result<T>,
) -> Result<(T, Option<T>)> {
    for_each_path_chunk(normals, |chunk| {
        for normal in chunk {
            *normal = draws.normal();
        }
    })?;
    let positive = payoff(normals)?;
    let negative = if paired {
        for_each_path_chunk(normals, |chunk| {
            for normal in chunk {
                *normal = -*normal;
            }
        })?;
        Some(payoff(normals)?)
    } else {
        None
    };
    Ok((positive, negative))
}

fn path_samples_lazy<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    skip_dimensions: bool,
    payoff: impl Fn(&mut LazyPath<'_, '_>) -> Result<[f64; N]> + Sync,
) -> Result<([Moments; N], [Moments; N], u64)> {
    sample_paths(
        settings,
        dimensions,
        statistics,
        if settings.antithetic { dimensions } else { 0 },
        skip_dimensions && !settings.antithetic,
        |draws, normals, paired| {
            let mut path = LazyPath {
                draws,
                cache: paired.then_some(normals),
                consumed: 0,
                generated: 0,
                opposite: false,
            };
            let positive = payoff(&mut path)?;
            let negative = if paired {
                path.consumed = 0;
                path.opposite = true;
                Some(payoff(&mut path)?)
            } else {
                None
            };
            path.finish(dimensions);
            Ok((positive, negative))
        },
    )
}

fn path_samples_skipping<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    payoff: impl Fn(&mut SkippingPath<'_, '_>) -> Result<[f64; N]> + Sync,
) -> Result<([Moments; N], [Moments; N], u64)> {
    sample_paths(
        settings,
        dimensions,
        statistics,
        0,
        true,
        |draws, _, paired| {
            let mut values = [[0.0; N]; 2];
            skipped_sample_pair(draws, dimensions, paired, |path, lane| {
                values[lane] = payoff(path)?;
                Ok(())
            })?;
            let [positive, negative] = values;
            Ok((positive, paired.then_some(negative)))
        },
    )
}

fn skipped_sample_pair(
    draws: &mut NormalDraws<'_>,
    dimensions: usize,
    paired: bool,
    mut sample: impl FnMut(&mut SkippingPath<'_, '_>, usize) -> Result<()>,
) -> Result<()> {
    let origin = (draws.generator, draws.spare);
    let mut path = SkippingPath {
        draws,
        used: 0,
        sign: 1.0,
    };
    sample(&mut path, 0)?;
    let positive_used = path.used;
    if paired {
        (path.draws.generator, path.draws.spare) = origin;
        if let Some(cursor) = &mut path.draws.cursor {
            cursor.seek(0);
        }
        path.used = 0;
        path.sign = -1.0;
        sample(&mut path, 1)?;
    }
    if let Some(cursor) = &mut path.draws.cursor {
        cursor.defer_unused_dimensions(positive_used.max(path.used));
    }
    path.skip(dimensions - path.used);
    Ok(())
}

struct SkippingPath<'a, 'b> {
    draws: &'a mut NormalDraws<'b>,
    used: usize,
    sign: f64,
}

impl SkippingPath<'_, '_> {
    fn normal(&mut self) -> f64 {
        self.used += 1;
        self.sign * self.draws.normal()
    }

    fn skip(&mut self, count: usize) {
        self.used += count;
        if let Some(cursor) = &mut self.draws.cursor {
            cursor.seek(self.used);
        } else {
            self.draws.skip_normals(count);
        }
    }
}

struct LazyPath<'a, 'b> {
    draws: &'a mut NormalDraws<'b>,
    cache: Option<&'a mut [f64]>,
    consumed: usize,
    generated: usize,
    opposite: bool,
}

impl LazyPath<'_, '_> {
    fn normal(&mut self) -> f64 {
        let Some(cache) = &mut self.cache else {
            self.generated += 1;
            return self.draws.normal();
        };
        let value = if self.consumed < self.generated {
            cache[self.consumed]
        } else {
            let value = self.draws.normal();
            cache[self.generated] = value;
            self.generated += 1;
            value
        };
        self.consumed += 1;
        if self.opposite { -value } else { value }
    }

    fn finish(self, dimensions: usize) {
        if let Some(cursor) = &mut self.draws.cursor {
            cursor.defer_unused_dimensions(self.generated);
        } else {
            self.draws.skip_normals(dimensions - self.generated);
        }
    }
}

struct NormalDraws<'a> {
    generator: Pcg32,
    spare: Option<f64>,
    cursor: Option<sobol::SobolCursor<'a>>,
}

impl NormalDraws<'_> {
    fn normal(&mut self) -> f64 {
        sample_normal(&mut self.generator, &mut self.spare, &mut self.cursor)
    }

    fn skip_normals(&mut self, mut remaining: usize) {
        if remaining == 0 || self.cursor.is_some() {
            return;
        }
        if self.spare.take().is_some() {
            remaining -= 1;
        }
        // Box–Muller uses two 52-bit uniforms, four PCG32 outputs, per pair.
        self.generator.advance((remaining / 2) * 4);
        if remaining % 2 != 0 {
            // Keep the spare sine for the next path, as in eager sampling.
            self.normal();
        }
    }
}

struct PathBlocks {
    settings: MonteCarloSettings,
    seed: u64,
    sobol: Option<Arc<sobol::SobolSequence>>,
}

impl PathBlocks {
    fn new(settings: MonteCarloSettings, dimensions: usize) -> Result<Self> {
        settings.validate_path_steps(dimensions)?;
        let seed = settings.resolved_seed()?;
        let sobol = (settings.sampling == MonteCarloSampling::Sobol)
            .then(|| sobol::sequence(dimensions, seed))
            .transpose()?;
        Ok(Self {
            settings,
            seed,
            sobol,
        })
    }

    fn count(&self) -> usize {
        self.settings.sample_count().div_ceil(BLOCK_SIZE)
    }

    fn sample(
        &self,
        block: usize,
        skip_dimensions: bool,
        mut sample: impl FnMut(&mut NormalDraws<'_>, bool) -> Result<()>,
    ) -> Result<()> {
        let first = block * BLOCK_SIZE;
        let mut cursor = self.sobol.as_ref().map(|sequence| sequence.cursor(first));
        if skip_dimensions {
            if let Some(cursor) = &mut cursor {
                cursor.enable_skips();
            }
        }
        let mut draws = NormalDraws {
            generator: Pcg32::new(self.seed, block as u64),
            spare: None,
            cursor,
        };
        let paths = self.settings.path_count.unsigned_abs() as usize;
        for path in first..(first + BLOCK_SIZE).min(self.settings.sample_count()) {
            if path % 64 == 0 {
                crate::cancellation::check()?;
            }
            sample(&mut draws, self.settings.antithetic && path < paths / 2)?;
            if let Some(cursor) = &mut draws.cursor {
                cursor.next_path();
            }
        }
        Ok(())
    }
}

fn sample_paths<const N: usize>(
    settings: MonteCarloSettings,
    dimensions: usize,
    statistics: bool,
    buffer_len: usize,
    skip_dimensions: bool,
    sample: impl Fn(&mut NormalDraws<'_>, &mut [f64], bool) -> Result<([f64; N], Option<[f64; N]>)>
    + Sync,
) -> Result<([Moments; N], [Moments; N], u64)> {
    let blocks = PathBlocks::new(settings, dimensions)?;
    let statistics = statistics
        && settings.sampling == MonteCarloSampling::PseudoRandom
        && (!settings.antithetic || settings.path_count % 2 == 0);
    let variance = statistics && !settings.antithetic;
    let empty = [Moments::default(); N];
    // Seed and merge fixed blocks in index order so worker counts cannot change the result.
    let mut partials = vec![(empty, empty); blocks.count()];
    let simulate = |block: usize| -> Result<([Moments; N], [Moments; N])> {
        let mut moments = empty;
        let mut pairs = empty;
        let mut normals = vec![0.0; buffer_len];
        blocks.sample(block, skip_dimensions, |draws, paired| {
            let (positive, negative) = sample(draws, &mut normals, paired)?;
            for i in 0..N {
                moments[i].add(positive[i], variance);
            }
            if let Some(negative) = negative {
                for i in 0..N {
                    moments[i].add(negative[i], variance);
                    if statistics {
                        pairs[i].add(positive[i].midpoint(negative[i]), true);
                    }
                }
            }
            Ok(())
        })?;
        Ok((moments, pairs))
    };
    run_blocks(&mut partials, settings.max_active_workers, simulate)?;
    let mut total = empty;
    let mut pairs = empty;
    for (payoffs, pair_means) in partials {
        for i in 0..N {
            total[i].merge(payoffs[i], variance);
            if statistics && settings.antithetic {
                pairs[i].merge(pair_means[i], true);
            }
        }
    }
    Ok((total, pairs, blocks.seed))
}

fn for_each_path_chunk(normals: &mut [f64], mut apply: impl FnMut(&mut [f64])) -> Result<()> {
    for (index, chunk) in normals.chunks_mut(PATH_CHECK_INTERVAL).enumerate() {
        if index != 0 {
            crate::cancellation::check()?;
        }
        apply(chunk);
    }
    Ok(())
}

fn check_path_step(index: usize) -> Result<()> {
    if index != 0 && index % PATH_CHECK_INTERVAL == 0 {
        crate::cancellation::check()?;
    }
    Ok(())
}

fn sample_normal(
    generator: &mut Pcg32,
    spare: &mut Option<f64>,
    cursor: &mut Option<sobol::SobolCursor<'_>>,
) -> f64 {
    if let Some(cursor) = cursor {
        cursor.normal()
    } else if let Some(value) = spare.take() {
        value
    } else {
        let radius = (-2.0 * generator.uniform().ln()).sqrt();
        let (sin, cos) = sin_cos_turns(generator.uniform());
        *spare = Some(radius * sin);
        radius * cos
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "A uniform turn selects the nearest quadrant index from zero through four."
)]
fn sin_cos_turns(turns: f64) -> (f64, f64) {
    const SINE: [f64; 7] = [
        -1.0 / 1_307_674_368_000.0,
        1.0 / 6_227_020_800.0,
        -1.0 / 39_916_800.0,
        1.0 / 362_880.0,
        -1.0 / 5_040.0,
        1.0 / 120.0,
        -1.0 / 6.0,
    ];
    const COSINE: [f64; 8] = [
        1.0 / 20_922_789_888_000.0,
        -1.0 / 87_178_291_200.0,
        1.0 / 479_001_600.0,
        -1.0 / 3_628_800.0,
        1.0 / 40_320.0,
        -1.0 / 720.0,
        1.0 / 24.0,
        -0.5,
    ];
    // Reduce in turns before converting to radians. On ±π/4 the first
    // omitted Taylor terms are below machine epsilon.
    let quadrant = (turns * 4.0 + 0.5) as u32;
    let angle = TAU * (turns - 0.25 * f64::from(quadrant));
    let square = angle * angle;
    let polynomial = |coefficients: &[f64]| {
        coefficients
            .iter()
            .fold(0.0, |value, coefficient| value * square + coefficient)
    };
    let sin = angle + angle * square * polynomial(&SINE);
    let cos = 1.0 + square * polynomial(&COSINE);
    let (sin, cos) = if quadrant & 1 == 0 {
        (sin, cos)
    } else {
        (cos, -sin)
    };
    if quadrant & 2 == 0 {
        (sin, cos)
    } else {
        (-sin, -cos)
    }
}

#[test]
fn box_muller_angles_match_standard_trigonometry() {
    for i in 0..=4096 {
        let turns = f64::from(i) / 4096.0;
        let (sin, cos) = sin_cos_turns(turns);
        let (expected_sin, expected_cos) = (TAU * turns).sin_cos();
        let tolerance = 6.0 * f64::EPSILON;
        assert!(
            (sin - expected_sin).abs() <= tolerance,
            "sine at {turns} turns"
        );
        assert!(
            (cos - expected_cos).abs() <= tolerance,
            "cosine at {turns} turns"
        );
    }
}

fn run_blocks<T: Send>(
    partials: &mut [T],
    max_active_workers: i32,
    simulate: impl Fn(usize) -> Result<T> + Sync,
) -> Result<()> {
    BlockRunner::new(partials.len(), max_active_workers)?.run(partials, |block, value| {
        *value = simulate(block)?;
        Ok(())
    })
}

struct BlockRunner {
    parallel: Option<(Arc<rayon::ThreadPool>, usize)>,
}

fn balanced_block_chunks<T: Send>(
    blocks: &mut [T],
    workers: usize,
) -> impl IndexedParallelIterator<Item = (usize, &mut [T])> {
    let workers = workers.min(blocks.len()).max(1);
    let short_size = blocks.len() / workers;
    let long_count = blocks.len() % workers;
    let split = (workers - long_count) * short_size;
    let (short, long) = blocks.split_at_mut(split);
    // Put the larger chunks last so one of them contains the partial final block.
    short
        .par_chunks_mut(short_size.max(1))
        .enumerate()
        .map(move |(index, chunk)| (index * short_size, chunk))
        .chain(
            long.par_chunks_mut(short_size + 1)
                .enumerate()
                .map(move |(index, chunk)| (split + index * (short_size + 1), chunk)),
        )
}

impl BlockRunner {
    #[expect(
        clippy::cast_sign_loss,
        reason = "Settings validate nonnegative thread counts before selecting workers."
    )]
    fn new(blocks: usize, max_active_workers: i32) -> Result<Self> {
        let available = thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let workers = if max_active_workers == 0 {
            available
        } else {
            (max_active_workers as usize).min(available)
        }
        .min(blocks);
        let parallel = if workers <= 1 {
            None
        } else {
            let pool = WORKER_POOL.get(available)?;
            let workers = workers.min(pool.current_num_threads());
            Some((pool, workers))
        };
        Ok(Self { parallel })
    }

    fn install<T: Send>(&self, operation: impl FnOnce() -> Result<T> + Send) -> Result<T> {
        let Some((pool, _)) = &self.parallel else {
            return operation();
        };
        if pool.current_thread_index().is_some() {
            return operation();
        }
        let tokens = crate::cancellation::current();
        pool.install(|| crate::cancellation::with_tokens(tokens, operation))
    }

    fn run<T: Send>(
        &self,
        blocks: &mut [T],
        apply: impl Fn(usize, &mut T) -> Result<()> + Sync,
    ) -> Result<()> {
        let Some((_, workers)) = &self.parallel else {
            for (index, block) in blocks.iter_mut().enumerate() {
                crate::cancellation::check()?;
                apply(index, block)?;
            }
            return Ok(());
        };
        let tokens = crate::cancellation::current();
        let failed = AtomicBool::new(false);
        self.install(|| {
            // Each chunk runs sequentially, keeping the number of active workers within the cap.
            balanced_block_chunks(blocks, *workers).try_for_each(|(start, blocks)| {
                crate::cancellation::with_tokens(tokens.clone(), || {
                    for (index, block) in blocks.iter_mut().enumerate() {
                        if failed.load(Ordering::Relaxed) {
                            break;
                        }
                        crate::cancellation::check()?;
                        apply(start + index, block)
                            .inspect_err(|_| failed.store(true, Ordering::Relaxed))?;
                    }
                    Ok(())
                })
            })
        })
    }
}

#[derive(Default)]
struct WorkerPool {
    // Pack the owner PID and configured cap into one atomic so claiming the
    // pool and setting its cap cannot race before it is safe to use the mutex.
    configuration: AtomicU64,
    pool: Mutex<Option<Arc<rayon::ThreadPool>>>,
}

const WORKER_CAP_MASK: u64 = (1 << u32::BITS) - 1;
static WORKER_POOL: WorkerPool = WorkerPool {
    configuration: AtomicU64::new(0),
    pool: Mutex::new(None),
};

fn check_pool_process(configuration: u64, current: u64) -> Result<()> {
    let owner = configuration & !WORKER_CAP_MASK;
    if owner != 0 && owner != current {
        return Err(Error::UnsupportedOperation(
            "parallel Monte Carlo is unavailable in a forked child after pool use; start a fresh process or use a serial engine".into(),
        ));
    }
    Ok(())
}

/// Caps the process-wide Monte Carlo pool before its first parallel request.
///
/// Creates no threads. The pool uses at most `max_workers` and available CPU
/// parallelism; the default uses available CPU parallelism. Per-request
/// [`MonteCarloSettings::max_active_workers`] limits active work within this pool.
/// Configuration and initialization are synchronized. Successful calls set the
/// cap before initialization. An initialized pool accepts only its configured
/// cap and reuses its worker threads across requests.
///
/// # Errors
///
/// Returns [`Error::InvalidInput`] for a nonpositive cap and
/// [`Error::UnsupportedOperation`] when changing an initialized pool's cap or
/// configuring a child forked after the parent's first parallel request.
///
/// # Examples
///
/// Configure each process at startup, before submitting pricing work:
///
/// ```no_run
/// # fn main() -> kiyosi::Result<()> {
/// kiyosi::engines::configure_monte_carlo_pool(2)?;
/// # Ok(()) }
/// ```
pub fn configure_monte_carlo_pool(max_workers: i32) -> Result<()> {
    WORKER_POOL.configure(max_workers)
}

impl WorkerPool {
    fn update_unowned(&self, update: impl Fn(u64) -> u64) -> std::result::Result<(), u64> {
        let mut configuration = self.configuration.load(Ordering::Relaxed);
        while configuration <= WORKER_CAP_MASK {
            match self.configuration.compare_exchange_weak(
                configuration,
                update(configuration),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(()),
                Err(current) => configuration = current,
            }
        }
        Err(configuration)
    }

    fn configure(&self, max_workers: i32) -> Result<()> {
        let process = u64::from(std::process::id()) << u32::BITS;
        check_pool_process(self.configuration.load(Ordering::Relaxed), process)?;
        let cap = u32::try_from(max_workers)
            .ok()
            .filter(|&count| count > 0)
            .map(u64::from)
            .ok_or_else(|| Error::InvalidInput("max_workers must be positive".into()))?;
        let Err(configuration) = self.update_unowned(|_| cap) else {
            return Ok(());
        };
        check_pool_process(configuration, process)?;
        let pool = self
            .pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let configured = self.configuration.load(Ordering::Relaxed) & WORKER_CAP_MASK;
        if pool.is_some() && configured != cap {
            return Err(Error::UnsupportedOperation(
                "configure the Monte Carlo pool before its first parallel request".into(),
            ));
        }
        self.configuration.store(process | cap, Ordering::Relaxed);
        Ok(())
    }

    fn get(&self, available: usize) -> Result<Arc<rayon::ThreadPool>> {
        let process = u64::from(std::process::id()) << u32::BITS;
        // Claim ownership before the first lock so a forked child cannot inherit a held lock.
        if let Err(configuration) = self.update_unowned(|configuration| process | configuration) {
            check_pool_process(configuration, process)?;
        }
        let mut cached = self
            .pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pool) = &*cached {
            return Ok(Arc::clone(pool));
        }
        let cap = self.configuration.load(Ordering::Relaxed) & WORKER_CAP_MASK;
        let workers = if cap == 0 {
            available
        } else {
            available.min(usize::try_from(cap).unwrap_or(usize::MAX))
        };
        let pool = Arc::new(build_pool(workers, |worker| {
            thread::Builder::new()
                .name("kiyosi-monte-carlo".into())
                .spawn(move || worker.run())
                .map(|_| ())
        })?);
        *cached = Some(Arc::clone(&pool));
        Ok(pool)
    }
}

fn build_pool(
    workers: usize,
    mut spawn: impl FnMut(rayon::ThreadBuilder) -> io::Result<()>,
) -> Result<rayon::ThreadPool> {
    let mut spawn_error = None;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .spawn_handler(|worker| {
            spawn(worker).map_err(|error| {
                // Rayon exposes only a borrowed I/O cause; retain ownership for Error::Io.
                let kind = error.kind();
                spawn_error = Some(error);
                io::Error::from(kind)
            })
        })
        .build();
    pool.map_err(|error| Error::Io(spawn_error.unwrap_or_else(|| io::Error::other(error))))
}

pub(crate) fn unstable() -> Error {
    Error::ComputationFailure("Monte Carlo produced a non-finite parameter, path or result".into())
}

fn transition(
    rate: f64,
    dividend: f64,
    sigma: f64,
    time: f64,
    discount_time: f64,
) -> Result<(f64, f64, f64)> {
    let drift = (rate - dividend - 0.5 * sigma * sigma) * time;
    let diffusion = sigma * time.sqrt();
    let log_discount = -rate * discount_time;
    if !drift.is_finite() || !diffusion.is_finite() || !log_discount.is_finite() {
        return Err(unstable());
    }
    Ok((drift, diffusion, log_discount))
}

fn safe_log_returns(spot: f64) -> std::ops::RangeInclusive<f64> {
    let log_spot = spot.ln();
    // Leave room for rounding in both the exponential and the scaled spot.
    let low = f64::MIN_POSITIVE.ln() + 1.0;
    let high = f64::MAX.ln() - 1.0;
    low.max(low - log_spot)..=high.min(high - log_spot)
}

fn scaled_value(scale: f64, weight: f64, log_discount: f64) -> Result<f64> {
    let result = discounted_product(scale, weight, log_discount);
    if !result.is_finite() {
        return Err(unstable());
    }
    Ok(result)
}

#[derive(Clone, Copy, Default)]
struct Moments {
    count: usize,
    scale: f64,
    mean: f64,
    m2: f64,
}

impl Moments {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Sample counts are bounded by the validated path limit of ten million and fit exactly in f64."
    )]
    fn add(&mut self, value: f64, variance: bool) {
        // Normalize before accumulating so finite prices survive overflowing sums and squares.
        if value.abs() > self.scale {
            let ratio = self.scale / value.abs();
            self.mean *= ratio;
            if variance {
                self.m2 *= ratio * ratio;
            }
            self.scale = value.abs();
        }
        self.count += 1;
        let value = if self.scale == 0.0 {
            0.0
        } else {
            value / self.scale
        };
        let delta = value - self.mean;
        self.mean += delta / self.count as f64;
        if variance {
            self.m2 += delta * (value - self.mean);
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "Sample counts are bounded by the validated path limit of ten million and fit exactly in f64."
    )]
    fn merge(&mut self, other: Self, variance: bool) {
        if self.count == 0 {
            *self = other;
            return;
        }
        let scale = self.scale.max(other.scale);
        let left = if scale == 0.0 {
            0.0
        } else {
            self.scale / scale
        };
        let right = if scale == 0.0 {
            0.0
        } else {
            other.scale / scale
        };
        let delta = other.mean * right - self.mean * left;
        let count = self.count + other.count;
        self.mean = self.mean * left + delta * (other.count as f64 / count as f64);
        if variance {
            self.m2 = self.m2 * left * left
                + other.m2 * right * right
                + delta * delta * (self.count as f64 * (other.count as f64 / count as f64));
        }
        self.count = count;
        self.scale = scale;
    }
}

// PCG-XSH-RR pseudorandom number generator.
#[derive(Clone, Copy)]
struct Pcg32 {
    state: u64,
    increment: u64,
}
impl Pcg32 {
    const MULTIPLIER: u64 = 6_364_136_223_846_793_005;

    fn advance(&mut self, mut distance: usize) {
        // Square the affine transition to skip a power of two draws at a time.
        let mut multiplier = Self::MULTIPLIER;
        let mut increment = self.increment;
        while distance != 0 {
            if distance & 1 != 0 {
                self.state = self.state.wrapping_mul(multiplier).wrapping_add(increment);
            }
            increment = increment.wrapping_mul(multiplier.wrapping_add(1));
            multiplier = multiplier.wrapping_mul(multiplier);
            distance >>= 1;
        }
    }

    fn new(seed: u64, stream: u64) -> Self {
        let mut result = Self {
            state: 0,
            increment: (stream << 1) | 1,
        };
        result.next();
        result.state = result.state.wrapping_add(seed);
        result.next();
        result
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "PCG XSH-RR intentionally retains the low 32 bits before rotation."
    )]
    fn next(&mut self) -> u32 {
        let previous = self.state;
        self.state = previous
            .wrapping_mul(Self::MULTIPLIER)
            .wrapping_add(self.increment);
        (((previous >> 18 ^ previous) >> 27) as u32).rotate_right((previous >> 59) as u32)
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "The random word contains 52 bits and converts exactly to f64."
    )]
    fn uniform(&mut self) -> f64 {
        let bits = (u64::from(self.next()) << 20) | u64::from(self.next() >> 12);
        // The half-unit offset keeps Box-Muller inputs strictly inside (0, 1).
        (bits as f64 + 0.5) / 4_503_599_627_370_496.0
    }
}
