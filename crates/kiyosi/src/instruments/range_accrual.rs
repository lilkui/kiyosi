use crate::{
    Error, PricingContext, PricingContextChanges, Result, TimeOfDay, Timestamp, TradingCalendar,
    instruments::OptionContract,
};
use std::cmp::Ordering;

/// Supplies equally weighted range-coupon terms; see [`RangeAccrualOption::new`].
#[derive(Clone, Debug, PartialEq)]
pub struct RangeAccrualTerms {
    /// Owns the contractual observation calendar; defaults to weekdays.
    pub calendar: TradingCalendar,
    /// Positive finite coupon notional, without principal repayment.
    pub notional: f64,
    /// Nonnegative finite annual coupon rate.
    pub annual_coupon_rate: f64,
    /// Inclusive nonnegative lower spot boundary.
    pub lower_bound: f64,
    /// Inclusive finite upper spot boundary, strictly above the lower boundary.
    pub upper_bound: f64,
    /// Effective time, excluded from observations.
    pub effective_time: Timestamp,
    /// Maturity payment time.
    pub expiry_time: Timestamp,
    /// Sets the explicit daily observation clock; see [`TimeOfDay::new`].
    pub observation_clock_time: TimeOfDay,
    /// Hits strictly before valuation; `None` means unknown history.
    pub realized_hit_count: Option<i32>,
}

impl RangeAccrualTerms {
    /// Creates terms with unknown history; see [`RangeAccrualOption::new`] for validation and usage.
    pub fn new(
        notional: f64,
        annual_coupon_rate: f64,
        lower_bound: f64,
        upper_bound: f64,
        effective_time: Timestamp,
        expiry_time: Timestamp,
        observation_clock_time: TimeOfDay,
    ) -> Self {
        Self {
            calendar: TradingCalendar::default(),
            notional,
            annual_coupon_rate,
            lower_bound,
            upper_bound,
            effective_time,
            expiry_time,
            observation_clock_time,
            realized_hit_count: None,
        }
    }
}

/// Owns a validated range coupon with no principal payment or early termination.
///
/// Observes at the specified observation clock time on trading dates in `(effective_time, expiry_time]`.
/// Pays `notional * annual_coupon_rate * ACT/365 * hits / observations` at expiry.
/// Settlement may fall on a closed date without adding an observation.
/// Construction checks calendar compatibility and history against observations strictly before expiry.
/// Pricing checks history against observations strictly before valuation. Shared reads are safe.
/// See [`Self::new`] for an example.
#[derive(Clone, Debug, PartialEq)]
pub struct RangeAccrualOption {
    terms: RangeAccrualTerms,
    schedule: crate::ObservationSchedule,
}

impl RangeAccrualOption {
    /// Validates finite amounts, ordered bounds, nonnegative history and positive term.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for invalid amounts, bounds or negative
    /// history, then for nonpositive contract life, an empty daily observation schedule,
    /// or history exceeding the number of observations strictly before expiry.
    /// History relative to valuation is validated by [`AnalyticRangeAccrualEngine::price`](crate::AnalyticRangeAccrualEngine#method.price).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, RangeAccrualOption, RangeAccrualTerms, instruments::OptionContract};
    /// # fn main() -> kiyosi::Result<()> {
    /// let terms = RangeAccrualTerms::new(1000.0, 0.12, 95.0, 110.0,
    ///     Date::new(2025, 1, 1)?.start_of_day(), Date::new(2025, 1, 17)?.start_of_day(), kiyosi::TimeOfDay::new(0, 0, 0, 0)?);
    /// let option = RangeAccrualOption::new(terms)?;
    /// let seasoned = option.replace(kiyosi::RangeAccrualOptionChanges {
    ///     realized_hit_count: Some(Some(3)), ..Default::default()
    /// })?;
    /// assert_eq!(seasoned.realized_hit_count(), Some(3));
    /// assert_eq!(seasoned.replace(kiyosi::RangeAccrualOptionChanges {
    ///     realized_hit_count: Some(None), ..Default::default()
    /// })?, option);
    /// # Ok(()) }
    /// ```
    pub fn new(terms: RangeAccrualTerms) -> Result<Self> {
        Self::build(terms, None)
    }

