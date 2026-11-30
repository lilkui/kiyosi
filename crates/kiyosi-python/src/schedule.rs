use crate::calendar::{TradingCalendar, explicit_calendar, run_date_scan};
use crate::conversions::{integer, integer_index, python_timestamp, python_timestamps, timestamp};
use crate::error::domain;
use kiyosi::binding_support::{
    barrier_monitoring::requires_calendar_scan, reuse_observation_schedule,
};
use pyo3::exceptions::{PyIndexError, PyOverflowError, PyTypeError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PySlice, PyTuple};

/// Ordered observation times with sequence access.
///
/// Parameters
/// ----------
/// times : iterable of datetime.datetime
///     Strictly increasing observation timestamps; empty input is valid.
/// start_time, end_time : datetime.datetime
///     Inclusive validation bounds, with start_time at or before end_time.
/// calendar : TradingCalendar, optional
///     Calendar used to validate each observation date. Omission or Ellipsis
///     inherits times.calendar for an ObservationSchedule, otherwise weekdays.
///
/// Raises
/// ------
/// InvalidInputError
///     If life bounds are reversed, the count exceeds 4,194,304, times are
///     unordered or outside life, or an observation date is closed.
///
/// Notes
/// -----
/// Construct from explicit times, or use fixed_interval or monthly. Bounds and calendar validate the input; the schedule owns
/// its times and calendar. The times property returns a
/// copy; forward and reverse iteration retrieve timestamps lazily and retain
/// the schedule owner. Integer indexing accepts
/// negative indices, rejects bool, and raises IndexError outside the sequence.
/// Slices return independent schedules with the same calendar. Decreasing
/// selections raise InvalidInputError. Slice bounds and steps accept integers
/// excluding bool; a zero step raises ValueError. len(schedule) counts observations.
/// Long validation and slicing release the GIL and poll Python signals.
///
#[pyclass(frozen, eq, module = "kiyosi._native")]
#[derive(Clone, PartialEq)]
pub(crate) struct ObservationSchedule(pub(crate) kiyosi::ObservationSchedule);

