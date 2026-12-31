macro_rules! construct_with_monitoring {
    ($py:expr, $terms:ident, $schedule:expr, $calendar:expr, $constructor:ident $(, $payoff:expr)?) => {{
        let (schedule, times) = $crate::conversions::monitoring_schedule(
            $schedule,
            $terms.effective_time,
            $terms.expiry_time,
        )?;
        $terms.observation_schedule = schedule.flatten();
        $terms.calendar = $crate::calendar::explicit_calendar($calendar)?;
        let work = $crate::instruments::monitoring_work(
            $terms.observation_schedule.as_ref(),
            times.as_deref(),
            $terms.calendar.as_ref(),
        );
        $crate::calendar::run_date_scan($py, work, || {
            kiyosi::binding_support::barrier_monitoring::$constructor($terms, times $(, $payoff)?)
        })
    }};
}

macro_rules! replacement_schedule {
    ($slf:ident, $value:ident, $start:ident, $end:ident, $times:ident) => {{
        let (schedule, raw_times) = $crate::conversions::monitoring_schedule(
            $value,
            $start.unwrap_or_else(|| $slf.0.effective_time()),
            $end.unwrap_or_else(|| $slf.0.expiry_time()),
        )?;
        $times = raw_times;
        schedule
    }};
}

fn monitoring_work(
    schedule: Option<&kiyosi::ObservationSchedule>,
    times: Option<&[kiyosi::Timestamp]>,
    calendar: Option<&kiyosi::TradingCalendar>,
) -> u64 {
    times.map_or_else(
        || match schedule.zip(calendar) {
            Some((schedule, calendar))
                if kiyosi::binding_support::barrier_monitoring::requires_calendar_scan(
                    schedule, calendar,
                ) =>
            {
                schedule.len()
            }
            _ => 0,
        },
        <[kiyosi::Timestamp]>::len,
    ) as u64
}

macro_rules! monitoring_properties {
    // Signature order differs from conversion order to preserve boundary failures.
    ($name:ident,
     @replace $changes:ident, $replace:ident [$($parameter:ident),+] |$slf:ident|
     |$times:ident, $start:ident, $end:ident| {$($field:ident: $value:expr),+ $(,)?}
     [$(#[$replacement_doc:meta])*],
     $($extra:item),* $(,)?) => {
        impl $name {
            fn replace_monitoring(
                &self,
                py: pyo3::Python<'_>,
                changes: kiyosi::$changes,
                times: Option<Vec<kiyosi::Timestamp>>,
            ) -> pyo3::PyResult<Self> {
                let schedule = changes.observation_schedule.as_ref().map_or_else(
                    || self.0.observation_schedule(),
                    Option::as_ref,
                );
                let work = $crate::instruments::monitoring_work(
                    schedule,
                    times.as_deref(),
                    changes.calendar.as_ref(),
                );
                $crate::calendar::run_date_scan(py, work, || {
                    kiyosi::binding_support::barrier_monitoring::$replace(&self.0, changes, times)
                })
                .map(Self)
            }
        }

        value_methods!(@documented $name, $changes, [$($parameter),+], |$slf|
            {$($field: $value),+}, [$(#[$replacement_doc])*], {
            $($extra)*

            fn __repr__(slf: &pyo3::Bound<'_, Self>) -> pyo3::PyResult<String> {
                let value = slf.borrow();
                let py = slf.py();
                crate::representation::format(slf.as_any(), Self::_STATE_FIELDS, &[
                    ("calendar", crate::representation::calendar_preview(py, value.0.calendar())?),
                    ("observation_schedule", value.0.observation_schedule().map(|schedule| crate::representation::times(py, schedule.times())).transpose()?),
                ])
            }

            /// Return an owned copy of the contract's observation calendar.
            #[getter]
            fn calendar(&self) -> $crate::calendar::TradingCalendar {
                $crate::calendar::TradingCalendar(self.0.calendar().clone())
            }
            /// Return the inclusive contract start.
            #[getter]
            fn effective_time<'py>(
                &self,
                py: pyo3::Python<'py>,
            ) -> pyo3::PyResult<pyo3::Bound<'py, pyo3::types::PyAny>> {
                $crate::conversions::python_timestamp(py, self.0.effective_time())
            }
            /// Return the inclusive expiry time.
            #[getter]
            fn expiry_time<'py>(
                &self,
                py: pyo3::Python<'py>,
            ) -> pyo3::PyResult<pyo3::Bound<'py, pyo3::types::PyAny>> {
                $crate::conversions::python_timestamp(py, self.0.expiry_time())
            }
            /// Return continuous monitoring or observations on the supplied times.
            #[getter]
            fn observation_mode(&self) -> &'static str {
                match self.0.observation_schedule() {
                    None => "continuous",
                    Some(_) => "scheduled",
                }
            }
            /// Return an owned schedule, or None for continuous monitoring.
            #[getter]
            fn observation_schedule(&self) -> Option<$crate::schedule::ObservationSchedule> {
                self.0.observation_schedule().cloned().map($crate::schedule::ObservationSchedule)
            }
            /// Return a copy of the contractual observation times.
            #[getter]
            fn observation_times<'py>(
                &self,
                py: pyo3::Python<'py>,
            ) -> pyo3::PyResult<Option<pyo3::Bound<'py, pyo3::types::PyTuple>>> {
                self.0.observation_schedule().map(|schedule| {
                    $crate::conversions::python_timestamps(py, schedule.times())
                }).transpose()
            }
            /// Return strictly prior touch history, or None if unknown.
            #[getter]
            fn touch_state(&self) -> Option<&'static str> {
                self.0.touch_state().map(|s| match s {
                    kiyosi::BarrierTouchState::Untouched => "untouched",
                    kiyosi::BarrierTouchState::Touched => "touched",
                })
            }
        }, py => $name::replace_monitoring, $times, ($start, $end));
    };
}

pub(crate) mod accumulator;
pub(crate) mod american;
pub(crate) mod asian;
pub(crate) mod autocallable;
pub(crate) mod barrier;
pub(crate) mod binary_barrier;
pub(crate) mod digital;
pub(crate) mod double_barrier;
pub(crate) mod double_touch;
pub(crate) mod range_accrual;
pub(crate) mod vanilla;
