use std::cmp::Ordering;

use super::monitoring::replace_schedule;
use crate::{
    Error, ObservationSchedule, OptionType, PricingContext, PricingContextChanges, Result,
    TimeOfDay, Timestamp, TradingCalendar, instruments::OptionContract,
};

/// Supplies accumulator terms; see [`Accumulator::new`] for validation and usage.
#[derive(Clone, Debug, PartialEq)]
pub struct AccumulatorTerms {
    /// Overrides the schedule calendar, or defaults to weekdays without a schedule.
    pub calendar: Option<TradingCalendar>,
    /// Accumulation direction: call purchases, put sells; defaults to call.
    pub option_type: OptionType,
    /// Positive finite purchase or sale strike.
    pub strike: f64,
    /// Positive finite level terminating accumulation, inclusive at equality.
    pub knock_out_level: f64,
    /// Nonnegative finite quantity accumulated on each trading date.
    pub daily_quantity: f64,
    /// Nonnegative finite multiplier strictly below strike for calls, above for puts.
    pub acceleration_factor: f64,
    /// Caller-asserted quantity strictly before valuation; `None` means unknown.
    pub accumulated_quantity: Option<f64>,
    /// Records prior knock-out history: `None` is unknown, `Some(false)` is active,
    /// and `Some(true)` is settled with no remaining cash flows. See [`Accumulator::replace`].
    pub knock_out_settled: Option<bool>,
    /// Inclusive effective time for daily observations at the specified observation clock time.
    pub effective_time: Timestamp,
    /// Maturity settlement time.
    pub expiry_time: Timestamp,
    /// Sets the explicit daily observation clock; see [`TimeOfDay::new`].
    pub observation_clock_time: TimeOfDay,
    /// Specifies knock-out observations. `None` uses daily accumulation; an empty schedule disables knock-out.
    pub knock_out_observation_schedule: Option<ObservationSchedule>,
}
impl AccumulatorTerms {
    /// Supplies the accumulator direction; see [`Self::new`].
    pub const DEFAULT_OPTION_TYPE: OptionType = OptionType::Call;

    /// Supplies unknown accrued quantity; see [`Self::new`].
    pub const DEFAULT_ACCUMULATED_QUANTITY: Option<f64> = None;

    /// Supplies unknown knock-out settlement history; see [`Self::new`].
    pub const DEFAULT_KNOCK_OUT_SETTLED: Option<bool> = None;

    /// Creates call terms with unknown history and daily knock-out; see [`Accumulator::new`].
    pub fn new(
        strike: f64,
        knock_out_level: f64,
        daily_quantity: f64,
        acceleration_factor: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
        observation_clock_time: TimeOfDay,
    ) -> Self {
        Self {
            calendar: None,
            option_type: Self::DEFAULT_OPTION_TYPE,
            strike,
            knock_out_level,
            daily_quantity,
            acceleration_factor,
            accumulated_quantity: Self::DEFAULT_ACCUMULATED_QUANTITY,
            knock_out_settled: Self::DEFAULT_KNOCK_OUT_SETTLED,
            effective_time,
            expiry_time,
            observation_clock_time,
            knock_out_observation_schedule: None,
        }
    }
}

/// Owns daily accumulations settled together at knock-out or expiry.
///
/// Calls purchase units and settle as `quantity * (spot - strike)`; puts sell units
/// and settle as `quantity * (strike - spot)`. Acceleration applies strictly below
/// strike for calls, strictly above for puts, and not at equality. Both accumulate
/// at the specified clock on trading dates within the inclusive contract life.
/// Knock-out observes every trading date by default, or only the explicit times. An empty
/// schedule disables knock-out. Calls knock out at or above the barrier,
/// puts at or below it; knock-out adds no units at its own timestamp. Expiry
/// accumulates before settlement only when it is a daily observation and does not knock out.
/// Settlement may fall on a closed date without adding an observation.
///
/// Prices exclude settled cash flows. `knock_out_settled: Some(true)` records
/// an already settled knock-out with zero remaining value.
/// Pricing rejects this state unless a knock-out observation strictly precedes valuation.
/// Accrued quantity is ignored for settled contracts. Caller-supplied quantity
/// is required after any strictly prior accumulation or knock-out observation.
/// Termination history is required after a strictly prior knock-out observation:
/// `None` means unknown, `Some(false)` means active and `Some(true)` means settled.
/// For accrued quantity, `None` means unknown and an explicit zero means no
/// outstanding units. Active contracts reject positive quantity before a strictly
/// prior accumulation observation. No quantity is inferred from elapsed dates.
/// Shared reads and owning replacements support concurrent use; see [`Self::new`].
#[derive(Clone, Debug, PartialEq)]
pub struct Accumulator {
    calendar: TradingCalendar,
    option_type: OptionType,
    strike: f64,
    knock_out_level: f64,
    daily_quantity: f64,
    acceleration_factor: f64,
    accumulated_quantity: Option<f64>,
    knock_out_settled: Option<bool>,
    effective_time: Timestamp,
    expiry_time: Timestamp,
    observation_clock_time: TimeOfDay,
    knock_out_observation_schedule: Option<ObservationSchedule>,
}
pub(crate) struct FixedPurchaseEvent {
    pub time: Timestamp,
    pub before: f64,
    pub at: f64,
}

