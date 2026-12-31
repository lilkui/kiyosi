use crate::{
    BarrierOption, BarrierOptionTerms, BarrierTouchState, BarrierType, EuropeanOption,
    ObservationMode, ObservationSchedule, OptionType, PricingContext, RebateTiming, Result,
    Timestamp, TradingCalendar, instruments::OptionContract,
};

/// Activation by either boundary; see [`DoubleBarrierOption::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleBarrierType {
    /// Activates the vanilla payoff on the first touch.
    KnockIn,
    /// Terminates the vanilla payoff on the first touch.
    KnockOut,
}

/// Input terms validated by [`DoubleBarrierOption::new`]; see its example.
#[derive(Clone, Debug, PartialEq)]
pub struct DoubleBarrierOptionTerms {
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
    /// Positive finite lower boundary; equality touches.
    pub lower_barrier: f64,
    /// Finite upper boundary, strictly above the lower boundary.
    pub upper_barrier: f64,
    /// Trigger direction and activation behavior.
    pub barrier_type: DoubleBarrierType,
    /// Nonnegative finite cash rebate, default zero.
    pub rebate: f64,
    /// Rebate payment timing, default expiry.
    pub rebate_timing: RebateTiming,
    /// Supplies a nonempty observation schedule, or `None` for continuous monitoring.
    pub observation_schedule: Option<ObservationSchedule>,
    /// Prior observations; `None` means unknown, not untouched.
    pub touch_state: Option<BarrierTouchState>,
}
impl DoubleBarrierOptionTerms {
    /// Supplies the shared single-barrier defaults without validation.
    ///
    /// See [`DoubleBarrierOption::new`] for validation and an example.
    pub fn new(
        option_type: OptionType,
        strike: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
        lower_barrier: f64,
        upper_barrier: f64,
        barrier_type: DoubleBarrierType,
    ) -> Self {
        Self {
            calendar: None,
            option_type,
            strike,
            effective_time,
            expiry_time,
            lower_barrier,
            upper_barrier,
            barrier_type,
            rebate: BarrierOptionTerms::DEFAULT_REBATE,
            rebate_timing: RebateTiming::default(),
            observation_schedule: None,
            touch_state: None,
        }
    }
}

/// Owns two ordered boundaries sharing monitoring and strictly prior history.
///
/// Shared pricing and replacement are safe under the crate concurrency contract.
/// See [`Self::new`] and [`Self::replace`] for examples.
#[derive(Clone, Debug, PartialEq)]
pub struct DoubleBarrierOption {
    pub(crate) lower: BarrierOption,
    upper: f64,
}
impl DoubleBarrierOption {
    /// Borrows the contract's observation calendar; see [`Self::replace`].
    pub fn calendar(&self) -> &TradingCalendar {
        self.lower.calendar()
    }

    /// Validates boundaries, life, schedule, strike and rebate before returning an owner.
    ///
    /// Calendar compatibility is checked on construction; history relative to valuation is checked during pricing.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::InvalidInput`] unless finite `0 < lower < upper`,
    /// then reuses [`BarrierOption::new`] categories and validation order.
    /// At-hit knock-in rebates are invalid even when zero.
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
    /// let option = DoubleBarrierOption::new(DoubleBarrierOptionTerms::new(OptionType::Call,
    ///     100.0, Date::new(2025, 1, 1)?.start_of_day(), Date::new(2026, 1, 1)?.start_of_day(), 80.0, 120.0,
    ///     DoubleBarrierType::KnockOut))?;
    /// assert_eq!(option.upper_barrier(), 120.0);
    /// assert_eq!(option.touch_state(), None);
    /// let wider = option.replace(DoubleBarrierOptionChanges {
    ///     upper_barrier: Some(130.0), ..Default::default()
    /// })?;
    /// assert_eq!(wider.upper_barrier(), 130.0);
    /// # Ok(()) }
    /// ```
    pub fn new(terms: DoubleBarrierOptionTerms) -> Result<Self> {
        Self::new_with_observation_times(terms, None)
    }

