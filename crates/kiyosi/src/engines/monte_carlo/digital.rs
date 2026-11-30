use super::{
    PathBlocks, TERMINAL_PEAK_SCALING_WIDTH, greeks, path_means, run_blocks, scaled_value, unstable,
};
use crate::{
    DigitalOption, Greek, GreeksRequest, OptionType, PricingContext, PricingEngine, PricingResult,
    Result,
    engines::{MonteCarloEstimate, MonteCarloSampling, MonteCarloSettings},
};

/// Prices European cash-or-nothing and asset-or-nothing contracts by terminal sampling.
///
/// Uses flat BSM rates, strict in-the-money tests in standardized normal coordinates and likelihood-ratio
/// delta/gamma. Other engine Greeks are absent; scalar numerical sensitivities
/// are available through [`crate::numerical_greeks`].
/// Sampling, exact path counts, thread caps and reproducibility follow
/// [`crate::MonteCarloVanillaEngine`]. Shared and distinct instances permit concurrent
/// calls with request-owned samples and shared workers. See [`Self::price_with_greeks`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonteCarloDigitalEngine {
    settings: MonteCarloSettings,
}

impl MonteCarloDigitalEngine {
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
    pub fn with_resolved_seed(&self) -> crate::Result<Self> {
        Ok(Self {
            settings: self.settings.with_resolved_seed()?,
        })
    }

    /// Creates an engine with validated shared CPU sampling settings.
    ///
    /// See [`crate::MonteCarloVanillaEngine::new`] for sampling configuration examples.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::InvalidInput`] for invalid paths, threads or sampling.
    pub fn new(settings: MonteCarloSettings) -> Result<Self> {
        settings.validate()?;
        Ok(Self { settings })
    }

    /// Returns owned settings. See [`Self::new`] for configuration examples.
    pub fn settings(&self) -> MonteCarloSettings {
        self.settings
    }

    fn native(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
        request: GreeksRequest,
        statistics: bool,
    ) -> Result<(PricingResult, Option<f64>)> {
        self.validate_applicability(context)?;
        if crate::engines::deterministic::enabled(context) {
            let error = (statistics && self.settings.sampling == MonteCarloSampling::PseudoRandom)
                .then_some(0.0);
            return Ok((
                PricingResult::new(crate::engines::deterministic::vanilla(
                    option,
                    crate::engines::Payoff::digital(option),
                    context,
                )?)?,
                error,
            ));
        }
        let valuation = context.valuation_time();
        let expiry = option.expiry_time();
        crate::instruments::monitoring::validate_life(option, context)?;
        let spot = context.spot_price();
        let call = option.option_type() == OptionType::Call;
        let time = valuation.years_until(expiry);
        if time == 0.0 {
            let result = PricingResult::new(crate::engines::Payoff::digital(option).value(spot))?;
            let error = (statistics && self.settings.sampling == MonteCarloSampling::PseudoRandom)
                .then_some(0.0);
            return Ok((result, error));
        }
        let model = context.natural_bsm_parameters()?;
        context.validate_curve_coverage(option.expiry_time())?;
        let rate = model.flat_risk_free_rate()?;
        let dividend = model.flat_dividend_yield()?;
        let sigma = model.volatility();
        let root = time.sqrt();
        let width = sigma * root;
        let carry = (rate - dividend) * time;
        let (_, d2) = crate::engines::analytic::european::black_scholes_arguments(
            context.log_forward_moneyness(option.expiry_time(), option.strike(), carry),
            sigma,
            root,
        );
        let asset = option.payout().is_none();
        let amount = option.payout().unwrap_or(spot);
        let discount = -if asset { dividend } else { rate } * time;
        let half_variance = if asset { (0.5 * width) * width } else { 0.0 };
        if !width.is_finite() || !carry.is_finite() || !(discount - half_variance).is_finite() {
            return Err(unstable());
        }
        let pays = |normal| {
            // Standardization retains exercise when the terminal spot rounds to strike.
            let distance = d2 + normal;
            if call { distance > 0.0 } else { distance < 0.0 }
        };
        let mut settings = self.settings;
        let (anchor, drift, log_scale) = if asset && width > TERMINAL_PEAK_SCALING_WIDTH {
            // Center wide samples on their largest paying draw to retain small payoffs.
            settings = settings.with_resolved_seed()?;
            let peak = peak_paying_normal(settings, pays)?;
            (peak, 0.0, width.mul_add(peak, discount - half_variance))
        } else {
            (0.0, -half_variance, discount)
        };
        let (means, standard_error, seed) = path_means(settings, 1, statistics, |normals| {
            let normal = normals[0];
            if !pays(normal) {
                return Ok([0.0; 3]);
            }
            let payoff = if asset {
                width.mul_add(normal - anchor, drift).exp()
            } else {
                1.0
            };
            Ok([
                payoff,
                if request.has(Greek::Delta) {
                    payoff * normal
                } else {
                    0.0
                },
                if request.has(Greek::Gamma) {
                    payoff * (-width).mul_add(normal, normal * normal - 1.0)
                } else {
                    0.0
                },
            ])
        })?;
        let mut result = PricingResult::new(scaled_value(amount, means[0], log_scale)?)?;
        let log_width = sigma.ln() + root.ln();
        // For asset Greeks one factor of spot cancels against the payoff scale.
        let log_spot = spot.ln();
        let (greek_amount, delta_weight) = if asset {
            (1.0, -log_width)
        } else {
            (amount, -log_width - log_spot)
        };
        if request.has(Greek::Delta) {
            result.set(
                request,
                Greek::Delta,
                scaled_value(greek_amount, means[1], log_scale + delta_weight)?,
            )?;
        }
        if request.has(Greek::Gamma) {
            result.set(
                request,
                Greek::Gamma,
                scaled_value(
                    greek_amount,
                    means[2],
                    log_scale + delta_weight - log_spot - log_width,
                )?,
            )?;
        }
        let standard_error = standard_error
            .map(|error| scaled_value(amount, error, log_scale))
            .transpose()?;
        Ok((result.with_seed(Some(seed)), standard_error))
    }
}