#[pymethods]
impl ObservationSchedule {
    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        {
            let value = slf.borrow();
            Ok(format!(
                "ObservationSchedule(times={}, calendar={})",
                crate::representation::times(slf.py(), value.0.times())?,
                crate::representation::calendar(slf.py(), value.0.calendar())?
            ))
        }
    }

    #[new]
    #[pyo3(signature = (*, times, start_time, end_time, calendar=crate::conversions::OMITTED))]
    fn new(
        py: Python<'_>,
        times: &Bound<'_, PyAny>,
        start_time: &Bound<'_, PyAny>,
        end_time: &Bound<'_, PyAny>,
        #[pyo3(from_py_with = crate::conversions::supplied)] calendar: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let (start, end) = (timestamp(start_time)?, timestamp(end_time)?);
        if let Ok(schedule) = times.extract::<PyRef<'_, Self>>() {
            let schedule = domain(reuse_observation_schedule(
                schedule.0.clone(),
                start,
                end,
                None,
            ))?;
            let Some(calendar) = explicit_calendar(calendar)? else {
                return Ok(Self(schedule));
            };
            let work = if requires_calendar_scan(&schedule, &calendar) {
                schedule.len() as u64
            } else {
                0
            };
            return run_date_scan(py, work, || {
                reuse_observation_schedule(schedule, start, end, Some(calendar))
            })
            .map(Self);
        }
        let observations = crate::conversions::schedule_timestamps(times, start, end)?;
        let calendar = explicit_calendar(calendar)?.unwrap_or_default();
        run_date_scan(py, observations.len() as u64, || {
            kiyosi::ObservationSchedule::new(observations, start, end, &calendar)
        })
        .map(Self)
    }

    /// Return an owned copy of the calendar used to validate the schedule.
    #[getter]
    fn calendar(&self) -> TradingCalendar {
        TradingCalendar(self.0.calendar().clone())
    }

    /// Return a copy of the strictly ordered observation times.
    #[getter]
    fn times<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        python_timestamps(py, self.0.times())
    }
    fn __len__(&self) -> usize {
        self.0.len()
    }
    fn __reversed__<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyAny>> {
        let builtins = slf.py().import("builtins")?;
        let indices = builtins.call_method1("range", (slf.borrow().0.len(),))?;
        let indices = builtins.call_method1("reversed", (indices,))?;
        builtins.call_method1("map", (slf.getattr("__getitem__")?, indices))
    }
    fn __getitem__<'py>(
        &self,
        py: Python<'py>,
        index: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if let Ok(slice) = index.cast::<PySlice>() {
            for name in ["start", "stop", "step"] {
                if slice.getattr(name)?.is_instance_of::<PyBool>() {
                    return Err(PyTypeError::new_err("expected an integer, excluding bool"));
                }
            }
            let length = isize::try_from(self.0.len())
                .map_err(|_| PyOverflowError::new_err("schedule is too long to slice"))?;
            let indices = slice.indices(length)?;
            if indices.step < 0 && indices.slicelength > 1 {
                return Err(crate::error::InvalidInputError::new_err(
                    "observation times must be ordered and within life bounds",
                ));
            }
            if indices.slicelength == self.0.len()
                && (indices.step == 1 || indices.slicelength <= 1)
            {
                return Ok(Py::new(py, self.clone())?.into_bound(py).into_any());
            }
            let result = run_date_scan(py, indices.slicelength as u64, || {
                let mut times = Vec::with_capacity(indices.slicelength);
                let mut position = indices.start;
                for _ in 0..indices.slicelength {
                    times.push(self.0.times()[position.unsigned_abs()]);
                    position = position.saturating_add(indices.step);
                }
                kiyosi::ObservationSchedule::new(
                    times,
                    self.0.times()[0],
                    self.0.times()[self.0.len() - 1],
                    self.0.calendar(),
                )
            })?;
            return Ok(Py::new(py, Self(result))?.into_bound(py).into_any());
        }
        let index = integer_index(index)?;
        let index = index.extract::<isize>().map_err(|error| {
            if error.is_instance_of::<PyOverflowError>(py) {
                PyIndexError::new_err("schedule index out of range")
            } else {
                error
            }
        })?;
        let index = if index < 0 {
            self.0.len().checked_add_signed(index)
        } else {
            Some(index.unsigned_abs())
        };
        let timestamp = index
            .and_then(|index| self.0.times().get(index))
            .ok_or_else(|| PyIndexError::new_err("schedule index out of range"))?;
        python_timestamp(py, *timestamp)
    }
    fn __iter__<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyAny>> {
        let builtins = slf.py().import("builtins")?;
        let indices = builtins.call_method1("range", (slf.borrow().0.len(),))?;
        builtins.call_method1("map", (slf.getattr("__getitem__")?, indices))
    }

    /// Create adjusted observations at positive fixed calendar-day intervals.
    ///
    /// Parameters
    /// ----------
    /// start_time : datetime.datetime
    ///     First timestamp of the interval.
    /// end_time : datetime.datetime
    ///     Last timestamp of the interval.
    /// interval_days : int
    ///     Positive calendar-day spacing of unadjusted observations, up to 2**63 - 1.
    /// observation_clock_time : datetime.time
    ///     Required observation time of day, without timezone information.
    /// calendar : TradingCalendar, optional
    ///     Trading calendar. Defaults to weekdays with a 261-day basis.
    ///
    /// Returns
    /// -------
    /// ObservationSchedule
    ///     Ordered observation times and their validation calendar.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If end_time precedes start_time, interval_days is nonpositive, or
    ///     the schedule exceeds 4,194,304 observations.
    /// TypeError
    ///     If interval_days is not an integer or is bool.
    /// OverflowError
    ///     If interval_days is outside the signed 64-bit range.
    ///
    /// Notes
    /// -----
    /// Exclude start_time and include candidates through end_time. Following
    /// adjustment merges collisions and stops before crossing ``end_time``;
    /// ``end_time`` need not appear.
    /// Long scans release the GIL and poll Python signals.
    ///
    #[staticmethod]
    #[pyo3(signature = (*, start_time, end_time, interval_days, observation_clock_time, calendar=TradingCalendar::default()))]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "PyO3 extracts an owned calendar and supplies its default"
    )]
    fn fixed_interval(
        py: Python<'_>,
        start_time: &Bound<'_, PyAny>,
        end_time: &Bound<'_, PyAny>,
        interval_days: &Bound<'_, PyAny>,
        observation_clock_time: &Bound<'_, PyAny>,
        calendar: TradingCalendar,
    ) -> PyResult<ObservationSchedule> {
        let start_time = timestamp(start_time)?;
        let end_time = timestamp(end_time)?;
        let interval_days = integer_index(interval_days)?.extract::<i64>()?;
        let clock = crate::conversions::clock_time(observation_clock_time)?;
        run_date_scan(
            py,
            start_time.date().days_until(end_time.date()).unsigned_abs(),
            || {
                kiyosi::ObservationSchedule::fixed_interval(
                    start_time,
                    end_time,
                    interval_days,
                    &calendar.0,
                    clock,
                )
            },
        )
        .map(ObservationSchedule)
    }

    /// Create monthly observations anchored to the start_time day.
    ///
    /// Parameters
    /// ----------
    /// start_time : datetime.datetime
    ///     First timestamp of the interval.
    /// end_time : datetime.datetime
    ///     Last timestamp of the interval.
    /// first_observation_month : int
    ///     Positive month offset from start_time to the first observation.
    /// observation_clock_time : datetime.time
    ///     Required observation time of day, without timezone information.
    /// calendar : TradingCalendar, optional
    ///     Trading calendar. Defaults to weekdays with a 261-day basis.
    ///
    /// Returns
    /// -------
    /// ObservationSchedule
    ///     Ordered observation times and their validation calendar.
    ///
    /// Raises
    /// ------
    /// InvalidInputError
    ///     If end_time precedes start_time, first_observation_month is
    ///     nonpositive, or the schedule exceeds 4,194,304 observations.
    ///
    /// Notes
    /// -----
    /// Clamp each candidate to its month end while retaining the original
    /// starting-day anchor for later months. Exclude start_time and include
    /// candidates through end_time. Following adjustment merges collisions and
    /// stops before crossing ``end_time``; ``end_time`` need not appear.
    /// Long scans release the GIL and poll Python signals.
    ///
    #[staticmethod]
    #[pyo3(signature = (*, start_time, end_time, first_observation_month, observation_clock_time, calendar=TradingCalendar::default()))]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "PyO3 extracts an owned calendar and supplies its default"
    )]
    fn monthly(
        py: Python<'_>,
        start_time: &Bound<'_, PyAny>,
        end_time: &Bound<'_, PyAny>,
        first_observation_month: &Bound<'_, PyAny>,
        observation_clock_time: &Bound<'_, PyAny>,
        calendar: TradingCalendar,
    ) -> PyResult<ObservationSchedule> {
        let (start, end) = (timestamp(start_time)?, timestamp(end_time)?);
        let first_month = integer(first_observation_month)?;
        let clock = crate::conversions::clock_time(observation_clock_time)?;
        run_date_scan(
            py,
            start.date().days_until(end.date()).unsigned_abs(),
            || kiyosi::ObservationSchedule::monthly(start, end, first_month, &calendar.0, clock),
        )
        .map(ObservationSchedule)
    }
}
