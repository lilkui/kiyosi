use crate::{Error, Result, error::finite};
use crate::{PricingContext, Timestamp};

/// Selects the call or put payoff direction.
///
/// See [`EuropeanOption::new`] for a contract example.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OptionType {
    /// Pays the positive excess of spot over strike.
    Call,
    /// Pays the positive excess of strike over spot.
    Put,
}

impl OptionType {
    #[expect(
        clippy::float_cmp,
        reason = "Exact strike equality locates the terminal payoff kink."
    )]
    pub(crate) fn expiry_delta(self, spot: f64, strike: f64) -> Option<f64> {
        (spot != strike).then(|| match self {
            Self::Call => f64::from(spot > strike),
            Self::Put => -f64::from(spot < strike),
        })
    }
}

/// Owns a validated European vanilla contract.
///
/// Fixed strike and terminal settlement permit valuation before its effective
/// timestamp, subject to model coverage. See [`OptionContract::valuation_start`].
///
/// See [`Self::new`] for construction and [`crate::AnalyticEuropeanEngine`] for pricing.
#[derive(Clone, Debug, PartialEq)]
pub struct EuropeanOption {
    option_type: OptionType,
    strike: f64,
    effective_time: Timestamp,
    expiry_time: Timestamp,
}

/// Selects European or American vanilla contract replacements. Absent fields default to the source values.
///
/// See [`EuropeanOption::replace`] and [`AmericanOption::replace`] for examples.
#[derive(Clone, Copy, Debug, Default)]
pub struct VanillaOptionChanges {
    /// Replaces the call-or-put direction.
    pub option_type: Option<OptionType>,
    /// Replaces the positive strike.
    pub strike: Option<f64>,
    /// Replaces the inclusive effective timestamp.
    pub effective_time: Option<Timestamp>,
    /// Replaces the inclusive expiry timestamp.
    pub expiry_time: Option<Timestamp>,
}

impl EuropeanOption {
    // Batch pricing validates both axes before constructing individual quotes.
    pub(crate) fn at_strike(&self, strike: f64) -> Self {
        Self { strike, ..*self }
    }

    pub(crate) fn at_expiry(&self, expiry_time: Timestamp) -> Self {
        Self {
            expiry_time,
            ..*self
        }
    }

    /// Creates a positive-strike contract between ordered timestamps.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for a non-finite or nonpositive strike,
    /// then for reversed life times.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, EuropeanOption, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let option = EuropeanOption::new(OptionType::Call, 100.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// assert_eq!(option.strike(), 100.0);
    /// # Ok(()) }
    /// ```
    pub fn new(
        option_type: OptionType,
        strike: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
    ) -> Result<Self> {
        finite(strike, true, "strike")?;
        if expiry_time < effective_time {
            return Err(Error::InvalidInput("expiry precedes effective date".into()));
        }
        Ok(Self {
            option_type,
            strike,
            effective_time,
            expiry_time,
        })
    }

    /// Returns a validated copy with the supplied contract terms.
    ///
    /// # Errors
    ///
    /// Reuses [`Self::new`] validation for the resulting contract.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, EuropeanOption, VanillaOptionChanges, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let option = EuropeanOption::new(OptionType::Call, 100.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// let changed = option.replace(VanillaOptionChanges {
    ///     strike: Some(105.0), ..Default::default()
    /// })?;
    /// assert_eq!(changed.strike(), 105.0);
    /// assert_eq!(option.strike(), 100.0);
    /// # Ok(()) }
    /// ```
    pub fn replace(&self, changes: VanillaOptionChanges) -> Result<Self> {
        Self::new(
            changes.option_type.unwrap_or(self.option_type),
            changes.strike.unwrap_or(self.strike),
            changes.effective_time.unwrap_or(self.effective_time),
            changes.expiry_time.unwrap_or(self.expiry_time),
        )
    }
    /// Returns the payoff direction; see [`Self::new`].
    pub fn option_type(&self) -> OptionType {
        self.option_type
    }
    /// Returns the positive strike; see [`Self::new`].
    pub fn strike(&self) -> f64 {
        self.strike
    }
    /// Returns the inclusive effective time; see [`Self::new`].
    pub fn effective_time(&self) -> Timestamp {
        self.effective_time
    }
    /// Returns the inclusive expiry timestamp; see [`Self::new`].
    pub fn expiry_time(&self) -> Timestamp {
        self.expiry_time
    }
}

/// Exposes contract times and permitted valuation bounds for numerical analysis and solving.
///
/// Implementations retain their own payoff; engines select supported contract types.
/// See [`DigitalOption::cash_or_nothing`] for an example contract.
pub trait OptionContract {
    /// Returns the inclusive effective time. See [`DigitalOption::effective_time`].
    fn effective_time(&self) -> Timestamp;
    /// Returns the inclusive expiry timestamp. See [`DigitalOption::expiry_time`].
    fn expiry_time(&self) -> Timestamp;