    fn build(
        terms: RangeAccrualTerms,
        retained: Option<&crate::ObservationSchedule>,
    ) -> Result<Self> {
        crate::error::finite(terms.notional, true, "notional")?;
        for (field, value) in [
            ("annual_coupon_rate", terms.annual_coupon_rate),
            ("lower_bound", terms.lower_bound),
            ("upper_bound", terms.upper_bound),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(Error::InvalidInput(
                    format!("{field} must be finite and nonnegative").into(),
                ));
            }
        }
        if terms.lower_bound >= terms.upper_bound {
            return Err(Error::InvalidInput(
                "upper_bound must exceed lower_bound".into(),
            ));
        }
        if terms.realized_hit_count.is_some_and(|n| n < 0) {
            return Err(Error::InvalidInput(
                "realized_hit_count must be nonnegative".into(),
            ));
        }
        if terms.expiry_time <= terms.effective_time {
            return Err(Error::InvalidInput(
                "range accrual requires a positive contract term".into(),
            ));
        }
        let schedule = if let Some(schedule) = retained {
            schedule.clone().for_contract(
                terms.effective_time,
                terms.expiry_time,
                Some(terms.calendar.clone()),
            )?
        } else {
            crate::ObservationSchedule::daily(
                terms.effective_time,
                terms.expiry_time,
                &terms.calendar,
                false,
                terms.observation_clock_time,
            )?
        };
        if schedule.is_empty() {
            return Err(Error::InvalidInput(
                "range accrual requires at least one observation".into(),
            ));
        }
        let maximum_hits = schedule
            .times()
            .partition_point(|&time| time < terms.expiry_time);
        if terms
            .realized_hit_count
            .is_some_and(|hits| usize::try_from(hits).map_or(true, |hits| hits > maximum_hits))
        {
            return Err(Error::InvalidInput(
                "realized_hit_count exceeds observations strictly before expiry".into(),
            ));
        }
        Ok(Self { terms, schedule })
    }

    /// Borrows the contract's observation calendar; see [`Self::replace`].
    pub fn calendar(&self) -> &TradingCalendar {
        &self.terms.calendar
    }

    /// Returns the positive notional; see [`Self::new`].
    pub fn notional(&self) -> f64 {
        self.terms.notional
    }
    /// Returns the nonnegative annual coupon rate; see [`Self::new`].
    pub fn annual_coupon_rate(&self) -> f64 {
        self.terms.annual_coupon_rate
    }
    /// Returns the inclusive lower spot boundary; see [`Self::new`].
    pub fn lower_bound(&self) -> f64 {
        self.terms.lower_bound
    }
    /// Returns the inclusive upper spot boundary; see [`Self::new`].
    pub fn upper_bound(&self) -> f64 {
        self.terms.upper_bound
    }
    /// Returns the effective time, excluded from observations; see [`Self::new`].
    pub fn effective_time(&self) -> Timestamp {
        self.terms.effective_time
    }
    /// Returns maturity payment time; see [`Self::new`].
    pub fn expiry_time(&self) -> Timestamp {
        self.terms.expiry_time
    }
    /// Returns the daily observation clock; see [`TimeOfDay::new`].
    pub fn observation_clock_time(&self) -> TimeOfDay {
        self.terms.observation_clock_time
    }
    /// Borrows the validated schedule of the contract's daily range observations.
    ///
    /// Excludes the effective instant, includes observations through expiry and
    /// applies the contractual clock and calendar. Payment adds no observation.
    /// The schedule depends only on contractual terms.
    /// Clone the schedule to retain an owned value after dropping the contract.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{Date, RangeAccrualOption, RangeAccrualTerms, TimeOfDay};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 6)?.start_of_day();
    /// let clock = TimeOfDay::new(0, 0, 0, 0)?;
    /// let option = RangeAccrualOption::new(RangeAccrualTerms::new(
    ///     1000.0, 0.12, 90.0, 110.0, start, start.add_days(2)?, clock))?;
    /// assert_eq!(option.observation_schedule().times(), &[start.add_days(1)?, start.add_days(2)?]);
    /// # Ok(()) }
    /// ```
    pub fn observation_schedule(&self) -> &crate::ObservationSchedule {
        &self.schedule
    }
    /// Returns hits strictly before valuation; see [`Self::new`].
    pub fn realized_hit_count(&self) -> Option<i32> {
        self.terms.realized_hit_count
    }

    pub(crate) fn validate_history(&self, valuation: Timestamp) -> Result<usize> {
        let past = self
            .schedule
            .times()
            .partition_point(|&time| time < valuation);
        match self.realized_hit_count() {
            None if past != 0 => Err(Error::MissingHistory("prior hit count is required".into())),
            Some(hits) if usize::try_from(hits).map_or(true, |hits| hits > past) => {
                Err(Error::InvalidInput("excessive prior hits".into()))
            }
            _ => Ok(past),
        }
    }

    fn future_fixing_crosses_bound(&self, context: &PricingContext, radius: f64) -> bool {
        let times = self.schedule.times();
        context
            .model_parameters()
            .as_bsm()
            .is_ok_and(|model| model.volatility() == 0.0)
            && self.annual_coupon_rate() != 0.0
            && times[times.partition_point(|&time| time <= context.valuation_time())..]
                .iter()
                .take_while(|_| crate::cancellation::check().is_ok())
                .any(|&time| {
                    context.forward_crosses(time, self.lower_bound(), radius)
                        || context.forward_crosses(time, self.upper_bound(), radius)
                })
    }
}

