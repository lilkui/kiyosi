use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

use crate::{Date, Error, Result, Timestamp};

/// Selects the direction of inclusive business-day adjustment.
///
/// See [`TradingCalendar::adjust`] for usage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BusinessDayConvention {
    /// Keeps a trading date or advances to the next one.
    Following,
    /// Keeps a trading date or retreats to the preceding one.
    Preceding,
}

#[derive(Clone)]
enum CalendarKind {
    AllDays,
    Weekdays,
    Sse,
    Predicate(Arc<dyn Fn(Date) -> bool + Send + Sync>),
    Overrides(Arc<CalendarOverrides>),
}

#[derive(PartialEq, Eq)]
struct CalendarOverrides {
    base: TradingCalendar,
    closed: Box<[Date]>,
    open: Box<[Date]>,
    effective: Option<[Vec<Date>; 2]>,
}

fn date_key(date: Date) -> i32 {
    date.year() * 10_000
        + i32::try_from(date.month()).expect("months fit i32") * 100
        + i32::try_from(date.day()).expect("month days fit i32")
}

fn weekdays_between(end: Date, days: i32) -> Result<i32> {
    let mut count = (days / 7) * 5;
    let mut date = end.add_days(-i64::from(days % 7))?;
    for _ in 0..days % 7 {
        count += i32::from(date.is_weekday());
        date = date.add_days(1)?;
    }
    Ok(count)
}

fn count_between<T: Ord + Copy>(sorted: &[T], start: T, end: T) -> i32 {
    let first = sorted.partition_point(|value| *value < start);
    let last = sorted.partition_point(|value| *value < end);
    i32::try_from(last - first).expect("the supported date range fits i32")
}

fn normalize_dates(dates: &mut Vec<Date>) -> Result<()> {
    crate::cancellation::check()?;
    if !dates.is_sorted_by(|a, b| a < b) {
        dates.sort_unstable();
        dates.dedup();
    }
    crate::cancellation::check()
}

fn merge_overrides(dates: &mut Vec<Date>, previous: &[Date], opposite: &[Date]) -> Result<()> {
    for chunk in previous.chunks(1024) {
        crate::cancellation::check()?;
        dates.extend(
            chunk
                .iter()
                .copied()
                .filter(|date| opposite.binary_search(date).is_err()),
        );
    }
    normalize_dates(dates)
}

/// Owns a trading-day predicate and positive annualization basis.
///
/// Defaults to [`Self::weekdays`] with a 261-day basis.
/// All instances support shared concurrent reads. Custom predicates must return the same
/// answer for each date throughout the lifetime of the calendar and every clone, and be
/// safe for concurrent invocation; query order/count is unspecified. Reading a clock or
/// shared mutable state that changes these answers violates this contract, including
/// changes between operations. Amend calendars with [`Self::custom`] or create a new
/// predicate from an owned, immutable snapshot; contracts retain their original calendar.
/// Clones retain ownership of predicates and overrides. Overrides compare by base,
/// normalized date lists and annualization basis; empty overrides retain the base kind.
/// Predicate calendars compare by shared predicate identity, not by evaluating their
/// behavior; built-in calendars compare by kind. See [`Self::custom`] for overrides.
#[derive(Clone)]
pub struct TradingCalendar {
    kind: CalendarKind,
    basis: i32,
}

impl Default for TradingCalendar {
    fn default() -> Self {
        Self::weekdays()
    }
}

/// Returns the calendar kind for display, or `None` for a user-defined predicate.
pub fn calendar_kind_name(calendar: &TradingCalendar) -> Option<&'static str> {
    match calendar.kind {
        CalendarKind::AllDays => Some("all_days"),
        CalendarKind::Weekdays => Some("weekdays"),
        CalendarKind::Sse => Some("sse"),
        CalendarKind::Overrides(_) => Some("overrides"),
        CalendarKind::Predicate(_) => None,
    }
}

impl fmt::Debug for TradingCalendar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = calendar_kind_name(self).unwrap_or("custom");
        f.debug_struct("TradingCalendar")
            .field("kind", &kind)
            .field("basis", &self.basis)
            .finish()
    }
}

