use super::monitoring::Monitoring;
use crate::{
    Error, EuropeanOption, ObservationSchedule, OptionType, PricingContext, Result,
    SettlementTiming, Timestamp, TradingCalendar, instruments::OptionContract,
};

/// Direction and activation behavior; see [`BarrierOption::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarrierType {
    /// Activates at or above the barrier.
    UpAndIn,
    /// Terminates at or above the barrier.
    UpAndOut,
    /// Activates at or below the barrier.
    DownAndIn,
    /// Terminates at or below the barrier.
    DownAndOut,
}
impl BarrierType {
    pub(crate) fn is_up(self) -> bool {
        matches!(self, Self::UpAndIn | Self::UpAndOut)
    }
    pub(crate) fn is_knock_in(self) -> bool {
        matches!(self, Self::UpAndIn | Self::DownAndIn)
    }
}

/// Monitoring frequency; see [`BarrierOption::new`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ObservationMode {
    /// Observes throughout the inclusive contract life (the default).
    #[default]
    Continuous,
    /// Observes only at the supplied timestamps.
    Scheduled,
}

/// Caller-supplied observations strictly before valuation; see [`BarrierOption::replace`].
///
/// Bookkeeping supplies the state applicable to each requested valuation. The engine
/// handles an observation exactly at valuation using current spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarrierTouchState {
    /// No earlier observation touched the barrier.
    Untouched,
    /// An earlier observation touched the barrier; any at-hit payment is already paid.
    Touched,
}

/// Cash rebate payment timing; see [`BarrierOption::new`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RebateTiming {
    /// Pays at the first hit; invalid for knock-ins even with zero rebate.
    AtHit,
    /// Pays at expiry (the default).
    #[default]
    AtExpiry,
}

/// Input terms, validated by [`BarrierOption::new`]. See its example.
#[derive(Clone, Debug, PartialEq)]
pub struct BarrierOptionTerms {
    /// Overrides the schedule calendar, or defaults to weekdays for continuous monitoring.
    pub calendar: Option<TradingCalendar>,
    /// Call-or-put payoff direction.
    pub option_type: OptionType,
    /// Positive finite strike.
    pub strike: f64,
    /// Inclusive effective time.
    pub effective_time: Timestamp,
    /// Inclusive expiry timestamp.
    pub expiry_time: Timestamp,
    /// Positive finite trigger level; equality touches.
    pub barrier_level: f64,
    /// Trigger direction and activation behavior.
    pub barrier_type: BarrierType,
    /// Nonnegative finite cash rebate, default zero.
    pub rebate: f64,
    /// Rebate payment timing, default expiry.
    pub rebate_timing: RebateTiming,
    /// Supplies a nonempty observation schedule, or `None` for continuous monitoring.
    pub observation_schedule: Option<ObservationSchedule>,
    /// Prior observations; `None` means unknown, not untouched.
    pub touch_state: Option<BarrierTouchState>,
}
impl BarrierOptionTerms {
    /// Supplies the default zero cash rebate; see [`Self::new`].
    pub const DEFAULT_REBATE: f64 = 0.0;

    /// Supplies zero rebate, expiry payment, continuous monitoring and unknown history.
    ///
    /// Does not validate inputs; see [`BarrierOption::new`] for validation and an example.
    pub fn new(
        option_type: OptionType,
        strike: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
        barrier_level: f64,
        barrier_type: BarrierType,
    ) -> Self {
        Self {
            calendar: None,
            option_type,
            strike,
            effective_time,
            expiry_time,
            barrier_level,
            barrier_type,
            rebate: Self::DEFAULT_REBATE,
            rebate_timing: RebateTiming::default(),
            observation_schedule: None,
            touch_state: None,
        }
    }
}

/// Owns validated single-barrier vanilla terms and strictly prior history.
///
/// Supports concurrent reads and pricing. Replacement returns a separate contract.
/// See [`Self::new`] and [`Self::replace`] for examples.
#[derive(Clone, Debug, PartialEq)]
pub struct BarrierOption {
    vanilla: EuropeanOption,
    pub(crate) monitoring: Monitoring,
    rebate: f64,
    rebate_timing: RebateTiming,
}
impl BarrierOption {
    /// Borrows the contract's observation calendar; see [`Self::replace`].
    pub fn calendar(&self) -> &TradingCalendar {
        self.monitoring.calendar()
    }

