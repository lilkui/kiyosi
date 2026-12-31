use crate::numerics::{
    Sum, checked, discounted_product, finite_price, log_add, log_mean_exponential, log_ratio,
    scaled_cash,
};
use crate::{
    Error, EuropeanOption, OptionType, PricingContext, Result, Timestamp,
    instruments::OptionContract,
};

/// Denotes no realized average before averaging starts; see [`GeometricAveragePriceOption::new`].
pub const DEFAULT_REALIZED_AVERAGE: Option<f64> = None;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AverageTerms {
    pub(crate) terms: EuropeanOption,
    pub(crate) averaging_start: Timestamp,
    pub(crate) realized: Option<f64>,
}

#[derive(Clone, Copy)]
pub(crate) enum DeterministicAverage {
    Cash(f64),
    Log {
        reference: f64,
        growth: f64,
        geometric: bool,
    },
    ArithmeticChange {
        reference: f64,
        change: f64,
    },
}

impl DeterministicAverage {
    fn arithmetic_distance(
        terms: &AverageTerms,
        valuation: Timestamp,
        strike: f64,
        reference: f64,
        change: f64,
    ) -> (f64, f64) {
        let residual = terms.strike_residual(valuation, strike, reference);
        let magnitude = reference.max(residual.abs());
        // Preserve tiny cash changes and leave room to add large ones before discounting.
        let scale = if magnitude < 1.0 {
            f64::from_bits((1023 + 512) << 52)
        } else if magnitude > 0.5 * f64::MAX {
            0.5
        } else {
            1.0
        };
        (change.mul_add(reference * scale, -residual * scale), scale)
    }

    fn distance(self, terms: &AverageTerms, valuation: Timestamp, strike: f64) -> f64 {
        match self {
            Self::ArithmeticChange { reference, change } => {
                Self::arithmetic_distance(terms, valuation, strike, reference, change).0
            }
            Self::Cash(average) => average - strike,
            Self::Log {
                reference,
                growth,
                geometric,
            } => {
                let strike = if geometric {
                    strike
                } else {
                    terms.strike_residual(valuation, strike, 0.0)
                };
                if strike <= 0.0 {
                    f64::INFINITY
                } else {
                    log_ratio(reference, strike) + growth
                }
            }
        }
    }

    pub(crate) fn price(
        self,
        terms: &AverageTerms,
        valuation: Timestamp,
        strike: f64,
        log_discount: f64,
    ) -> Result<f64> {
        let sign = terms.sign();
        let price = match self {
            Self::ArithmeticChange { reference, change } => {
                let (distance, scale) =
                    Self::arithmetic_distance(terms, valuation, strike, reference, change);
                let payoff = (sign * distance).max(0.0);
                if log_discount == 0.0 {
                    payoff / scale
                } else {
                    scaled_cash(payoff, log_discount - scale.ln())
                }
            }
            Self::Cash(average) => {
                let payoff = (sign * (average - strike)).max(0.0);
                if log_discount == 0.0 {
                    payoff
                } else {
                    scaled_cash(payoff, log_discount)
                }
            }
            Self::Log {
                reference,
                growth,
                geometric,
            } => {
                let strike = if geometric {
                    strike
                } else {
                    terms.strike_residual(valuation, strike, 0.0)
                };
                if strike <= 0.0 {
                    if sign < 0.0 {
                        0.0
                    } else {
                        scaled_cash(reference, log_discount + growth)
                            + scaled_cash(-strike, log_discount)
                    }
                } else {
                    let moneyness = sign * (log_ratio(reference, strike) + growth);
                    let fraction = -(-moneyness.max(0.0)).exp_m1();
                    if sign > 0.0 {
                        discounted_product(reference, fraction, log_discount + growth)
                    } else {
                        discounted_product(strike, fraction, log_discount)
                    }
                }
            }
        };
        checked(price)
    }
}