impl Accumulator {
    /// Creates a validated contract, allowing equal life times and zero quantities.
    ///
    /// Checks explicit knock-out times against the contract life and calendar.
    /// Inherits the supplied schedule's calendar unless the terms override it.
    /// Neither endpoint must appear in the explicit schedule. Strike and barrier
    /// have no ordering constraint.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for invalid strike, invalid level or
    /// quantities, reversed life times, or knock-out times outside life or on closed dates,
    /// checked in that order. Pricing checks valuation-relative history consistency.
    /// Cancellation returns [`Error::Io`] with [`std::io::ErrorKind::Interrupted`].
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom calendar predicate during schedule validation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Accumulator, AccumulatorChanges, AccumulatorTerms, Date, ObservationSchedule,
    ///     OptionType, TimeOfDay, TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let end = Date::new(2025, 2, 3)?.start_of_day();
    /// let clock = TimeOfDay::new(0, 0, 0, 0)?;
    /// let option = Accumulator::new(AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0,
    ///     start, end, clock))?;
    /// let seasoned = option.replace(AccumulatorChanges {
    ///     accumulated_quantity: Some(Some(3.0)), knock_out_settled: Some(Some(false)),
    ///     ..Default::default()
    /// })?;
    /// assert_eq!(seasoned.accumulated_quantity(), Some(3.0));
    /// assert_eq!(option.accumulated_quantity(), None);
    /// let settled = option.replace(kiyosi::AccumulatorChanges {
    ///     knock_out_settled: Some(Some(true)),
    ///     ..Default::default()
    /// })?;
    /// assert_eq!(settled.knock_out_settled(), Some(true));
    /// let mut terms = AccumulatorTerms::new(100.0, 90.0, 1.0, 2.0, start, end, clock);
    /// terms.option_type = OptionType::Put;
    /// terms.knock_out_observation_schedule = Some(ObservationSchedule::new(
    ///     vec![end], start, end, &TradingCalendar::all_days())?);
    /// let sales = Accumulator::new(terms)?;
    /// assert_eq!(sales.option_type(), OptionType::Put);
    /// assert_eq!(sales.knock_out_observation_schedule().map(ObservationSchedule::times),
    ///     Some([end].as_slice()));
    /// # Ok(()) }
    /// ```
    pub fn new(terms: AccumulatorTerms) -> Result<Self> {
        Self::new_with_observation_times(terms, None)
    }