    /// Creates an owning contract after validating monitoring and payoff terms.
    ///
    /// Trading-day compatibility is checked on construction; history relative to valuation is checked during pricing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for invalid level or rebate, reversed
    /// life, incompatible or invalid fixing times, invalid strike, or an at-hit
    /// knock-in rebate. Diagnostic order is unspecified when several inputs are invalid.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom calendar predicate when checking a calendar override.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{BarrierOption, BarrierOptionTerms, BarrierType, Date,
    ///              ObservationSchedule, OptionType, TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let expiry = Date::new(2026, 1, 1)?.start_of_day();
    /// let calendar = TradingCalendar::all_days();
    /// let mut terms = BarrierOptionTerms::new(OptionType::Call, 100.0,
    ///     start, expiry, 120.0, BarrierType::UpAndOut);
    /// terms.observation_schedule = Some(ObservationSchedule::new(
    ///     vec![expiry], start, expiry, &calendar,
    /// )?);
    /// let option = BarrierOption::new(terms)?;
    /// assert_eq!(option.calendar(), &calendar);
    /// assert_eq!(option.observation_schedule().map(ObservationSchedule::times),
    ///     Some([expiry].as_slice()));
    /// assert_eq!(option.barrier_level(), 120.0);
    /// assert_eq!(option.touch_state(), None);
    /// # Ok(()) }
    /// ```
    pub fn new(terms: BarrierOptionTerms) -> Result<Self> {
        Self::new_with_observation_times(terms, None)
    }

    pub(crate) fn new_with_observation_times(
        terms: BarrierOptionTerms,
        times: Option<Vec<Timestamp>>,
    ) -> Result<Self> {
        let monitoring = Monitoring::new(
            terms.effective_time,
            terms.expiry_time,
            terms.barrier_level,
            terms.barrier_type,
            super::monitoring::MonitoringInput::new(terms.observation_schedule, times),
            terms.touch_state,
            terms.calendar,
        )?;
        let vanilla = EuropeanOption::new(
            terms.option_type,
            terms.strike,
            terms.effective_time,
            terms.expiry_time,
        )?;
        if !terms.rebate.is_finite() || terms.rebate < 0.0 {
            return Err(Error::InvalidInput(
                "rebate must be finite and nonnegative".into(),
            ));
        }
        if terms.barrier_type.is_knock_in() && terms.rebate_timing == RebateTiming::AtHit {
            return Err(Error::InvalidInput(
                "knock-in rebates cannot pay at hit".into(),
            ));
        }
        Ok(Self {
            vanilla,
            monitoring,
            rebate: terms.rebate,
            rebate_timing: terms.rebate_timing,
        })
    }
    /// Returns the call-or-put direction; see [`Self::new`].
    pub fn option_type(&self) -> OptionType {
        self.vanilla.option_type()
    }
    /// Returns the positive strike; see [`Self::new`].
    pub fn strike(&self) -> f64 {
        self.vanilla.strike()
    }
    /// Returns the inclusive effective time; see [`Self::new`].
    pub fn effective_time(&self) -> Timestamp {
        self.vanilla.effective_time()
    }
    /// Returns the inclusive expiry timestamp; see [`Self::new`].
    pub fn expiry_time(&self) -> Timestamp {
        self.vanilla.expiry_time()
    }
    /// Returns the positive trigger level; see [`Self::new`].
    pub fn barrier_level(&self) -> f64 {
        self.monitoring.barrier_level()
    }
    /// Returns direction and activation behavior; see [`Self::new`].
    pub fn barrier_type(&self) -> BarrierType {
        self.monitoring.barrier_type()
    }
    /// Returns the nonnegative rebate; see [`Self::new`].
    pub fn rebate(&self) -> f64 {
        self.rebate
    }
    /// Returns payment timing; see [`Self::new`].
    pub fn rebate_timing(&self) -> RebateTiming {
        self.rebate_timing
    }
    /// Returns monitoring frequency; see [`Self::new`].
    pub(crate) fn observation_mode(&self) -> ObservationMode {
        self.monitoring.observation_mode()
    }
    /// Borrows the scheduled observations, or returns `None` for continuous monitoring.
    ///
    /// See [`Self::new`] for construction.
    pub fn observation_schedule(&self) -> Option<&ObservationSchedule> {
        (!self.monitoring.continuous()).then(|| self.monitoring.observation_schedule())
    }
    /// Borrows scheduled times, or returns `None` for continuous monitoring.
    ///
    /// See [`Self::observation_schedule`] for
    /// calendar-preserving schedule access and [`Self::replace`] for replacement.
    pub(crate) fn observation_times(&self) -> Option<&[Timestamp]> {
        (!self.monitoring.continuous()).then(|| self.monitoring.observation_times())
    }
    /// Returns prior history; see [`Self::replace`].
    pub fn touch_state(&self) -> Option<BarrierTouchState> {
        self.monitoring.touch_state()
    }
    pub(crate) fn vanilla(&self) -> &EuropeanOption {
        &self.vanilla
    }
    pub(crate) fn state(&self, context: &PricingContext) -> Result<(bool, bool, bool)> {
        self.monitoring.state(context, None)
    }
    pub(crate) fn expiry_delta(&self, spot: f64, upper: Option<f64>) -> Option<f64> {
        let (_, touched, _) = self
            .monitoring
            .state_at(self.expiry_time(), spot, upper)
            .ok()?;
        if touched == self.barrier_type().is_knock_in() {
            self.vanilla.linear_expiry_delta(spot)
        } else {
            Some(0.0)
        }
    }
    pub(crate) fn payoff_requires_touch(&self) -> bool {
        self.monitoring
            .payoff_requires_touch(self.option_type(), self.strike())
    }
    pub(crate) fn touch_timing_for_greeks(&self) -> SettlementTiming {
        if self.rebate() > 0.0 && self.rebate_timing() == RebateTiming::AtHit {
            SettlementTiming::AtHit
        } else {
            SettlementTiming::AtExpiry
        }
    }