    /// Returns the earliest valuation time, or `None` when pre-effective valuation is valid.
    ///
    /// European vanilla and digital contracts allow earlier valuation. Other built-in contracts
    /// use the default effective time. Custom contracts may
    /// allow earlier valuation by returning `None`; see [`Self::effective_time`].
    fn valuation_start(&self) -> Option<Timestamp> {
        Some(self.effective_time())
    }

    /// Reports whether volatility affects a validated contract's remaining payoff.
    ///
    /// Defaults to `true`. Implementations account for settled history and
    /// volatility-independent cash flows. The implied-volatility solver calls this
    /// after endpoint pricing, preserving life, history and applicability errors;
    /// it checks expiry separately. See [`crate::implied_volatility`] for solving usage.
    fn volatility_affects_price(&self, _context: &PricingContext) -> bool {
        true
    }

    /// Returns the value of exercising immediately, when the contract allows it.
    ///
    /// The implied-volatility solver uses this value to detect an exercise plateau
    /// at the bracket endpoints. See [`crate::implied_volatility`].
    fn immediate_exercise_value(&self, _context: &PricingContext) -> Option<f64> {
        None
    }

    /// Returns the exact slope on a linear segment of the expiry payoff.
    ///
    /// [`crate::numerical_greeks`] checks [`Self::at_spot_discontinuity`] before
    /// using this slope and zero higher derivatives. The default uses price bumps.
    fn linear_expiry_delta(&self, _spot: f64) -> Option<f64> {
        None
    }

    /// Reports whether every Greek is unavailable at a pre-expiry spot discontinuity.
    ///
    /// Defaults to deterministic BSM discontinuities from [`Self::at_spot_discontinuity`]
    /// with zero radius. Current barrier touches retain cash-flow parameter Greeks;
    /// see [`AnalyticBarrierEngine::price`](crate::AnalyticBarrierEngine#method.price).
    /// Expiry Greeks use terminal-payoff rules in [`crate::numerical_greeks`].
    fn all_greeks_unavailable(&self, context: &crate::PricingContext) -> bool {
        context
            .model_parameters()
            .as_bsm()
            .is_ok_and(|model| model.volatility() == 0.0)
            && self.at_spot_discontinuity(context, 0.0)
    }

    /// Reports whether a spot interval crosses a payoff discontinuity or derivative kink.
    ///
    /// Defaults to `false`. Barrier contracts suppress undefined sensitivities at
    /// a current touch and stencils reaching it; see [`AnalyticBarrierEngine::price`](crate::AnalyticBarrierEngine#method.price).
    fn at_spot_discontinuity(&self, _context: &crate::PricingContext, _radius: f64) -> bool {
        false
    }

    /// Reports whether a time stencil preserves the supplied history and payoff regime.
    ///
    /// Defaults to `true`; Asian contracts prevent crossing their averaging start.
    /// See [`AnalyticGeometricAveragePriceEngine::price`](crate::AnalyticGeometricAveragePriceEngine#method.price).
    fn time_stencil_available(
        &self,
        _context: &crate::PricingContext,
        _before: crate::Timestamp,
        _after: crate::Timestamp,
    ) -> bool {
        true
    }

    /// Reports whether two rate scenarios stay on the same smooth payoff branch.
    ///
    /// The numerical Greek estimator calls this when a deterministic BSM
    /// interval follows valuation. Check only events within that interval.
    /// The default allows both scenarios.
    ///
    /// # Errors
    ///
    /// Implementations may propagate errors from evaluating the scenario curves.
    fn rate_stencil_available(
        &self,
        _low: &PricingContext,
        _high: &PricingContext,
    ) -> Result<bool> {
        Ok(true)
    }
}

impl OptionContract for EuropeanOption {
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn valuation_start(&self) -> Option<Timestamp> {
        None
    }
    fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
        self.option_type().expiry_delta(spot, self.strike())
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        (context.valuation_time() == self.expiry_time()
            && context.spot_price() - radius <= self.strike()
            && self.strike() <= context.spot_price() + radius)
            || context.deterministic_crosses(self.expiry_time(), self.strike(), radius)
    }

    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        crate::engines::deterministic::time_stencil_preserves_payoff(self, context, before, after)
    }

    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        let expiry = self.expiry_time();
        if !crate::engines::deterministic::enabled_until(low, expiry)? {
            return Ok(true);
        }
        let side = |context: &PricingContext| -> Result<_> {
            let carry = context.forward_carry(expiry)?;
            Ok(context.forward_spot_cmp(expiry, context.spot_price(), self.strike(), carry))
        };
        let low = side(low)?;
        Ok(matches!(
            low,
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Greater)
        ) && low == side(high)?)
    }
}