fn peak_paying_normal(
    settings: MonteCarloSettings,
    pays: impl Fn(f64) -> bool + Sync,
) -> Result<f64> {
    let blocks = PathBlocks::new(settings, 1)?;
    let mut peaks = vec![f64::NEG_INFINITY; blocks.count()];
    run_blocks(&mut peaks, settings.max_active_workers, |block| {
        let mut peak = f64::NEG_INFINITY;
        blocks.sample(block, false, |draws, paired| {
            let normal = draws.normal();
            for draw in [Some(normal), paired.then_some(-normal)]
                .into_iter()
                .flatten()
            {
                if pays(draw) {
                    peak = peak.max(draw);
                }
            }
            Ok(())
        })?;
        Ok(peak)
    })?;
    let peak = peaks.into_iter().fold(f64::NEG_INFINITY, f64::max);
    Ok(if peak.is_finite() { peak } else { 0.0 })
}

impl PricingEngine<DigitalOption> for MonteCarloDigitalEngine {
    fn price_with_seed(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
    ) -> Result<(f64, Option<u64>)> {
        let (result, _) = self.native(option, context, GreeksRequest::new([]), false)?;
        Ok((result.price(), result.seed()))
    }
    fn greek_method(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
    ) -> Result<crate::GreekMethod> {
        <Self as PricingEngine<DigitalOption>>::validate_applicability(self, context)?;
        Ok(crate::GreekMethod::for_valuation(
            option,
            context,
            if crate::engines::deterministic::enabled(context) {
                crate::GreekMethod::NativeWithSpotControl
            } else {
                crate::GreekMethod::Native
            },
        ))
    }