impl OptionContract for RangeAccrualOption {
    fn volatility_affects_price(&self, context: &PricingContext) -> bool {
        let last = self.schedule.times().last();
        self.annual_coupon_rate() != 0.0
            && last.is_some_and(|&time| time > context.valuation_time())
    }
    fn effective_time(&self) -> Timestamp {
        self.effective_time()
    }
    fn expiry_time(&self) -> Timestamp {
        self.expiry_time()
    }
    fn all_greeks_unavailable(&self, context: &PricingContext) -> bool {
        // A current fixing depends on spot alone, so rate bumps can still discount it.
        self.future_fixing_crosses_bound(context, 0.0)
    }
    fn at_spot_discontinuity(&self, context: &PricingContext, radius: f64) -> bool {
        if self.future_fixing_crosses_bound(context, radius) {
            return true;
        }
        let time = context.valuation_time();
        self.annual_coupon_rate() != 0.0
            && self.schedule.times().binary_search(&time).is_ok()
            && [self.lower_bound(), self.upper_bound()]
                .iter()
                .any(|&level| {
                    context.spot_price() - radius <= level && level <= context.spot_price() + radius
                })
    }
    fn time_stencil_available(
        &self,
        context: &PricingContext,
        before: Timestamp,
        after: Timestamp,
    ) -> bool {
        if self.annual_coupon_rate() == 0.0 {
            return self.validate_history(before).is_ok() && self.validate_history(after).is_ok();
        }
        let times = self.schedule.times();
        if times
            .get(times.partition_point(|&time| time < before))
            .is_some_and(|&time| time <= after)
        {
            return false;
        }
        if !crate::engines::deterministic::enabled(context) {
            return true;
        }
        let at = |valuation_time| {
            context.replace(PricingContextChanges {
                valuation_time: Some(valuation_time),
                ..Default::default()
            })
        };
        let available = || self.rate_stencil_available(&at(before)?, &at(after)?);
        available().unwrap_or(false)
    }