impl AverageTerms {
    pub(crate) fn settlement(&self, context: &PricingContext) -> Result<f64> {
        checked(
            (self.sign() * (self.realized.unwrap_or(context.spot_price()) - self.terms.strike()))
                .max(0.0),
        )
    }
    fn new(
        direction: OptionType,
        strike: f64,
        start: Timestamp,
        averaging: Timestamp,
        end: Timestamp,
        realized: Option<f64>,
    ) -> Result<Self> {
        if realized.is_some_and(|value| !value.is_finite() || value <= 0.0) {
            return Err(Error::InvalidInput(
                "realized average must be finite and positive".into(),
            ));
        }
        let terms = EuropeanOption::new(direction, strike, start, end)?;
        if averaging < start || averaging > end {
            return Err(Error::InvalidInput(
                "averaging start must be within contract life".into(),
            ));
        }
        Ok(Self {
            terms,
            averaging_start: averaging,
            realized,
        })
    }
    pub(crate) fn validate(&self, context: &PricingContext) -> Result<f64> {
        let valuation = context.valuation_time();
        let expiry = self.terms.expiry_time();
        if valuation < self.terms.effective_time() || valuation > expiry {
            return Err(Error::InvalidInput(
                "valuation must be within contract life".into(),
            ));
        }
        if valuation > self.averaging_start && self.realized.is_none() {
            return Err(Error::MissingHistory(
                "prior realized average is required".into(),
            ));
        }
        if valuation <= self.averaging_start && self.realized.is_some() {
            return Err(Error::InvalidInput(
                "realized average must match the elapsed averaging period".into(),
            ));
        }
        Ok(valuation.years_until(expiry))
    }
    pub(crate) fn period(&self) -> f64 {
        self.averaging_start.years_until(self.terms.expiry_time())
    }

    pub(crate) fn geometric_moneyness(&self, spot: f64, valuation: Timestamp) -> f64 {
        let strike = self.terms.strike();
        let spot_ratio = log_ratio(spot, strike);
        let Some(realized) = self.realized else {
            return spot_ratio;
        };
        let period = self.period();
        let remaining = valuation.years_until(self.terms.expiry_time()) / period;
        let elapsed = self.averaging_start.years_until(valuation) / period;
        // Keep each contribution relative to strike so a short remaining period survives.
        remaining.mul_add(spot_ratio, elapsed * log_ratio(realized, strike))
    }

    pub(crate) fn geometric_carry(&self, context: &PricingContext) -> Result<f64> {
        let model = context.bsm_parameters()?;
        let (risk, dividend) = (model.risk_free_curve(), model.dividend_curve());
        let valuation = context.valuation_time();
        let start = self.averaging_start.max(valuation);
        let expiry = self.terms.expiry_time();
        let carry = |from, to| -> Result<f64> {
            Ok(dividend.log_factor(from, to)? - risk.log_factor(from, to)?)
        };
        let flat = context.model_parameters().has_flat_rate_curves();
        if !flat {
            context.validate_curve_horizon(expiry)?;
        }
        let mut weighted = Sum::default();
        if valuation < start {
            weighted.add(carry(valuation, start)?);
        }
        let period = self.period();
        let mut from = start;
        let checkpoints = (!flat).then(|| context.curve_checkpoints(start, expiry));
        for to in checkpoints
            .into_iter()
            .flatten()
            .chain(flat.then_some(expiry))
        {
            crate::cancellation::check()?;
            let remaining = from.years_until(expiry).midpoint(to.years_until(expiry));
            weighted.add(carry(from, to)? * (remaining / period));
            from = to;
        }
        finite_price(weighted.total())
    }