    /// Returns a price with sampling standard error and an asymptotic 95% interval.
    ///
    /// Uncertainty follows [`MonteCarloEstimate`]; terminal pseudorandom settlements
    /// have zero uncertainty. See [`Self::price_with_greeks`] for an example.
    ///
    /// # Errors
    ///
    /// Propagates [`Self::price`] errors and returns [`crate::Error::ComputationFailure`]
    /// for non-finite uncertainty or confidence bounds.
    ///
    /// # Panics
    ///
    /// Propagates worker panics as in [`Self::price`].
    ///
    /// # Aborts
    ///
    /// Allocation exhaustion follows the allocator's behavior, as in [`Self::price`].
    fn price_with_statistics(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
    ) -> Result<MonteCarloEstimate> {
        let (result, standard_error) =
            self.native(option, context, GreeksRequest::new([]), true)?;
        MonteCarloEstimate::from_sampling(
            result.price(),
            standard_error,
            self.settings(),
            result.seed(),
        )
    }
    fn validate_applicability(&self, context: &PricingContext) -> Result<()> {
        crate::engines::flat_rates(context).map(|_| ())
    }
    fn validate_solver_seed(&self) -> Result<()> {
        self.settings().validate_solver_seed()
    }

    fn prepare_request(&self) -> Result<Option<Box<dyn PricingEngine<DigitalOption> + '_>>> {
        prepare_seeded_request!(self, self.settings)
    }
    /// Returns the discounted terminal mean, settling strictly in the money at expiry.
    ///
    /// See [`Self::price_with_greeks`] for an example and [`crate::CancellationToken`]
    /// for cancellation. Operational failures preserve their native
    /// [`std::io::Error`] through [`crate::Error::Io`].
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::UnsupportedOperation`] for nonconstant rate curves before life
    /// validation, [`crate::Error::InvalidInput`] after expiry or outside curve coverage,
    /// and [`crate::Error::ComputationFailure`] for non-finite parameters, samples or
    /// results.
    ///
    /// # Panics
    ///
    /// Propagates worker panics after the call's parallel work has finished.
    ///
    /// # Aborts
    ///
    /// Allocation exhaustion follows the allocator's behavior (normally process abort).
    fn price(&self, option: &DigitalOption, context: &PricingContext) -> Result<f64> {
        self.price_with_seed(option, context)
            .map(|(price, _)| price)
    }

    /// Returns requested likelihood-ratio delta/gamma from the price's normal draws.
    ///
    /// Terminal stencils use the request's spot shift. See [`Self::price_with_greeks`]
    /// for estimation with default shifts.
    /// Other Greeks are absent. Expiry delta and gamma use terminal payoff stencils; before expiry no numerical bumps
    /// are required. Near-expiry estimates can have substantial sampling error.
    ///
    /// # Errors
    ///
    /// Checks flat-rate applicability before shifts, then propagates
    /// [`Self::price`] errors. Non-finite requested Greek samples return
    /// [`crate::Error::ComputationFailure`].
    ///
    /// # Panics
    ///
    /// Propagates worker panics after the call's parallel work, as in [`Self::price`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{PricingEngine, MonteCarloDigitalEngine, DigitalOption,
    ///     BlackScholesMertonParameters, Date, OptionType, PricingContext, Greek, GreeksRequest,
    ///     engines::MonteCarloSettings};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0,
    ///     start, Date::new(2026, 1, 1)?.start_of_day())?;
    /// let context = PricingContext::new(
    ///     BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?, 100.0, start.into())?;
    /// let engine = MonteCarloDigitalEngine::new(MonteCarloSettings {
    ///     seed: Some(42), ..Default::default()
    /// })?;
    /// let result = engine.price_with_greeks(&option, &context,
    ///     GreeksRequest::all())?;
    /// assert!(result.require(Greek::Delta)? > 0.0);
    /// assert!(result.get(Greek::Vega).is_none());
    /// let estimate = engine.price_with_statistics(&option, &context)?;
    /// assert!(estimate.standard_error().is_some());
    /// # Ok(()) }
    /// ```
    fn price_with_greeks_with_settings(
        &self,
        option: &DigitalOption,
        context: &PricingContext,
        request: GreeksRequest,
        settings: crate::NumericalShiftSettings,
    ) -> Result<PricingResult> {
        greeks(self, option, context, request, settings, || {
            self.native(option, context, request, false)
                .map(|result| result.0)
        })
    }
}