    pub(crate) fn rate_stencil_preserves_payoff(
        &self,
        upper: Option<f64>,
        payoff_requires_touch: bool,
        low: &PricingContext,
        high: &PricingContext,
    ) -> Result<bool> {
        let touched = if payoff_requires_touch && self.rebate() == 0.0 {
            true
        } else {
            let Some(touched) = crate::engines::deterministic::common_rate_touch(
                &self.monitoring,
                upper,
                self.touch_timing_for_greeks(),
                low,
                high,
            )?
            else {
                return Ok(false);
            };
            touched
        };
        Ok(touched != self.barrier_type().is_knock_in()
            || self.vanilla.rate_stencil_available(low, high)?)
    }

    fn zero_expiry_only_payoff(&self, from: Timestamp) -> bool {
        self.monitoring.only_expiry_fixing_remains(from)
            && self.impossible_expiry_knock_in(self.expiry_time())
    }

    pub(crate) fn impossible_expiry_knock_in(&self, valuation: Timestamp) -> bool {
        self.rebate() == 0.0
            && self.monitoring.expiry_knock_in_payoff_is_impossible(
                valuation,
                self.option_type(),
                self.strike(),
            )
    }
}

impl OptionContract for BarrierOption {
    fn volatility_affects_price(&self, context: &PricingContext) -> bool {
        let Ok((_, touched, finished)) = self.state(context) else {
            return false;
        };
        let knock_in = self.barrier_type().is_knock_in();
        !(touched && !knock_in
            || !touched && finished && knock_in
            || !touched && self.impossible_expiry_knock_in(context.valuation_time())
            || !knock_in && self.payoff_requires_touch() && self.rebate() == 0.0)
    }
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
        self.expiry_delta(spot, None)
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        if self.zero_expiry_only_payoff(context.valuation_time())
            || context.valuation_time() == self.expiry_time()
                && self.impossible_expiry_knock_in(context.valuation_time())
        {
            return false;
        }
        self.monitoring.payoff_discontinuity(
            context,
            radius,
            None,
            self.rebate() == 0.0 && self.payoff_requires_touch(),
            || {
                self.monitoring.spot_discontinuity(
                    context,
                    radius,
                    None,
                    self.touch_timing_for_greeks(),
                    (self.rebate() == 0.0).then_some((self.option_type(), self.strike())),
                )
            },
            || self.vanilla.at_spot_discontinuity(context, radius),
        )
    }
    fn all_greeks_unavailable(&self, context: &PricingContext) -> bool {
        if self.zero_expiry_only_payoff(context.valuation_time()) {
            return false;
        }
        self.monitoring.payoff_discontinuity(
            context,
            0.0,
            None,
            self.rebate() == 0.0 && self.payoff_requires_touch(),
            || {
                self.monitoring.all_greeks_unavailable(
                    context,
                    None,
                    self.touch_timing_for_greeks(),
                )
            },
            || self.vanilla.all_greeks_unavailable(context),
        )
    }
    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        self.zero_expiry_only_payoff(before)
            || self.monitoring.time_stencil_preserves_payoff(
                context,
                [before, after],
                None,
                self.touch_timing_for_greeks(),
                self.payoff_requires_touch() && self.rebate() == 0.0,
                Some(&self.vanilla),
            )
    }
    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        if self.zero_expiry_only_payoff(low.valuation_time()) {
            return Ok(true);
        }
        self.rate_stencil_preserves_payoff(None, self.payoff_requires_touch(), low, high)
    }
}