/// Owns a validated European cash-or-nothing or asset-or-nothing contract.
///
/// Both pay only strictly in the money; equality at expiry pays zero.
/// Fixed terminal settlement permits valuation before the effective timestamp,
/// subject to market coverage; see [`OptionContract::valuation_start`].
/// See [`Self::cash_or_nothing`] and [`Self::asset_or_nothing`] for examples.
#[derive(Clone, Debug, PartialEq)]
pub struct DigitalOption {
    terms: EuropeanOption,
    payout: Option<f64>,
}

/// Selects digital contract replacements. Absent fields default to the source values.
///
/// See [`DigitalOption::replace`] for an example.
#[derive(Clone, Copy, Debug, Default)]
pub struct DigitalOptionChanges {
    /// Replaces the call-or-put direction.
    pub option_type: Option<OptionType>,
    /// Replaces the positive strike.
    pub strike: Option<f64>,
    /// Replaces the positive cash payout; unsupported for asset settlement.
    pub payout: Option<f64>,
    /// Replaces the inclusive effective time.
    pub effective_time: Option<Timestamp>,
    /// Replaces the inclusive expiry timestamp.
    pub expiry_time: Option<Timestamp>,
}

impl DigitalOption {
    /// Creates a European contract paying fixed cash strictly in the money.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for nonpositive or non-finite payout,
    /// invalid strike, or reversed times, checked in that order.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, DigitalOption, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let option = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// assert_eq!(option.payout(), Some(10.0));
    /// assert_eq!(option.option_type(), OptionType::Call);
    /// assert_eq!(option.strike(), 100.0);
    /// assert_eq!(option.effective_time(), Date::new(2025, 1, 1)?.start_of_day());
    /// assert_eq!(option.expiry_time(), Date::new(2026, 1, 1)?.start_of_day());
    /// # Ok(()) }
    /// ```
    pub fn cash_or_nothing(
        option_type: OptionType,
        strike: f64,
        payout: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
    ) -> Result<Self> {
        finite(payout, true, "payout")?;
        Ok(Self {
            terms: EuropeanOption::new(option_type, strike, effective_time, expiry_time)?,
            payout: Some(payout),
        })
    }

    /// Creates a European contract paying the terminal asset strictly in the money.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for nonpositive or non-finite strike,
    /// then for reversed times.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, DigitalOption, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let option = DigitalOption::asset_or_nothing(OptionType::Put, 100.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// assert_eq!(option.payout(), None);
    /// # Ok(()) }
    /// ```
    pub fn asset_or_nothing(
        option_type: OptionType,
        strike: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
    ) -> Result<Self> {
        Ok(Self {
            terms: EuropeanOption::new(option_type, strike, effective_time, expiry_time)?,
            payout: None,
        })
    }

    /// Returns an owned replacement of the same settlement kind.
    ///
    /// # Errors
    ///
    /// Reuses constructor validation. Setting cash payout on an asset contract returns
    /// [`Error::UnsupportedOperation`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, DigitalOption, DigitalOptionChanges, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let original = DigitalOption::cash_or_nothing(OptionType::Call, 100.0, 10.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// let updated = original.replace(DigitalOptionChanges {
    ///     payout: Some(7.0), ..Default::default()
    /// })?;
    /// assert_eq!(original.payout(), Some(10.0));
    /// assert_eq!(updated.payout(), Some(7.0));
    /// # Ok(()) }
    /// ```
    pub fn replace(&self, changes: DigitalOptionChanges) -> Result<Self> {
        let direction = changes.option_type.unwrap_or(self.option_type());
        let strike = changes.strike.unwrap_or(self.strike());
        let start = changes.effective_time.unwrap_or(self.effective_time());
        let end = changes.expiry_time.unwrap_or(self.expiry_time());
        if let Some(payout) = self.payout {
            Self::cash_or_nothing(
                direction,
                strike,
                changes.payout.unwrap_or(payout),
                start,
                end,
            )
        } else if changes.payout.is_some() {
            Err(Error::UnsupportedOperation(
                "asset settlement has no cash payout".into(),
            ))
        } else {
            Self::asset_or_nothing(direction, strike, start, end)
        }
    }