    pub(crate) fn new_with_observation_times(
        terms: AccumulatorTerms,
        raw_times: Option<Vec<Timestamp>>,
    ) -> Result<Self> {
        crate::error::finite(terms.strike, true, "strike")?;
        crate::error::finite(terms.knock_out_level, true, "knock_out_level")?;
        for (field, value) in [
            ("daily_quantity", terms.daily_quantity),
            ("acceleration_factor", terms.acceleration_factor),
            (
                "accumulated_quantity",
                terms.accumulated_quantity.unwrap_or(0.0),
            ),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(Error::InvalidInput(
                    format!("{field} must be finite and nonnegative").into(),
                ));
            }
        }
        if terms.expiry_time < terms.effective_time {
            return Err(Error::InvalidInput("expiry precedes effective date".into()));
        }
        let start = terms.effective_time;
        let end = terms.expiry_time;
        let (schedule, calendar) = match (raw_times, terms.knock_out_observation_schedule) {
            (Some(times), _) => {
                let calendar = terms.calendar.unwrap_or_default();
                let schedule = ObservationSchedule::new(times, start, end, &calendar)?;
                (Some(schedule), calendar)
            }
            (None, Some(schedule)) => {
                let schedule = schedule.for_contract(start, end, terms.calendar)?;
                let calendar = schedule.calendar().clone();
                (Some(schedule), calendar)
            }
            (None, None) => (None, terms.calendar.unwrap_or_default()),
        };
        Ok(Self {
            calendar,
            option_type: terms.option_type,
            strike: terms.strike,
            knock_out_level: terms.knock_out_level,
            daily_quantity: terms.daily_quantity,
            acceleration_factor: terms.acceleration_factor,
            accumulated_quantity: terms.accumulated_quantity,
            knock_out_settled: terms.knock_out_settled,
            effective_time: terms.effective_time,
            expiry_time: terms.expiry_time,
            observation_clock_time: terms.observation_clock_time,
            knock_out_observation_schedule: schedule,
        })
    }

    /// Borrows the contract's accumulation calendar; see [`Self::replace`].
    pub fn calendar(&self) -> &TradingCalendar {
        &self.calendar
    }
    /// Returns the purchase or sale direction; see [`Self::new`].
    pub fn option_type(&self) -> OptionType {
        self.option_type
    }
    /// Borrows the explicit schedule, or returns `None` for daily knock-out.
    ///
    /// An empty schedule disables early knock-out. Use [`Self::accumulation_schedule`]
    /// for the daily observation times. See [`Self::new`] for a construction example.
    pub fn knock_out_observation_schedule(&self) -> Option<&ObservationSchedule> {
        self.knock_out_observation_schedule.as_ref()
    }

    pub(crate) fn knock_out_observation_times(&self) -> Option<&[Timestamp]> {
        self.knock_out_observation_schedule()
            .map(ObservationSchedule::times)
    }
    /// Returns the purchase or sale strike; see [`Self::new`].
    pub fn strike(&self) -> f64 {
        self.strike
    }
    /// Returns the inclusive knock-out level; see [`Self::new`].
    pub fn knock_out_level(&self) -> f64 {
        self.knock_out_level
    }
    /// Returns the base daily quantity; see [`Self::new`].
    pub fn daily_quantity(&self) -> f64 {
        self.daily_quantity
    }
    /// Returns the direction-dependent quantity multiplier; see [`Self::new`].
    pub fn acceleration_factor(&self) -> f64 {
        self.acceleration_factor
    }
    /// Returns caller-asserted prior quantity, or `None` for unknown history; see [`Self::new`].
    pub fn accumulated_quantity(&self) -> Option<f64> {
        self.accumulated_quantity
    }
    /// Returns prior knock-out settlement history, or `None` if unknown; see [`Self::replace`].
    pub fn knock_out_settled(&self) -> Option<bool> {
        self.knock_out_settled
    }
    /// Returns the inclusive effective time; see [`Self::new`].
    pub fn effective_time(&self) -> Timestamp {
        self.effective_time
    }
    /// Returns the maturity settlement time; see [`Self::new`].
    pub fn expiry_time(&self) -> Timestamp {
        self.expiry_time
    }
    /// Returns the daily observation clock; see [`TimeOfDay::new`].
    pub fn observation_clock_time(&self) -> TimeOfDay {
        self.observation_clock_time
    }

    /// Returns an owned schedule of daily accumulation opportunities.
    ///
    /// Includes the effective instant when it matches the contractual clock and
    /// calendar. Expiry adds no observation. A coincident knock-out can prevent
    /// accumulation. The schedule depends only on contractual terms.
    ///
    /// # Errors
    ///
    /// Propagates [`ObservationSchedule`] time-range errors.
    ///
    /// # Panics
    ///
    /// Propagates panics from custom calendar predicates.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Accumulator, AccumulatorTerms, Date, TimeOfDay};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 6)?.start_of_day();
    /// let option = Accumulator::new(AccumulatorTerms::new(
    ///     90.0, 120.0, 1.0, 2.0, start, start.add_days(2)?, TimeOfDay::new(0, 0, 0, 0)?))?;
    /// assert_eq!(option.accumulation_schedule()?.times()[0], start);
    /// assert!(option.knock_out_observation_schedule().is_none());
    /// # Ok(()) }
    /// ```
    pub fn accumulation_schedule(&self) -> Result<ObservationSchedule> {
        ObservationSchedule::daily(
            self.effective_time(),
            self.expiry_time(),
            self.calendar(),
            true,
            self.observation_clock_time(),
        )
    }

    pub(crate) fn validate_pricing(&self, context: &PricingContext) -> Result<()> {
        super::monitoring::validate_life(self, context)?;
        self.validate_history(context.valuation_time())
    }

    fn validate_history(&self, valuation: Timestamp) -> Result<()> {
        let had_accumulation =
            self.any_accumulation(self.effective_time(), valuation, |time| time < valuation)?;
        let had_knock_out = match self.knock_out_observation_times() {
            Some(times) => times.first().is_some_and(|&time| time < valuation),
            None => had_accumulation,
        };
        if had_knock_out && self.knock_out_settled().is_none() {
            return Err(Error::MissingHistory(
                "prior knock-out settlement state is required".into(),
            ));
        }
        let has_prior = had_accumulation || had_knock_out;
        if has_prior
            && self.knock_out_settled() != Some(true)
            && self.accumulated_quantity().is_none()
        {
            return Err(Error::MissingHistory(
                "prior accumulated quantity is required".into(),
            ));
        }
        if self.knock_out_settled() == Some(true) {
            if !had_knock_out {
                return Err(Error::InvalidInput(
                    "knock-out settlement predates knock-out observations".into(),
                ));
            }
        } else if self
            .accumulated_quantity()
            .is_some_and(|quantity| quantity > 0.0)
            && !had_accumulation
        {
            return Err(Error::InvalidInput(
                "accumulated_quantity predates accumulation observations".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn future_observation_times(
        &self,
        context: &PricingContext,
    ) -> Result<Vec<Timestamp>> {
        self.observation_times_between(context.valuation_time(), self.expiry_time())
    }

    pub(crate) fn observation_times_between(
        &self,
        valuation: Timestamp,
        end: Timestamp,
    ) -> Result<Vec<Timestamp>> {
        if end <= valuation {
            return Ok(Vec::new());
        }
        let explicit = self.knock_out_observation_times();
        let mut times = if self.daily_quantity() == 0.0 && explicit.is_some() {
            Vec::new()
        } else {
            let start = valuation.max(self.effective_time());
            ObservationSchedule::daily_times(
                start.min(end),
                end,
                self.calendar(),
                valuation < self.effective_time() && start <= end,
                self.observation_clock_time(),
            )?
        };
        if let Some(explicit) = explicit {
            let first = explicit.partition_point(|&time| time <= valuation);
            let last = explicit.partition_point(|&time| time <= end);
            times.extend_from_slice(&explicit[first..last]);
        }
        if self.expiry_time() == end {
            times.push(end);
        }
        times.sort_unstable();
        times.dedup();
        Ok(times)
    }

    #[expect(
        clippy::float_cmp,
        reason = "Only exactly unit acceleration makes purchases independent of spot."
    )]
    pub(crate) fn fixed_purchase_events(
        &self,
        context: &PricingContext,
    ) -> Result<Option<Vec<FixedPurchaseEvent>>> {
        let Some(observations) = self.knock_out_observation_times() else {
            return Ok(None);
        };
        if self.acceleration_factor() != 1.0 && self.daily_quantity() != 0.0 {
            return Ok(None);
        }
        let valuation = context.valuation_time();
        let expiry = self.expiry_time();
        if valuation >= expiry {
            return Ok(None);
        }
        let start = valuation.max(self.effective_time());
        let fixings = if self.daily_quantity() == 0.0 {
            Vec::new()
        } else {
            ObservationSchedule::daily_times(
                start,
                expiry,
                self.calendar(),
                start > valuation,
                self.observation_clock_time(),
            )?
        };
        let Ok(total) = u32::try_from(fixings.len()) else {
            return Ok(None);
        };
        if !(f64::from(total) * self.daily_quantity()).is_finite() {
            return Ok(None);
        }
        let future = &observations[observations.partition_point(|&time| time <= valuation)..];
        let expiry_only = (future.last() != Some(&expiry)).then_some(expiry);
        let mut events = Vec::with_capacity(future.len() + usize::from(expiry_only.is_some()));
        let mut previous = 0;
        let mut grouped = 0;
        for time in future.iter().copied().chain(expiry_only) {
            crate::cancellation::check()?;
            let before = previous + fixings[previous..].partition_point(|&fixing| fixing < time);
            let at = fixings.get(before) == Some(&time);
            grouped += before - previous;
            let count = u32::try_from(before - previous).expect("fixing count is bounded above");
            events.push(FixedPurchaseEvent {
                time,
                before: f64::from(count) * self.daily_quantity(),
                at: if at { self.daily_quantity() } else { 0.0 },
            });
            previous = before + usize::from(at);
        }
        // Keep the existing sampling coordinates when grouping saves at most one fixing.
        Ok((grouped >= 2 || self.daily_quantity() == 0.0).then_some(events))
    }

    pub(crate) fn accrues(&self, context: &PricingContext) -> bool {
        self.accrues_after(context.valuation_time())
    }

    fn accrues_after(&self, start: Timestamp) -> bool {
        if self.knock_out_settled() == Some(true)
            || self.daily_quantity() == 0.0
            || start >= self.expiry_time()
        {
            return false;
        }
        self.any_accumulation(start, self.expiry_time(), |time| {
            time > start && self.purchase_possible(time)
        })
        .unwrap_or(true)
    }

    fn purchase_possible(&self, time: Timestamp) -> bool {
        self.acceleration_factor() != 0.0
            || !self.is_knock_out(self.strike())
            || !self.observes_knock_out(time, true)
    }

    pub(crate) fn fixed_expiry_quantity(&self, time: Timestamp) -> bool {
        time == self.expiry_time() && !self.purchase_possible(time)
    }

    fn any_accumulation(
        &self,
        start: Timestamp,
        end: Timestamp,
        predicate: impl Fn(Timestamp) -> bool,
    ) -> Result<bool> {
        ObservationSchedule::any_daily(
            start.max(self.effective_time()),
            end.min(self.expiry_time()),
            self.calendar(),
            self.observation_clock_time(),
            predicate,
        )
    }
    pub(crate) fn purchase(&self, spot: f64) -> f64 {
        self.purchase_from_comparison(spot.partial_cmp(&self.strike()))
    }
    pub(crate) fn accelerates(&self, relative_to_strike: Option<Ordering>) -> bool {
        matches!(
            (self.option_type(), relative_to_strike),
            (OptionType::Call, Some(Ordering::Less)) | (OptionType::Put, Some(Ordering::Greater))
        )
    }
    pub(crate) fn purchase_from_comparison(&self, relative_to_strike: Option<Ordering>) -> f64 {
        if self.accelerates(relative_to_strike) {
            self.daily_quantity() * self.acceleration_factor()
        } else {
            self.daily_quantity()
        }
    }
    pub(crate) fn unit_payoff(&self, spot: f64) -> f64 {
        match self.option_type() {
            OptionType::Call => spot - self.strike(),
            OptionType::Put => self.strike() - spot,
        }
    }
    pub(crate) fn is_knock_out(&self, spot: f64) -> bool {
        match self.option_type() {
            OptionType::Call => spot >= self.knock_out_level(),
            OptionType::Put => spot <= self.knock_out_level(),
        }
    }
    pub(crate) fn observes_knock_out(&self, time: Timestamp, accumulates: bool) -> bool {
        // Reuse the caller's daily observation check for implicit knock-outs.
        self.knock_out_observation_times()
            .map_or(accumulates, |times| times.binary_search(&time).is_ok())
    }
    pub(crate) fn knock_out_changes_payoff(&self, time: Timestamp, accumulates: bool) -> bool {
        // At expiry an outstanding quantity settles either way. Only a coincident
        // purchase can change the payout.
        self.observes_knock_out(time, accumulates)
            && (time < self.expiry_time() || accumulates && self.daily_quantity() != 0.0)
    }
    pub(crate) fn can_price_fixings_independently(&self, valuation: Timestamp) -> bool {
        self.knock_out_observation_times().is_some_and(|dates| {
            dates
                .get(dates.partition_point(|&time| time <= valuation))
                .is_none_or(|&time| {
                    !self.knock_out_changes_payoff(time, self.accumulates_at(time, self.calendar()))
                })
        })
    }
    pub(crate) fn current_observation(&self, context: &PricingContext) -> bool {
        self.accumulates_at(context.valuation_time(), self.calendar())
    }

    fn has_zero_rates_through_expiry(&self, context: &PricingContext) -> bool {
        let model = context.model_parameters();
        model.risk_free_curve().exact_flat_rate() == Some(0.0)
            && model.dividend_curve().exact_flat_rate() == Some(0.0)
            && context.validate_curve_coverage(self.expiry_time()).is_ok()
    }

    pub(crate) fn accumulates_at(&self, time: Timestamp, calendar: &TradingCalendar) -> bool {
        self.effective_time() <= time
            && time <= self.expiry_time()
            && time.micros_since_midnight() == self.observation_clock_time().micros_since_midnight()
            && calendar.is_trading_day(time.date())
    }

    pub(crate) fn initial(&self, context: &PricingContext) -> (f64, Option<f64>) {
        self.initial_with_accrual(context, || self.accrues(context))
    }

    fn quantity_after_observation(&self, time: Timestamp, spot: f64) -> (f64, bool) {
        if self.knock_out_settled() == Some(true) {
            return (0.0, true);
        }
        let mut quantity = self.accumulated_quantity().unwrap_or(0.0);
        let accumulates = self.accumulates_at(time, self.calendar());
        if self.observes_knock_out(time, accumulates) && self.is_knock_out(spot) {
            return (quantity, true);
        }
        if accumulates {
            quantity += self.purchase(spot);
        }
        (quantity, false)
    }

    pub(crate) fn initial_with_accrual(
        &self,
        context: &PricingContext,
        accrues: impl FnOnce() -> bool,
    ) -> (f64, Option<f64>) {
        let spot = context.spot_price();
        let (quantity, knocked_out) =
            self.quantity_after_observation(context.valuation_time(), spot);
        let accrues = !knocked_out && accrues();
        if quantity == 0.0 && !accrues {
            return (quantity, Some(0.0));
        }
        if knocked_out
            || context.valuation_time() == self.expiry_time()
            || (!accrues && self.has_zero_rates_through_expiry(context))
        {
            return (quantity, Some(quantity * self.unit_payoff(spot)));
        }
        (quantity, None)
    }
    #[expect(
        clippy::float_cmp,
        reason = "An acceleration factor of exactly one removes payoff dependence on the strike."
    )]
    pub(crate) fn volatility_affects_remaining_price(
        &self,
        context: &PricingContext,
        start: Timestamp,
        quantity: f64,
    ) -> bool {
        let future_accumulation = self.accrues_after(start);
        if future_accumulation && self.acceleration_factor() != 1.0 {
            return true;
        }
        if !future_accumulation && quantity == 0.0 {
            return false;
        }
        let model = context.model_parameters();
        let mut early_knock_out = false;
        let Ok(times) = self.observation_times_between(start, self.expiry_time()) else {
            return true;
        };
        for time in times {
            let accumulates = self.accumulates_at(time, self.calendar());
            let observes = self.observes_knock_out(time, accumulates);
            // A knock-out precedes a coincident purchase. After the last
            // fixed purchase it can only change the settlement time.
            if future_accumulation && accumulates && (early_knock_out || observes) {
                return true;
            }
            if observes && time < self.expiry_time() {
                early_knock_out = true;
                // Only carry between possible settlement dates matters for fixed units.
                for curve in [model.risk_free_curve(), model.dividend_curve()] {
                    if !matches!(curve.log_factor(time, self.expiry_time()), Ok(0.0)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    #[expect(
        clippy::float_cmp,
        reason = "An acceleration factor of exactly one removes the strike discontinuity."
    )]
    pub(crate) fn crosses_threshold(
        &self,
        context: &PricingContext,
        radius: f64,
        include_current: bool,
        accrues: Option<bool>,
    ) -> bool {
        if self.knock_out_settled() == Some(true)
            || self.fixed_expiry_quantity(context.valuation_time())
        {
            return false;
        }
        let spot = context.spot_price();
        let crosses = |level| spot - radius <= level && level <= spot + radius;
        let accumulates = self.current_observation(context);
        if (!accumulates || self.daily_quantity() == 0.0)
            && (self.accumulated_quantity().unwrap_or(0.0) == 0.0
                || self.has_zero_rates_through_expiry(context))
            && !accrues.unwrap_or_else(|| self.accrues(context))
        {
            return false;
        }
        let strike_changes_purchase =
            self.daily_quantity() != 0.0 && self.acceleration_factor() != 1.0;
        if self.knock_out_changes_payoff(context.valuation_time(), accumulates) {
            if include_current && crosses(self.knock_out_level()) {
                return true;
            }
            if self.is_knock_out(spot) {
                return false;
            }
        }
        if include_current && accumulates && strike_changes_purchase && crosses(self.strike()) {
            return true;
        }
        let Ok(times) = context
            .deterministic_until(self.expiry_time())
            .and_then(|end| self.observation_times_between(context.valuation_time(), end))
        else {
            return false;
        };
        for time in times {
            if crate::cancellation::check().is_err() {
                return false;
            }
            if self.fixed_expiry_quantity(time) {
                return false;
            }
            let accumulates = self.accumulates_at(time, self.calendar());
            if self.knock_out_changes_payoff(time, accumulates) {
                let side = context.forward_range_cmp(time, self.knock_out_level(), radius);
                match (self.option_type(), side) {
                    (_, Some(Ordering::Equal)) => return true,
                    // Knock-out settles the outstanding units before any purchase.
                    (OptionType::Call, Some(Ordering::Greater))
                    | (OptionType::Put, Some(Ordering::Less)) => return false,
                    _ => {}
                }
            }
            if strike_changes_purchase
                && accumulates
                && context.forward_crosses(time, self.strike(), radius)
            {
                return true;
            }
        }
        false
    }
}
impl OptionContract for Accumulator {
    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        crate::engines::deterministic::accumulator_stencil_available(self, low, high)
    }

    fn volatility_affects_price(&self, context: &PricingContext) -> bool {
        let (quantity, settlement) = self.initial(context);
        settlement.is_none()
            && self.volatility_affects_remaining_price(context, context.valuation_time(), quantity)
    }
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn linear_expiry_delta(&self, spot: f64) -> Option<f64> {
        let (quantity, _) = self.quantity_after_observation(self.expiry_time(), spot);
        Some(match self.option_type() {
            OptionType::Call => quantity,
            OptionType::Put => -quantity,
        })
    }
    fn all_greeks_unavailable(&self, context: &PricingContext) -> bool {
        // Rate bumps leave the current fixing unchanged.
        crate::engines::deterministic::enabled(context)
            && self.crosses_threshold(context, 0.0, false, None)
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        self.crosses_threshold(context, radius, true, None)
    }
    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        if self.knock_out_settled() == Some(true) {
            return self.validate_history(before).is_ok();
        }
        let schedule = self.knock_out_observation_times();
        let times = schedule.unwrap_or(&[]);
        let daily_event_changes_payoff = self.daily_quantity() != 0.0 || schedule.is_none();
        if daily_event_changes_payoff
            && self
                .any_accumulation(before, after, |_| true)
                .unwrap_or(true)
            || times
                .get(times.partition_point(|&time| time < before))
                .is_some_and(|&time| time <= after)
        {
            return false;
        }
        let shifted = |valuation_time| {
            if !daily_event_changes_payoff {
                self.validate_history(valuation_time)?;
            }
            context.replace(PricingContextChanges {
                valuation_time: Some(valuation_time),
                ..Default::default()
            })
        };
        let available = || self.rate_stencil_available(&shifted(before)?, &shifted(after)?);
        available().unwrap_or(false)
    }
}