    pub(crate) fn sign(&self) -> f64 {
        if self.terms.option_type() == OptionType::Call {
            1.0
        } else {
            -1.0
        }
    }
    pub(crate) fn deterministic_average(
        &self,
        context: &PricingContext,
        geometric: bool,
    ) -> Result<DeterministicAverage> {
        let model = context.bsm_parameters()?;
        let valuation = context.valuation_time();
        let expiry = self.terms.expiry_time();
        let carry = |from, to| -> Result<f64> {
            Ok(model.dividend_curve().log_factor(from, to)?
                - model.risk_free_curve().log_factor(from, to)?)
        };
        let start = self.averaging_start.max(valuation);
        let period = self.period();
        let spot = context.spot_price();
        let scaled_average = |reference, growth| {
            finite_price(growth).map(|growth| DeterministicAverage::Log {
                reference,
                growth,
                geometric,
            })
        };
        if geometric {
            let growth = self.geometric_carry(context)?;
            return if self
                .realized
                .is_some_and(|realized| realized.to_bits() != spot.to_bits())
            {
                let moneyness = self.geometric_moneyness(spot, valuation) + growth;
                scaled_average(self.terms.strike(), moneyness)
            } else if growth == 0.0 {
                Ok(DeterministicAverage::Cash(spot))
            } else {
                scaled_average(spot, growth)
            };
        }

        let mut arithmetic_change = Some(Sum::default());
        let mut log_total = f64::NEG_INFINITY;
        let mut cumulative = Sum::default();
        cumulative.add(carry(valuation, start)?);
        let mut previous = start;
        let checkpoint_start = if context.model_parameters().has_flat_rate_curves() {
            expiry
        } else {
            start
        };
        for to in context
            .curve_checkpoints(checkpoint_start, expiry)
            .filter(|&to| to > start)
        {
            crate::cancellation::check()?;
            let from = std::mem::replace(&mut previous, to);
            let a = cumulative.total();
            let delta = carry(from, to)?;
            cumulative.add(delta);
            let weight = from.years_until(to) / period;
            let growth = a + log_mean_exponential(delta);
            if let Some(change) = &mut arithmetic_change {
                if growth.abs() <= 0.5 {
                    change.add(weight * growth.exp_m1());
                    continue;
                }
                // For large moves, sum positive averages in log space so a small
                // remaining average survives cancellation against the constant spot.
                log_total = (start.years_until(from) / period + change.total()).ln();
                arithmetic_change = None;
            }
            log_total = log_add(log_total, weight.ln() + growth);
        }
        if let Some(change) = arithmetic_change {
            Ok(DeterministicAverage::ArithmeticChange {
                reference: spot,
                change: change.total(),
            })
        } else {
            scaled_average(spot, log_total)
        }
    }

    /// Subtracts the accrued average and an optional constant future spot from the strike.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Time conversion retains the rounded high part and the exact integer remainder."
    )]
    pub(crate) fn strike_residual(&self, valuation: Timestamp, strike: f64, spot: f64) -> f64 {
        // Power-of-two scaling keeps each time product finite and lifts tiny prices.
        const TIME_SCALE: f64 = 1.0 / (1_u64 << 61) as f64;
        const SMALL_CASH_SCALE: f64 = f64::from_bits((1023 + 512) << 52);

        let period = self.averaging_start.micros_until(self.terms.expiry_time());
        let elapsed = self.averaging_start.micros_until(valuation).min(period);
        let Some(realized) = self.realized.filter(|_| elapsed > 0) else {
            return strike - spot;
        };
        let parts = |micros: i64| {
            let high = micros as f64;
            [
                high * TIME_SCALE,
                (micros - high as i64) as f64 * TIME_SCALE,
            ]
        };
        let [total, total_low] = parts(period);
        let [past, past_low] = parts(elapsed);
        let [future, future_low] = parts(period - elapsed);
        let scale = if strike.max(realized).max(spot) < 1.0 {
            SMALL_CASH_SCALE
        } else {
            1.0
        };
        let (cash, history, terminal) = (strike * scale, realized * scale, spot * scale);
        let full = cash * total;
        let accrued = history * past;
        let remaining = terminal * future;
        let mut difference = Sum::default();
        for term in [
            full,
            -accrued,
            -remaining,
            cash.mul_add(total, -full),
            -history.mul_add(past, -accrued),
            -terminal.mul_add(future, -remaining),
            cash * total_low,
            -history * past_low,
            -terminal * future_low,
        ] {
            difference.add(term);
        }
        (difference.total() / total / scale).clamp(-realized.max(spot), strike)
    }
}

