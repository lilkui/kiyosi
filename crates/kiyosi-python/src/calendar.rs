use crate::conversions::{date, distinct_dates, integer, python_date};
use crate::error::domain;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDate;

pub(crate) fn run_date_scan<T: Send>(
    py: Python<'_>,
    count: u64,
    operation: impl FnOnce() -> kiyosi::Result<T> + Send,
) -> PyResult<T> {
    if count > 1024 {
        domain(crate::cancellation::run(py, operation)?)
    } else {
        domain(operation())
    }
}

pub(crate) fn explicit_calendar(
    value: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<kiyosi::TradingCalendar>> {
    match value {
        Some(value) => Ok(Some(value.extract::<TradingCalendar>()?.0)),
        None => Ok(None),
    }
}

pub(crate) fn observation_calendar(
    calendar: Option<&Bound<'_, PyAny>>,
    observations: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<kiyosi::TradingCalendar>> {
    if calendar.is_some() {
        return explicit_calendar(calendar);
    }
    Ok(observations
        .and_then(|value| {
            value
                .extract::<PyRef<'_, crate::schedule::ObservationSchedule>>()
                .ok()
        })
        .map(|schedule| schedule.0.calendar().clone()))
}

/// Trading calendar with a fixed annualization basis.
///
/// Notes
/// -----
/// Use the calendar factory functions to construct instances. Calendars with
/// equal bases, normalized overrides and annualization bases compare equal.
/// Empty overrides retain the base calendar's kind.
/// Long searches and date counts release the GIL and poll Python signals.
///
#[pyclass(frozen, eq, from_py_object, module = "kiyosi._native")]
#[derive(Clone, Default, PartialEq)]
pub(crate) struct TradingCalendar(pub(crate) kiyosi::TradingCalendar);

#[pymethods]
impl TradingCalendar {
    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        crate::representation::calendar(slf.py(), &slf.borrow().0)
    }

    /// Return the positive calendar annualization basis.
    #[getter]
    fn trading_days_per_year(&self) -> i32 {
        self.0.trading_days_per_year()
    }

    /// Return whether a date is open in this calendar.
    ///
    /// Parameters
    /// ----------
    /// value : datetime.date
    ///     Date to test; datetime values are not accepted.
    ///
    /// Returns
    /// -------
    /// bool
    ///     Whether the date is a trading day, including explicit overrides.
    ///
    fn is_trading_day(&self, value: &Bound<'_, PyAny>) -> PyResult<bool> {
        Ok(self.0.is_trading_day(date(value)?))
    }

    /// Find a trading date in the selected direction, including the input date.
    ///
    /// Parameters
    /// ----------
    /// nominal : datetime.date
    ///     Unadjusted date.
    /// convention : {'following', 'preceding'}
    ///     Direction to search.
    ///
    /// Returns
    /// -------
    /// datetime.date
    ///     First trading date encountered.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If the Rust core's supported date range is exhausted.
    /// ValueError
    ///     If the resulting date is outside Python's years 1 through 9999. For
    ///     example, preceding adjustment of a closed datetime.date.min cannot be
    ///     converted back to a Python date.
    ///
    fn adjust<'py>(
        &self,
        py: Python<'py>,
        nominal: &Bound<'_, PyAny>,
        convention: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyDate>> {
        let nominal = date(nominal)?;
        let convention = match convention.extract::<&str>()? {
            "following" => kiyosi::BusinessDayConvention::Following,
            "preceding" => kiyosi::BusinessDayConvention::Preceding,
            _ => {
                return Err(PyValueError::new_err(
                    "convention must be following or preceding",
                ));
            }
        };
        let closed = self.0.overrides().map_or(0, |(_, dates, _)| dates.len());
        let adjusted = run_date_scan(py, closed as u64, || self.0.adjust(nominal, convention))?;
        python_date(py, adjusted)
    }

    /// Count trading dates in the half-open interval [start, end).
    ///
    /// Parameters
    /// ----------
    /// start, end : datetime.date
    ///     Ordered interval endpoints.
    ///
    /// Returns
    /// -------
    /// int
    ///     Number of trading dates.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If end precedes start.
    ///
    fn trading_days_between(
        &self,
        py: Python<'_>,
        start: &Bound<'_, PyAny>,
        end: &Bound<'_, PyAny>,
    ) -> PyResult<i32> {
        let (start, end) = (date(start)?, date(end)?);
        py.check_signals()?;
        domain(self.0.trading_days_between(start, end))
    }

    /// Return trading-day count divided by the calendar annualization basis.
    ///
    /// Parameters
    /// ----------
    /// start, end : datetime.date
    ///     Ordered endpoints of the half-open interval [start, end).
    ///
    /// Returns
    /// -------
    /// float
    ///     Trading-year fraction.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If end precedes start.
    ///
    fn trading_year_fraction(
        &self,
        py: Python<'_>,
        start: &Bound<'_, PyAny>,
        end: &Bound<'_, PyAny>,
    ) -> PyResult<f64> {
        let (start, end) = (date(start)?, date(end)?);
        py.check_signals()?;
        domain(self.0.trading_year_fraction(start, end))
    }

    /// Create a Monday-through-Friday calendar with a 261-day basis.
    ///
    /// Returns
    /// -------
    /// TradingCalendar
    ///     Calendar with the stated annualization basis.
    ///
    #[staticmethod]
    fn weekdays() -> TradingCalendar {
        TradingCalendar::default()
    }

    /// Create a calendar with every date open and a 365-day basis.
    ///
    /// Returns
    /// -------
    /// TradingCalendar
    ///     Calendar with the stated annualization basis.
    ///
    #[staticmethod]
    fn all_days() -> TradingCalendar {
        TradingCalendar(kiyosi::TradingCalendar::all_days())
    }

    /// Create a Shanghai Stock Exchange (SSE) calendar with a 243-day basis.
    ///
    /// Returns
    /// -------
    /// TradingCalendar
    ///     Calendar with the stated annualization basis.
    ///
    /// Notes
    /// -----
    /// Uses recorded and forecast weekday closures for 1991-2099, and weekdays
    /// outside that range. Forecasts omit ad-hoc closures.
    ///
    #[staticmethod]
    fn sse() -> TradingCalendar {
        TradingCalendar(kiyosi::TradingCalendar::sse())
    }

    /// Derive a calendar from a base calendar and open and closed date overrides.
    ///
    /// Parameters
    /// ----------
    /// base : TradingCalendar
    ///     Base calendar.
    /// closed_dates : iterable of date, optional
    ///     Dates forced closed; duplicates and unsorted input are accepted.
    /// open_dates : iterable of date, optional
    ///     Dates forced open, including weekends; must not also be closed.
    /// trading_days_per_year : int or None, optional
    ///     Positive annualization basis, or None to retain the base basis.
    ///
    /// Returns
    /// -------
    /// TradingCalendar
    ///     Calendar with normalized overrides and the selected annualization
    ///     basis.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If a date is both open and closed, or the annualization basis is
    ///     nonpositive.
    ///
    /// Notes
    /// -----
    /// Date conversion polls Python signals. Large override merges release the GIL
    /// and poll Python signals during normalization.
    ///
    #[staticmethod]
    #[pyo3(signature = (*, base, closed_dates=Vec::new(), open_dates=Vec::new(), trading_days_per_year=None))]
    fn custom(
        py: Python<'_>,
        base: &TradingCalendar,
        #[pyo3(from_py_with = distinct_dates)] closed_dates: Vec<kiyosi::Date>,
        #[pyo3(from_py_with = distinct_dates)] open_dates: Vec<kiyosi::Date>,
        trading_days_per_year: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<TradingCalendar> {
        let basis = trading_days_per_year.map(integer).transpose()?;
        let mut count = closed_dates.len() + open_dates.len();
        if count != 0 {
            if let Some((_, closed, open)) = base.0.overrides() {
                count += closed.len() + open.len();
            }
        }
        run_date_scan(py, count as u64, || {
            kiyosi::TradingCalendar::custom(base.0.clone(), closed_dates, open_dates, basis)
        })
        .map(TradingCalendar)
    }
}

pub(crate) fn builtin_name(calendar: &kiyosi::TradingCalendar) -> PyResult<&'static str> {
    for (name, builtin) in [
        ("weekdays", kiyosi::TradingCalendar::weekdays()),
        ("all_days", kiyosi::TradingCalendar::all_days()),
        ("sse", kiyosi::TradingCalendar::sse()),
    ] {
        let adjusted = domain(kiyosi::TradingCalendar::custom(
            builtin,
            vec![],
            vec![],
            Some(calendar.trading_days_per_year()),
        ))?;
        if *calendar == adjusted {
            return Ok(name);
        }
    }
    Err(pyo3::exceptions::PyTypeError::new_err(
        "predicate calendars have no Python representation",
    ))
}