/// Selects replacements for [`Accumulator::replace`]. Absent fields default to the source values.
///
/// For nullable fields, `Some(None)` clears the value.
#[derive(Clone, Debug, Default)]
pub struct AccumulatorChanges {
    /// Replaces the owned accumulation calendar; see [`Accumulator::replace`].
    pub calendar: Option<TradingCalendar>,
    /// Replaces [`option_type`](AccumulatorTerms::option_type).
    pub option_type: Option<OptionType>,
    /// Replaces [`strike`](AccumulatorTerms::strike).
    pub strike: Option<f64>,
    /// Replaces [`knock_out_level`](AccumulatorTerms::knock_out_level).
    pub knock_out_level: Option<f64>,
    /// Replaces [`daily_quantity`](AccumulatorTerms::daily_quantity).
    pub daily_quantity: Option<f64>,
    /// Replaces [`acceleration_factor`](AccumulatorTerms::acceleration_factor).
    pub acceleration_factor: Option<f64>,
    /// Replaces [`accumulated_quantity`](AccumulatorTerms::accumulated_quantity).
    pub accumulated_quantity: Option<Option<f64>>,
    /// Replaces [`knock_out_settled`](AccumulatorTerms::knock_out_settled).
    pub knock_out_settled: Option<Option<bool>>,
    /// Replaces [`effective_time`](AccumulatorTerms::effective_time).
    pub effective_time: Option<Timestamp>,
    /// Replaces [`expiry_time`](AccumulatorTerms::expiry_time).
    pub expiry_time: Option<Timestamp>,
    /// Replaces the daily observation clock; see [`TimeOfDay::new`].
    pub observation_clock_time: Option<TimeOfDay>,
    /// Replaces the explicit schedule. `Some(None)` restores daily knock-out.
    pub knock_out_observation_schedule: Option<Option<ObservationSchedule>>,
}