macro_rules! average_option {
    ($name:ident, $description:literal, $geometric:literal) => {
        #[doc = $description]
        ///
        /// Owns validated continuously monitored averaging terms; a zero-length window fixes once at expiry.
        ///
        /// See [`Self::new`] for construction and [`Self::replace`] for history updates.
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name(pub(crate) AverageTerms);
        impl $name {
            /// Returns a validated copy with the supplied fields applied.
            ///
            /// The supplied average applies to the elapsed averaging interval at valuation.
            /// Valuation-relative checks occur during pricing; changing terms retains history.
            ///
            /// # Errors
            ///
            /// See [`Self::new`] for validation rules and construction examples.
            ///
            /// # Examples
            ///
            /// ```rust
            /// use kiyosi::{AveragePriceOptionChanges, Date, GeometricAveragePriceOption,
            ///     OptionType};
            /// # fn main() -> kiyosi::Result<()> {
            /// let start = Date::new(2025, 1, 2)?.start_of_day();
            /// let original = GeometricAveragePriceOption::new(OptionType::Call,
            ///     100.0, start, start, start.add_days(10)?, None)?;
            /// let seasoned = original.replace(AveragePriceOptionChanges {
            ///     realized_average: Some(Some(104.0)), ..Default::default()
            /// })?;
            /// assert_eq!(seasoned.realized_average(), Some(104.0));
            /// assert_eq!(original.realized_average(), None);
            /// # Ok(()) }
            /// ```
            pub fn replace(&self, changes: AveragePriceOptionChanges) -> Result<Self> {
                Self::new(
                    changes.option_type.unwrap_or(self.option_type()),
                    changes.strike.unwrap_or(self.strike()),
                    changes.effective_time.unwrap_or(self.effective_time()),
                    changes
                        .averaging_start_time
                        .unwrap_or(self.averaging_start_time()),
                    changes.expiry_time.unwrap_or(self.expiry_time()),
                    changes.realized_average.unwrap_or(self.realized_average()),
                )
            }
            /// Creates an average-price contract.
            ///
            /// Use `None` when no realized average is known. Pricing requires a
            /// positive realized average strictly after the averaging start.
            /// History covers averaging strictly before the requested valuation time.
            /// The caller supplies the applicable average; no observations are reconstructed.
            ///
            /// # Errors
            ///
            /// Returns [`Error::InvalidInput`] for invalid strike, nonpositive or non-finite
            /// supplied history, reversed life times, or averaging outside contract life.
            /// Diagnostic order is unspecified when several inputs are invalid.
            ///
            /// # Examples
            ///
            /// ```rust
            /// use kiyosi::{Date, OptionType, GeometricAveragePriceOption,
            ///     ArithmeticAveragePriceOption};
            /// # fn main() -> kiyosi::Result<()> {
            /// let start = Date::new(2025, 1, 1)?.start_of_day();
            /// let end = Date::new(2026, 1, 1)?.start_of_day();
            /// let geometric = GeometricAveragePriceOption::new(OptionType::Call,
            ///     100.0, start, start, end, None)?;
            /// let arithmetic = ArithmeticAveragePriceOption::new(OptionType::Put,
            ///     100.0, start, start, end, None)?;
            /// assert_eq!(geometric.realized_average(), None);
            /// assert_eq!(arithmetic.averaging_start_time(), start);
            /// # Ok(()) }
            /// ```
            pub fn new(
                option_type: OptionType,
                strike: f64,
                effective_time: Timestamp,
                averaging_start_time: Timestamp,
                expiry_time: Timestamp,
                realized_average: impl Into<Option<f64>>,
            ) -> Result<Self> {
                Ok(Self(AverageTerms::new(
                    option_type,
                    strike,
                    effective_time,
                    averaging_start_time,
                    expiry_time,
                    realized_average.into(),
                )?))
            }
            /// Returns the direction; see [`Self::new`].
            pub fn option_type(&self) -> OptionType {
                self.0.terms.option_type()
            }
            /// Returns the positive strike; see [`Self::new`].
            pub fn strike(&self) -> f64 {
                self.0.terms.strike()
            }
            /// Returns the inclusive effective time; see [`Self::new`].
            pub fn effective_time(&self) -> Timestamp {
                self.0.terms.effective_time()
            }
            /// Returns the inclusive expiry timestamp; see [`Self::new`].
            pub fn expiry_time(&self) -> Timestamp {
                self.0.terms.expiry_time()
            }
            /// Returns the averaging start; see [`Self::new`].
            pub fn averaging_start_time(&self) -> Timestamp {
                self.0.averaging_start
            }
            /// Returns the caller-supplied history, or `None` if unknown; see [`Self::replace`].
            pub fn realized_average(&self) -> Option<f64> {
                self.0.realized
            }
        }
        impl OptionContract for $name {
            fn volatility_affects_price(&self, context: &PricingContext) -> bool {
                $geometric
                    || self
                        .0
                        .strike_residual(context.valuation_time(), self.strike(), 0.0)
                        > 0.0
            }
            fn effective_time(&self) -> Timestamp {
                self.effective_time()
            }
            fn expiry_time(&self) -> Timestamp {
                self.expiry_time()
            }
            fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
                if self.realized_average().is_some() {
                    Some(0.0)
                } else {
                    self.0.terms.linear_expiry_delta(spot)
                }
            }
            fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
                if context
                    .model_parameters()
                    .as_bsm()
                    .is_ok_and(|model| model.volatility() == 0.0)
                    && context.valuation_time() < self.expiry_time()
                    && self.0.period() > 0.0
                {
                    let distance = |spot| -> Result<f64> {
                        let bumped = context.replace(crate::PricingContextChanges {
                            spot_price: Some(spot),
                            ..Default::default()
                        })?;
                        Ok(self.0.deterministic_average(&bumped, $geometric)?.distance(
                            &self.0,
                            context.valuation_time(),
                            self.strike(),
                        ))
                    };
                    return distance(context.spot_price() - radius)
                        .and_then(|low| {
                            distance(context.spot_price() + radius).map(|high| (low, high))
                        })
                        .is_ok_and(|(low, high)| low <= 0.0 && high >= 0.0);
                }
                self.realized_average().is_none()
                    && self.0.terms.at_spot_discontinuity(context, radius)
            }
            fn time_stencil_available(
                &self,
                context: &PricingContext,
                before: Timestamp,
                after: Timestamp,
            ) -> bool {
                let start = self.averaging_start_time();
                let history_available = if self.realized_average().is_none() {
                    after <= start
                } else {
                    before > start
                };
                history_available
                    && crate::engines::deterministic::time_stencil_preserves_payoff(
                        self, context, before, after,
                    )
            }
            fn rate_stencil_available(
                &self,
                low: &PricingContext,
                high: &PricingContext,
            ) -> Result<bool> {
                if self.0.period() == 0.0 {
                    return self.0.terms.rate_stencil_available(low, high);
                }
                if !crate::engines::deterministic::enabled_until(low, self.expiry_time())? {
                    return Ok(true);
                }
                let side = |context: &PricingContext| -> Result<_> {
                    let distance = self.0.deterministic_average(context, $geometric)?.distance(
                        &self.0,
                        context.valuation_time(),
                        self.strike(),
                    );
                    Ok(distance.partial_cmp(&0.0))
                };
                let low = side(low)?;
                Ok(matches!(
                    low,
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Greater)
                ) && low == side(high)?)
            }
        }
    };
}
average_option!(
    GeometricAveragePriceOption,
    "Defines a geometric average-price Asian option.",
    true
);
average_option!(
    ArithmeticAveragePriceOption,
    "Defines an arithmetic average-price Asian option.",
    false
);

/// Selects replacements for continuous average-price Asian options.
///
/// Absent fields default to the source values. `Some(None)` clears realized history to
/// unknown. See [`GeometricAveragePriceOption::replace`] for an example.
#[derive(Clone, Copy, Debug, Default)]
pub struct AveragePriceOptionChanges {
    /// Replaces [`option_type`](GeometricAveragePriceOption::option_type).
    pub option_type: Option<OptionType>,
    /// Replaces [`strike`](GeometricAveragePriceOption::strike).
    pub strike: Option<f64>,
    /// Replaces [`effective_time`](GeometricAveragePriceOption::effective_time).
    pub effective_time: Option<Timestamp>,
    /// Replaces [`averaging_start_time`](GeometricAveragePriceOption::averaging_start_time).
    pub averaging_start_time: Option<Timestamp>,
    /// Replaces [`expiry_time`](GeometricAveragePriceOption::expiry_time).
    pub expiry_time: Option<Timestamp>,
    /// Replaces [`realized_average`](GeometricAveragePriceOption::realized_average).
    pub realized_average: Option<Option<f64>>,
}