impl PartialEq for TradingCalendar {
    fn eq(&self, other: &Self) -> bool {
        self.basis == other.basis
            && match (&self.kind, &other.kind) {
                (CalendarKind::Predicate(left), CalendarKind::Predicate(right)) => {
                    Arc::ptr_eq(left, right)
                }
                (CalendarKind::Overrides(left), CalendarKind::Overrides(right)) => left == right,
                (left, right) => std::mem::discriminant(left) == std::mem::discriminant(right),
            }
    }
}
impl Eq for TradingCalendar {}

impl TradingCalendar {
    pub(crate) fn hash_key(&self, state: &mut impl Hasher) -> Result<()> {
        self.basis.hash(state);
        std::mem::discriminant(&self.kind).hash(state);
        match &self.kind {
            CalendarKind::Predicate(predicate) => Arc::as_ptr(predicate).cast::<()>().hash(state),
            CalendarKind::Overrides(overrides) => {
                overrides.base.hash_key(state)?;
                for dates in [&overrides.closed, &overrides.open] {
                    dates.len().hash(state);
                    for chunk in dates.chunks(1024) {
                        crate::cancellation::check()?;
                        for &date in chunk {
                            date_key(date).hash(state);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn shares_trading_days(&self, other: &Self) -> bool {
        match (&self.kind, &other.kind) {
            (CalendarKind::Predicate(left), CalendarKind::Predicate(right)) => {
                Arc::ptr_eq(left, right)
            }
            (CalendarKind::Overrides(left), CalendarKind::Overrides(right)) => {
                Arc::ptr_eq(left, right)
            }
            (left, right) => std::mem::discriminant(left) == std::mem::discriminant(right),
        }
    }

    /// Creates a calendar with every date open and a 365-day basis.
    ///
    /// See [`Self::adjust`] for calendar usage.
    pub fn all_days() -> Self {
        Self {
            kind: CalendarKind::AllDays,
            basis: 365,
        }
    }

    /// Creates a Monday-through-Friday calendar with a 261-day basis.
    ///
    /// Ignores holidays; see [`Self::adjust`] for calendar usage.
    pub fn weekdays() -> Self {
        Self {
            kind: CalendarKind::Weekdays,
            basis: 261,
        }
    }

    /// Creates a Shanghai Stock Exchange (SSE) calendar with a 243-day basis.
    ///
    /// Includes weekday closures for 1991 through 2099; uses weekdays outside
    /// that range. Closures beyond the recorded XSHG history
    /// are forecasts that omit ad-hoc closures. Regenerate the bundled table with
    /// `tools/generate_sse_calendar.py` as upstream history grows.
    /// See [`Self::adjust`] for calendar usage.
    pub fn sse() -> Self {
        Self {
            kind: CalendarKind::Sse,
            basis: 243,
        }
    }

    /// Creates a calendar from an owned predicate and positive annualization basis.
    ///
    /// The predicate must satisfy [`TradingCalendar`]'s lifetime-stability and concurrency contract.
    /// Predicate panics propagate when the calendar is queried.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for a nonpositive basis.
    /// See [`Self::custom`] for date overrides without a custom predicate.
    ///
    /// # Examples
    ///
    /// Creates a predicate calendar for a fixed holiday and derives a calendar with an override.
    ///
    /// ```rust
    /// use kiyosi::{Date, TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let holiday = Date::new(2025, 1, 1)?;
    /// let calendar = TradingCalendar::new(move |date| date != holiday, 365)?;
    /// let additional_holiday = Date::new(2025, 1, 2)?;
    /// let amended = TradingCalendar::custom(
    ///     calendar.clone(), vec![additional_holiday], vec![], None)?;
    /// assert!(!calendar.is_trading_day(holiday));
    /// assert!(calendar.is_trading_day(additional_holiday));
    /// assert!(!amended.is_trading_day(additional_holiday));
    /// # Ok(()) }
    /// ```
    pub fn new(
        predicate: impl Fn(Date) -> bool + Send + Sync + 'static,
        basis: i32,
    ) -> Result<Self> {
        if basis <= 0 {
            return Err(Error::InvalidInput(
                "annual trading-day count must be positive".into(),
            ));
        }
        Ok(Self {
            kind: CalendarKind::Predicate(Arc::new(predicate)),
            basis,
        })
    }

    /// Creates a calendar with owned open/closed overrides on a base calendar.
    ///
    /// Override dates may be unsorted or repeated. The basis defaults to the base's
    /// value and is never recalculated from the overrides. The base is consumed.
    /// Equivalent normalized overrides on equal bases compare equal. Empty overrides
    /// preserve the base's kind, including when changing only its annualization basis.
    /// Amendments merge into one override layer; new choices take precedence on each date.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for dates present in both override lists,
    /// then for a nonpositive basis. Cancellation returns [`Error::Io`] with
    /// [`std::io::ErrorKind::Interrupted`]. See [`Self::new`] for an override example.
    pub fn custom(
        mut base: Self,
        mut closed: Vec<Date>,
        mut open: Vec<Date>,
        basis: Option<i32>,
    ) -> Result<Self> {
        normalize_dates(&mut closed)?;
        normalize_dates(&mut open)?;
        for chunk in closed.chunks(1024) {
            crate::cancellation::check()?;
            if chunk.iter().any(|date| open.binary_search(date).is_ok()) {
                return Err(Error::InvalidInput(
                    "override date is both open and closed".into(),
                ));
            }
        }
        let basis = basis.unwrap_or(base.basis);
        if basis <= 0 {
            return Err(Error::InvalidInput(
                "annual trading-day count must be positive".into(),
            ));
        }
        if closed.is_empty() && open.is_empty() {
            return Ok(Self { basis, ..base });
        }
        if let Some((underlying, previous_closed, previous_open)) = base.overrides() {
            merge_overrides(&mut closed, previous_closed, &open)?;
            merge_overrides(&mut open, previous_open, &closed)?;
            base = underlying.clone();
        }
        let effective = if matches!(base.kind, CalendarKind::Predicate(_)) {
            None
        } else {
            let mut effective = [Vec::new(), Vec::new()];
            for ((dates, opens), output) in [(&closed, false), (&open, true)]
                .into_iter()
                .zip(&mut effective)
            {
                for chunk in dates.chunks(1024) {
                    crate::cancellation::check()?;
                    output.extend(
                        chunk
                            .iter()
                            .copied()
                            .filter(|&date| base.is_trading_day(date) != opens),
                    );
                }
            }
            Some(effective)
        };
        Ok(Self {
            kind: CalendarKind::Overrides(Arc::new(CalendarOverrides {
                base,
                closed: closed.into_boxed_slice(),
                open: open.into_boxed_slice(),
                effective,
            })),
            basis,
        })
    }

    /// Borrows the underlying base calendar and merged date overrides, if present.
    ///
    /// Built-in and predicate calendars return `None`. See [`Self::custom`] for construction.
    pub fn overrides(&self) -> Option<(&Self, &[Date], &[Date])> {
        match &self.kind {
            CalendarKind::Overrides(overrides) => {
                Some((&overrides.base, &overrides.closed, &overrides.open))
            }
            _ => None,
        }
    }

    /// Returns the positive annualization basis; see [`Self::weekdays`].
    pub fn trading_days_per_year(&self) -> i32 {
        self.basis
    }

    /// Tests a validated supported date. Weekend opening overrides are allowed.
    ///
    /// See [`Self::adjust`] for a weekday-calendar example.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom predicate supplied to [`Self::new`].
    pub fn is_trading_day(&self, date: Date) -> bool {
        match &self.kind {
            CalendarKind::AllDays => true,
            CalendarKind::Weekdays => date.is_weekday(),
            CalendarKind::Sse => {
                date.is_weekday() && SSE_HOLIDAYS.binary_search(&date_key(date)).is_err()
            }
            CalendarKind::Predicate(predicate) => predicate(date),
            CalendarKind::Overrides(overrides) => {
                overrides.closed.binary_search(&date).is_err()
                    && (overrides.open.binary_search(&date).is_ok()
                        || overrides.base.is_trading_day(date))
            }
        }
    }

    /// Returns the nearest trading date in the selected direction, including `nominal`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] if no trading date exists before reaching
    /// the supported date-range boundary. Cancellation returns [`Error::Io`]
    /// with [`std::io::ErrorKind::Interrupted`].
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom predicate supplied to [`Self::new`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{BusinessDayConvention, Date, TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let calendar = TradingCalendar::weekdays();
    /// let saturday = Date::new(2025, 1, 4)?;
    /// assert_eq!(calendar.adjust(saturday, BusinessDayConvention::Following)?,
    ///     Date::new(2025, 1, 6)?);
    /// # Ok(()) }
    /// ```
    pub fn adjust(&self, nominal: Date, convention: BusinessDayConvention) -> Result<Date> {
        let direction = match convention {
            BusinessDayConvention::Following => 1,
            BusinessDayConvention::Preceding => -1,
        };
        let mut date = nominal;
        loop {
            crate::cancellation::check()?;
            if self.is_trading_day(date) {
                return Ok(date);
            }
            date = date.add_days(direction)?;
        }
    }

    /// Counts trading dates in `[start, end)`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for reversed ranges. Cancellation returns
    /// [`Error::Io`] with [`std::io::ErrorKind::Interrupted`].
    /// See [`Self::adjust`] for calendar setup.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom predicate supplied to [`Self::new`].
    pub fn trading_days_between(&self, start: Date, end: Date) -> Result<i32> {
        validate_range(start, end)?;
        let days = i32::try_from(start.days_until(end)).expect("the supported date range fits i32");
        if days == 0 {
            return Ok(0);
        }
        crate::cancellation::check()?;
        match &self.kind {
            CalendarKind::AllDays => return Ok(days),
            CalendarKind::Weekdays => return weekdays_between(end, days),
            CalendarKind::Sse => {
                return Ok(weekdays_between(end, days)?
                    - count_between(SSE_HOLIDAYS, date_key(start), date_key(end)));
            }
            CalendarKind::Overrides(overrides) => {
                if let Some([closed, open]) = &overrides.effective {
                    return Ok(overrides.base.trading_days_between(start, end)?
                        - count_between(closed, start, end)
                        + count_between(open, start, end));
                }
            }
            CalendarKind::Predicate(_) => {}
        }
        let mut date = start;
        let mut count = 0;
        while date < end {
            crate::cancellation::check()?;
            count += i32::from(self.is_trading_day(date));
            date = date.add_days(1)?;
        }
        Ok(count)
    }

    /// Returns the trading-day count over `[start, end)` divided by the basis.
    ///
    /// # Errors
    ///
    /// Propagates [`Self::trading_days_between`] errors.
    /// See [`Self::adjust`] for calendar setup.
    ///
    /// # Panics
    ///
    /// Propagates panics from a custom predicate supplied to [`Self::new`].
    pub fn trading_year_fraction(&self, start: Date, end: Date) -> Result<f64> {
        Ok(f64::from(self.trading_days_between(start, end)?) / f64::from(self.basis))
    }

    pub(crate) fn transitions(
        &self,
        start: Timestamp,
        end: Timestamp,
        mut open: bool,
    ) -> Result<Vec<Timestamp>> {
        let mut date = start.date();
        if open && matches!(self.kind, CalendarKind::AllDays) {
            if date < end.date() {
                crate::cancellation::check()?;
            }
            return Ok(Vec::new());
        }
        let mut times = Vec::new();
        while date < end.date() {
            crate::cancellation::check()?;
            date = date.add_days(1)?;
            let time = date.start_of_day();
            if time == end {
                break;
            }
            let next_open = self.is_trading_day(date);
            if next_open != open {
                times.push(time);
            }
            open = next_open;
        }
        Ok(times)
    }
}

pub(crate) fn validate_range(start: Date, end: Date) -> Result<()> {
    if end < start {
        return Err(Error::InvalidInput("range end precedes start".into()));
    }
    Ok(())
}

#[expect(
    clippy::unreadable_literal,
    reason = "generated calendar data uses compact YYYYMMDD integers"
)]
const SSE_HOLIDAYS: &[i32] = include!("sse_holidays.rs");