    /// Returns the direction. See [`Self::cash_or_nothing`] for an example.
    pub fn option_type(&self) -> OptionType {
        self.terms.option_type()
    }
    /// Returns the strike. See [`Self::cash_or_nothing`] for an example.
    pub fn strike(&self) -> f64 {
        self.terms.strike()
    }
    /// Returns the effective time. See [`Self::cash_or_nothing`] for an example.
    pub fn effective_time(&self) -> Timestamp {
        self.terms.effective_time()
    }
    /// Returns the expiry time. See [`Self::cash_or_nothing`] for an example.
    pub fn expiry_time(&self) -> Timestamp {
        self.terms.expiry_time()
    }
    /// Returns fixed cash, or `None` for asset settlement. See [`Self::asset_or_nothing`].
    pub fn payout(&self) -> Option<f64> {
        self.payout
    }
}

impl OptionContract for DigitalOption {
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn valuation_start(&self) -> Option<Timestamp> {
        None
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        self.terms.at_spot_discontinuity(context, radius)
    }

    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        self.terms.time_stencil_available(context, before, after)
    }

    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        self.terms.rate_stencil_available(low, high)
    }
}

/// Owns vanilla terms exercisable at any time during the inclusive contract life.
///
/// Expiry occurs at the supplied timestamp. See [`Self::new`] for an example.
#[derive(Clone, Debug, PartialEq)]
pub struct AmericanOption {
    terms: EuropeanOption,
}

impl AmericanOption {
    pub(crate) fn at_strike(&self, strike: f64) -> Self {
        Self {
            terms: self.terms.at_strike(strike),
        }
    }

    pub(crate) fn at_expiry(&self, expiry: Timestamp) -> Self {
        Self {
            terms: self.terms.at_expiry(expiry),
        }
    }

    pub(crate) fn vanilla(&self) -> &EuropeanOption {
        &self.terms
    }

    /// Creates an American vanilla contract with ordered, inclusive exercise times.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for nonpositive or non-finite strike,
    /// then for reversed times.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{AmericanOption, Date, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let option = AmericanOption::new(OptionType::Put, 100.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// assert_eq!(option.option_type(), OptionType::Put);
    /// assert_eq!(option.strike(), 100.0);
    /// assert_eq!(option.effective_time(), Date::new(2025, 1, 1)?.start_of_day());
    /// assert_eq!(option.expiry_time(), Date::new(2026, 1, 1)?.start_of_day());
    /// # Ok(()) }
    /// ```
    pub fn new(
        option_type: OptionType,
        strike: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
    ) -> Result<Self> {
        Ok(Self {
            terms: EuropeanOption::new(option_type, strike, effective_time, expiry_time)?,
        })
    }

    /// Returns a validated owned replacement.
    ///
    /// # Errors
    ///
    /// Reuses [`Self::new`] validation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{AmericanOption, VanillaOptionChanges, Date, OptionType};
    /// # fn main() -> kiyosi::Result<()> {
    /// let original = AmericanOption::new(OptionType::Put, 100.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day())?;
    /// let updated = original.replace(VanillaOptionChanges {
    ///     strike: Some(105.0), ..Default::default()
    /// })?;
    /// assert_eq!(updated.strike(), 105.0);
    /// assert_eq!(original.strike(), 100.0);
    /// # Ok(()) }
    /// ```
    pub fn replace(&self, changes: VanillaOptionChanges) -> Result<Self> {
        Ok(Self {
            terms: self.terms.replace(changes)?,
        })
    }
    /// Returns the direction. See [`Self::new`] for an example.
    pub fn option_type(&self) -> OptionType {
        self.terms.option_type()
    }
    /// Returns the strike. See [`Self::new`] for an example.
    pub fn strike(&self) -> f64 {
        self.terms.strike()
    }
    /// Returns the first exercise time. See [`Self::new`] for an example.
    pub fn effective_time(&self) -> Timestamp {
        self.terms.effective_time()
    }
    /// Returns the last exercise time. See [`Self::new`] for an example.
    pub fn expiry_time(&self) -> Timestamp {
        self.terms.expiry_time()
    }
}

impl OptionContract for AmericanOption {
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn immediate_exercise_value(&self, context: &PricingContext) -> Option<f64> {
        let spot = context.spot_price();
        let strike = self.strike();
        Some(match self.option_type() {
            OptionType::Call => (spot - strike).max(0.0),
            OptionType::Put => (strike - spot).max(0.0),
        })
    }
    fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
        self.option_type().expiry_delta(spot, self.strike())
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        let end = self.expiry_time();
        if context.valuation_time() == end {
            return self.terms.at_spot_discontinuity(context, radius);
        }
        matches!(context.deterministic_until(end), Ok(time) if time == end)
            && crate::engines::deterministic::american_exercise_discontinuity(self, context, radius)
                .unwrap_or(false)
    }

    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        crate::engines::deterministic::time_stencil_preserves_payoff(self, context, before, after)
    }

    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        crate::engines::deterministic::american_stencil_preserves_exercise(self, low, high)
    }
}