/// Selects replacements for [`BarrierOption::replace`]. Absent fields default to the source values.
///
/// For nullable fields, `Some(None)` clears the value.
#[derive(Clone, Debug, Default)]
pub struct BarrierOptionChanges {
    /// Replaces the owned observation calendar; see [`BarrierOption::replace`].
    pub calendar: Option<TradingCalendar>,
    /// Replaces [`option_type`](BarrierOptionTerms::option_type).
    pub option_type: Option<OptionType>,
    /// Replaces [`strike`](BarrierOptionTerms::strike).
    pub strike: Option<f64>,
    /// Replaces [`effective_time`](BarrierOptionTerms::effective_time).
    pub effective_time: Option<Timestamp>,
    /// Replaces [`expiry_time`](BarrierOptionTerms::expiry_time).
    pub expiry_time: Option<Timestamp>,
    /// Replaces [`barrier_level`](BarrierOptionTerms::barrier_level).
    pub barrier_level: Option<f64>,
    /// Replaces [`barrier_type`](BarrierOptionTerms::barrier_type).
    pub barrier_type: Option<BarrierType>,
    /// Replaces [`rebate`](BarrierOptionTerms::rebate).
    pub rebate: Option<f64>,
    /// Replaces [`rebate_timing`](BarrierOptionTerms::rebate_timing).
    pub rebate_timing: Option<RebateTiming>,
    /// Replaces or clears [`observation_schedule`](BarrierOptionTerms::observation_schedule).
    pub observation_schedule: Option<Option<ObservationSchedule>>,
    /// Replaces [`touch_state`](BarrierOptionTerms::touch_state).
    pub touch_state: Option<Option<BarrierTouchState>>,
}

impl BarrierOption {
    /// Returns a validated copy with the supplied terms applied.
    ///
    /// Calendar compatibility is validated here; valuation-relative history checks occur at pricing time.
    /// Set `observation_schedule` to `Some(None)` for continuous monitoring.
    /// A supplied schedule provides its calendar unless `calendar` overrides it.
    /// Clearing or omitting the schedule preserves the calendar unless explicitly overridden.
    /// See [`BarrierOption::new`] for construction examples.
    ///
    /// # Errors
    ///
    /// Reuses constructor validation for the resulting contract.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom calendar predicate when checking a calendar override.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::*;
    /// # fn main() -> Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let original = BarrierOption::new(BarrierOptionTerms::new(OptionType::Call,
    ///     100.0, start, Date::new(2026, 1, 1)?.start_of_day(),
    ///     120.0, BarrierType::UpAndOut))?.replace(BarrierOptionChanges { touch_state: Some(Some(BarrierTouchState::Untouched)), ..Default::default() })?;
    /// let changed = original.replace(BarrierOptionChanges {
    ///     strike: Some(105.0), ..Default::default()
    /// })?;
    /// assert_eq!(changed.strike(), 105.0);
    /// assert_eq!(changed.touch_state(), original.touch_state());
    /// assert_eq!(original.strike(), 100.0);
    /// # Ok(()) }
    /// ```
    pub fn replace(&self, changes: BarrierOptionChanges) -> Result<Self> {
        self.replace_with_observation_times(changes, None)
    }

    pub(crate) fn replace_with_observation_times(
        &self,
        changes: BarrierOptionChanges,
        times: Option<Vec<Timestamp>>,
    ) -> Result<Self> {
        let (observation_schedule, calendar) = super::monitoring::replace_schedule(
            self.observation_schedule(),
            self.calendar(),
            changes.observation_schedule,
            changes.calendar,
            times.is_some(),
        );
        let updated = Self::new_with_observation_times(
            BarrierOptionTerms {
                calendar,
                option_type: changes.option_type.unwrap_or(self.option_type()),
                strike: changes.strike.unwrap_or(self.strike()),
                effective_time: changes.effective_time.unwrap_or(self.effective_time()),
                expiry_time: changes.expiry_time.unwrap_or(self.expiry_time()),
                barrier_level: changes.barrier_level.unwrap_or(self.barrier_level()),
                barrier_type: changes.barrier_type.unwrap_or(self.barrier_type()),
                rebate: changes.rebate.unwrap_or(self.rebate()),
                rebate_timing: changes.rebate_timing.unwrap_or(self.rebate_timing()),
                observation_schedule,
                touch_state: changes.touch_state.unwrap_or(self.touch_state()),
            },
            times,
        )?;

        Ok(updated)
    }
}