impl Accumulator {
    /// Returns a validated copy with the supplied terms applied.
    ///
    /// Calendar compatibility is validated here; valuation-relative history checks occur at pricing time.
    /// Set `knock_out_settled: Some(Some(true))` to record a settled knock-out. The accrued
    /// quantity defaults to the source contract's quantity. See [`Accumulator::new`].
    /// A new explicit schedule supplies its calendar unless overridden.
    /// Clearing the schedule retains the current calendar unless overridden.
    /// See [`Self::new`] for an example of replacing settlement history.
    ///
    /// # Errors
    ///
    /// Reuses constructor validation for the resulting contract.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom calendar predicate during schedule validation.
    pub fn replace(&self, changes: AccumulatorChanges) -> Result<Self> {
        self.replace_with_observation_times(changes, None)
    }

    pub(crate) fn replace_with_observation_times(
        &self,
        changes: AccumulatorChanges,
        raw_times: Option<Vec<Timestamp>>,
    ) -> Result<Self> {
        let (schedule, calendar) = replace_schedule(
            self.knock_out_observation_schedule(),
            self.calendar(),
            changes.knock_out_observation_schedule,
            changes.calendar,
            raw_times.is_some(),
        );
        Self::new_with_observation_times(
            AccumulatorTerms {
                calendar,
                option_type: changes.option_type.unwrap_or(self.option_type()),
                strike: changes.strike.unwrap_or(self.strike()),
                knock_out_level: changes.knock_out_level.unwrap_or(self.knock_out_level()),
                daily_quantity: changes.daily_quantity.unwrap_or(self.daily_quantity()),
                acceleration_factor: changes
                    .acceleration_factor
                    .unwrap_or(self.acceleration_factor()),
                accumulated_quantity: changes
                    .accumulated_quantity
                    .unwrap_or(self.accumulated_quantity()),
                knock_out_settled: changes
                    .knock_out_settled
                    .unwrap_or(self.knock_out_settled()),
                effective_time: changes.effective_time.unwrap_or(self.effective_time()),
                expiry_time: changes.expiry_time.unwrap_or(self.expiry_time()),
                observation_clock_time: changes
                    .observation_clock_time
                    .unwrap_or(self.observation_clock_time()),
                knock_out_observation_schedule: schedule,
            },
            raw_times,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlackScholesMertonParameters, Date};

    #[test]
    fn future_observations_preserve_daily_knock_out_and_expiry_boundaries() -> Result<()> {
        let clock = TimeOfDay::new(15, 0, 0, 123_456)?;
        let start = Date::new(2025, 1, 3)?.at_time(clock);
        let sunday = start.add_days(2)?;
        let monday = start.add_days(3)?;
        let tuesday = start.add_days(4)?;
        let knock_out = sunday.add_micros(1)?;
        let expiry = tuesday.add_micros(1)?;
        let calendar = TradingCalendar::custom(
            TradingCalendar::weekdays(),
            vec![monday.date()],
            vec![sunday.date()],
            None,
        )?;
        let option = Accumulator::new(AccumulatorTerms {
            knock_out_observation_schedule: Some(ObservationSchedule::new(
                vec![knock_out],
                start,
                expiry,
                &calendar,
            )?),
            ..AccumulatorTerms::new(100.0, 110.0, 1.0, 2.0, start, expiry, clock)
        })?;
        for (valuation, expected) in [
            (
                start.add_micros(-1)?,
                vec![start, sunday, knock_out, tuesday, expiry],
            ),
            (start, vec![sunday, knock_out, tuesday, expiry]),
            (sunday, vec![knock_out, tuesday, expiry]),
            (expiry, vec![]),
            (expiry.add_micros(1)?, vec![]),
        ] {
            let context = PricingContext::new(
                BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
                100.0,
                valuation,
            )?;
            assert_eq!(option.future_observation_times(&context)?, expected);
        }
        Ok(())
    }
}