    pub(crate) fn new_with_observation_times(
        terms: DoubleBarrierOptionTerms,
        times: Option<Vec<Timestamp>>,
    ) -> Result<Self> {
        super::monitoring::validate_upper(terms.lower_barrier, terms.upper_barrier)?;
        let mut lower = BarrierOptionTerms::new(
            terms.option_type,
            terms.strike,
            terms.effective_time,
            terms.expiry_time,
            terms.lower_barrier,
            if terms.barrier_type == DoubleBarrierType::KnockIn {
                BarrierType::DownAndIn
            } else {
                BarrierType::DownAndOut
            },
        );
        lower.calendar = terms.calendar;
        lower.rebate = terms.rebate;
        lower.rebate_timing = terms.rebate_timing;
        lower.observation_schedule = terms.observation_schedule;
        lower.touch_state = terms.touch_state;
        Ok(Self {
            lower: BarrierOption::new_with_observation_times(lower, times)?,
            upper: terms.upper_barrier,
        })
    }
    /// Returns the payoff direction; see [`Self::new`].
    pub fn option_type(&self) -> OptionType {
        self.lower.option_type()
    }
    /// Returns the positive strike; see [`Self::new`].
    pub fn strike(&self) -> f64 {
        self.lower.strike()
    }
    /// Returns the inclusive effective time; see [`Self::new`].
    pub fn effective_time(&self) -> Timestamp {
        self.lower.effective_time()
    }
    /// Returns the inclusive expiry timestamp; see [`Self::new`].
    pub fn expiry_time(&self) -> Timestamp {
        self.lower.expiry_time()
    }
    /// Returns the positive lower boundary; see [`Self::new`].
    pub fn lower_barrier(&self) -> f64 {
        self.lower.barrier_level()
    }
    /// Returns the upper boundary; see [`Self::new`].
    pub fn upper_barrier(&self) -> f64 {
        self.upper
    }
    /// Returns activation behavior; see [`Self::new`].
    pub fn barrier_type(&self) -> DoubleBarrierType {
        if self.knock_in() {
            DoubleBarrierType::KnockIn
        } else {
            DoubleBarrierType::KnockOut
        }
    }
    /// Returns the nonnegative rebate; see [`Self::new`].
    pub fn rebate(&self) -> f64 {
        self.lower.rebate()
    }
    /// Returns rebate payment timing; see [`Self::new`].
    pub fn rebate_timing(&self) -> RebateTiming {
        self.lower.rebate_timing()
    }
    /// Returns monitoring frequency; see [`Self::new`].
    pub(crate) fn observation_mode(&self) -> ObservationMode {
        self.lower.observation_mode()
    }
    /// Borrows the scheduled observations, or returns `None` for continuous monitoring.
    ///
    /// See [`Self::new`] for construction.
    pub fn observation_schedule(&self) -> Option<&ObservationSchedule> {
        self.lower.observation_schedule()
    }
    /// Borrows scheduled times, or returns `None` for continuous monitoring.
    ///
    /// See [`Self::observation_schedule`] for access to the schedule with its calendar.
    pub(crate) fn observation_times(&self) -> Option<&[Timestamp]> {
        self.lower.observation_times()
    }
    /// Returns strictly prior history; see [`Self::new`].
    pub fn touch_state(&self) -> Option<BarrierTouchState> {
        self.lower.touch_state()
    }

    pub(crate) fn knock_in(&self) -> bool {
        self.lower.barrier_type().is_knock_in()
    }
    pub(crate) fn vanilla(&self) -> &EuropeanOption {
        self.lower.vanilla()
    }
    pub(crate) fn state(&self, context: &PricingContext) -> Result<(bool, bool, bool)> {
        self.lower.monitoring.state(context, Some(self.upper))
    }
    pub(crate) fn payoff_requires_touch(&self) -> bool {
        (self.observation_mode() == ObservationMode::Continuous
            || self.observation_times().and_then(|times| times.last()) == Some(&self.expiry_time()))
            && match self.option_type() {
                OptionType::Call => self.strike() >= self.upper,
                OptionType::Put => self.strike() <= self.lower_barrier(),
            }
    }
}
impl OptionContract for DoubleBarrierOption {
    fn volatility_affects_price(&self, context: &PricingContext) -> bool {
        let Ok((_, touched, finished)) = self.state(context) else {
            return false;
        };
        !(touched && !self.knock_in()
            || !touched && finished && self.knock_in()
            || !self.knock_in() && self.payoff_requires_touch() && self.rebate() == 0.0)
    }
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
        self.lower.expiry_delta(spot, Some(self.upper))
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        let monitoring = &self.lower.monitoring;
        let upper = Some(self.upper);
        monitoring.payoff_discontinuity(
            context,
            radius,
            upper,
            self.rebate() == 0.0 && self.payoff_requires_touch(),
            || {
                monitoring.spot_discontinuity(
                    context,
                    radius,
                    upper,
                    self.lower.touch_timing_for_greeks(),
                    (self.rebate() == 0.0).then_some((self.option_type(), self.strike())),
                )
            },
            || self.vanilla().at_spot_discontinuity(context, radius),
        )
    }
    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        self.lower.monitoring.time_stencil_preserves_payoff(
            context,
            [before, after],
            Some(self.upper),
            self.lower.touch_timing_for_greeks(),
            self.payoff_requires_touch() && self.lower.rebate() == 0.0,
            Some(self.vanilla()),
        )
    }
    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        self.lower.rate_stencil_preserves_payoff(
            Some(self.upper),
            self.payoff_requires_touch(),
            low,
            high,
        )
    }
    fn all_greeks_unavailable(&self, context: &PricingContext) -> bool {
        let monitoring = &self.lower.monitoring;
        let upper = Some(self.upper);
        monitoring.payoff_discontinuity(
            context,
            0.0,
            upper,
            self.rebate() == 0.0 && self.payoff_requires_touch(),
            || {
                monitoring.all_greeks_unavailable(
                    context,
                    upper,
                    self.lower.touch_timing_for_greeks(),
                )
            },
            || self.vanilla().all_greeks_unavailable(context),
        )
    }
}