    fn rate_stencil_available(&self, low: &PricingContext, high: &PricingContext) -> Result<bool> {
        if self.annual_coupon_rate() == 0.0 {
            return Ok(true);
        }
        let times = self.schedule.times();
        let first = times.partition_point(|&time| time <= high.valuation_time());
        let end = high.deterministic_until(self.expiry_time())?;
        let bounds = [self.lower_bound(), self.upper_bound()];
        let offsets = bounds.map(|bound| crate::numerics::log_ratio(bound, low.spot_price()));
        let mut low_forward = crate::engines::deterministic::forward_factors(low);
        let mut high_forward = crate::engines::deterministic::forward_factors(high);
        for &time in times[first..].iter().take_while(|&&time| time <= end) {
            let (low_carry, _) = low_forward(time)?;
            let (high_carry, _) = high_forward(time)?;
            for (bound, offset) in bounds.into_iter().zip(offsets) {
                let side = |context: &PricingContext, carry: f64| {
                    context
                        .exact_spot_cmp(time, context.spot_price(), bound)
                        .or_else(|| carry.partial_cmp(&offset))
                };
                let low = side(low, low_carry);
                if !matches!(low, Some(Ordering::Less | Ordering::Greater))
                    || low != side(high, high_carry)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// Selects replacements for [`RangeAccrualOption::replace`]. Absent fields default to the source values.
///
/// For nullable fields, `Some(None)` clears the value.
#[derive(Clone, Debug, Default)]
pub struct RangeAccrualOptionChanges {
    /// Replaces the owned observation calendar; see [`RangeAccrualOption::replace`].
    pub calendar: Option<TradingCalendar>,
    /// Replaces [`notional`](RangeAccrualTerms::notional).
    pub notional: Option<f64>,
    /// Replaces [`annual_coupon_rate`](RangeAccrualTerms::annual_coupon_rate).
    pub annual_coupon_rate: Option<f64>,
    /// Replaces [`lower_bound`](RangeAccrualTerms::lower_bound).
    pub lower_bound: Option<f64>,
    /// Replaces [`upper_bound`](RangeAccrualTerms::upper_bound).
    pub upper_bound: Option<f64>,
    /// Replaces [`effective_time`](RangeAccrualTerms::effective_time).
    pub effective_time: Option<Timestamp>,
    /// Replaces [`expiry_time`](RangeAccrualTerms::expiry_time).
    pub expiry_time: Option<Timestamp>,
    /// Replaces the daily observation clock; see [`TimeOfDay::new`].
    pub observation_clock_time: Option<TimeOfDay>,
    /// Replaces [`realized_hit_count`](RangeAccrualTerms::realized_hit_count).
    pub realized_hit_count: Option<Option<i32>>,
}

impl RangeAccrualOption {
    /// Returns a validated copy with the supplied terms applied.
    ///
    /// Calendar compatibility is validated here; valuation-relative history checks occur at pricing time.
    /// See [`RangeAccrualOption::new`] for construction examples.
    ///
    /// # Errors
    ///
    /// Reuses constructor validation for the resulting contract.
    ///
    /// # Examples
    ///
    /// Settles on Saturday while observing only on open dates:
    ///
    /// ```rust
    /// use kiyosi::{Date, RangeAccrualOption, RangeAccrualOptionChanges, RangeAccrualTerms,
    ///     TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 2)?.start_of_day();
    /// let expiry = Date::new(2025, 1, 4)?.start_of_day();
    /// let terms = RangeAccrualTerms::new(1000.0, 0.12, 80.0, 120.0, start, expiry, kiyosi::TimeOfDay::new(0, 0, 0, 0)?);
    /// let option = RangeAccrualOption::new(terms)?;
    /// assert_eq!(option.observation_schedule().times(), &[start.add_days(1)?]);
    /// let daily = option.replace(RangeAccrualOptionChanges {
    ///     calendar: Some(TradingCalendar::all_days()), ..Default::default()
    /// })?;
    /// assert_eq!(daily.observation_schedule().len(), 2);
    /// assert_eq!(daily.expiry_time(), expiry);
    /// # Ok(()) }
    /// ```
    pub fn replace(&self, changes: RangeAccrualOptionChanges) -> Result<Self> {
        let retained = self
            .replacement_scan_bounds(&changes)
            .is_none()
            .then_some(&self.schedule);
        let terms = RangeAccrualTerms {
            calendar: changes.calendar.unwrap_or_else(|| self.calendar().clone()),
            notional: changes.notional.unwrap_or(self.notional()),
            annual_coupon_rate: changes
                .annual_coupon_rate
                .unwrap_or(self.annual_coupon_rate()),
            lower_bound: changes.lower_bound.unwrap_or(self.lower_bound()),
            upper_bound: changes.upper_bound.unwrap_or(self.upper_bound()),
            effective_time: changes.effective_time.unwrap_or(self.effective_time()),
            expiry_time: changes.expiry_time.unwrap_or(self.expiry_time()),
            observation_clock_time: changes
                .observation_clock_time
                .unwrap_or(self.observation_clock_time()),
            realized_hit_count: changes
                .realized_hit_count
                .unwrap_or(self.realized_hit_count()),
        };
        Self::build(terms, retained)
    }

    pub(crate) fn replacement_scan_bounds(
        &self,
        changes: &RangeAccrualOptionChanges,
    ) -> Option<(Timestamp, Timestamp)> {
        let start = changes.effective_time.unwrap_or(self.effective_time());
        let end = changes.expiry_time.unwrap_or(self.expiry_time());
        (start != self.effective_time()
            || end != self.expiry_time()
            || changes
                .observation_clock_time
                .is_some_and(|clock| clock != self.observation_clock_time())
            || changes
                .calendar
                .as_ref()
                .is_some_and(|calendar| !self.calendar().shares_trading_days(calendar)))
        .then_some((start, end))
    }
}