/// Selects replacements for [`DoubleBarrierOption::replace`]. Absent fields default to the source values.
/// See [`DoubleBarrierOption::new`] for a barrier replacement example.
///
/// For nullable fields, `Some(None)` clears the value.
#[derive(Clone, Debug, Default)]
pub struct DoubleBarrierOptionChanges {
    /// Replaces the owned observation calendar; see [`DoubleBarrierOption::replace`].
    pub calendar: Option<TradingCalendar>,
    /// Replaces [`option_type`](DoubleBarrierOptionTerms::option_type).
    pub option_type: Option<OptionType>,
    /// Replaces [`strike`](DoubleBarrierOptionTerms::strike).
    pub strike: Option<f64>,
    /// Replaces [`effective_time`](DoubleBarrierOptionTerms::effective_time).
    pub effective_time: Option<Timestamp>,
    /// Replaces [`expiry_time`](DoubleBarrierOptionTerms::expiry_time).
    pub expiry_time: Option<Timestamp>,
    /// Replaces [`lower_barrier`](DoubleBarrierOptionTerms::lower_barrier).
    pub lower_barrier: Option<f64>,
    /// Replaces [`upper_barrier`](DoubleBarrierOptionTerms::upper_barrier).
    pub upper_barrier: Option<f64>,
    /// Replaces [`barrier_type`](DoubleBarrierOptionTerms::barrier_type).
    pub barrier_type: Option<DoubleBarrierType>,
    /// Replaces [`rebate`](DoubleBarrierOptionTerms::rebate).
    pub rebate: Option<f64>,
    /// Replaces [`rebate_timing`](DoubleBarrierOptionTerms::rebate_timing).
    pub rebate_timing: Option<RebateTiming>,
    /// Replaces or clears [`observation_schedule`](DoubleBarrierOptionTerms::observation_schedule).
    pub observation_schedule: Option<Option<ObservationSchedule>>,
    /// Replaces [`touch_state`](DoubleBarrierOptionTerms::touch_state).
    pub touch_state: Option<Option<BarrierTouchState>>,
}

impl DoubleBarrierOption {
    /// Returns a validated copy with the supplied terms applied.
    ///
    /// Calendar compatibility is validated here; valuation-relative history checks occur at pricing time.
    /// Set `observation_schedule` to `Some(None)` for continuous monitoring.
    /// A supplied schedule provides its calendar unless `calendar` overrides it.
    /// Clearing or omitting the schedule preserves the calendar unless explicitly overridden.
    /// See [`DoubleBarrierOption::new`] for construction examples.
    ///
    /// # Errors
    ///
    /// Reuses constructor validation for the resulting contract.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom calendar predicate when checking a calendar override.
    pub fn replace(&self, changes: DoubleBarrierOptionChanges) -> Result<Self> {
        self.replace_with_observation_times(changes, None)
    }

    pub(crate) fn replace_with_observation_times(
        &self,
        changes: DoubleBarrierOptionChanges,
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
            DoubleBarrierOptionTerms {
                calendar,
                option_type: changes.option_type.unwrap_or(self.option_type()),
                strike: changes.strike.unwrap_or(self.strike()),
                effective_time: changes.effective_time.unwrap_or(self.effective_time()),
                expiry_time: changes.expiry_time.unwrap_or(self.expiry_time()),
                lower_barrier: changes.lower_barrier.unwrap_or(self.lower_barrier()),
                upper_barrier: changes.upper_barrier.unwrap_or(self.upper_barrier()),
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
