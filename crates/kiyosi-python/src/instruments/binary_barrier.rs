use crate::calendar::run_date_scan;
use crate::conversions::{direction, real, timestamp};
use crate::instruments::barrier;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

fn payoff(kind: &str, amount: Option<f64>) -> PyResult<kiyosi::BinaryPayoff> {
    match (kind, amount) {
        ("cash", Some(amount)) => Ok(kiyosi::BinaryPayoff::Cash(amount)),
        ("asset", None) => Ok(kiyosi::BinaryPayoff::Asset),
        ("cash", None) => Err(pyo3::exceptions::PyTypeError::new_err(
            "cash payoff requires payout",
        )),
        ("asset", Some(_)) => Err(pyo3::exceptions::PyTypeError::new_err(
            "asset payoff does not accept a cash payout",
        )),
        _ => Err(PyValueError::new_err("payoff_type must be cash or asset")),
    }
}

fn replace_payoff(
    current: Option<f64>,
    kind: Option<&Bound<'_, PyAny>>,
    amount: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<kiyosi::BinaryPayoff>> {
    if kind.is_none() && amount.is_none() {
        return Ok(None);
    }
    let kind = kind
        .map(PyAnyMethods::extract::<&str>)
        .transpose()?
        .unwrap_or(if current.is_some() { "cash" } else { "asset" });
    let amount = match amount {
        Some(value) if value.is_none() => None,
        Some(value) => Some(real(value)?),
        None if kind == "asset" => None,
        None => current,
    };
    payoff(kind, amount).map(Some)
}

/// Cash-or-nothing or asset-or-nothing option with barrier monitoring.
///
/// Parameters
/// ----------
/// option_type : {'call', 'put'}
///     Terminal payoff direction; strike equality pays zero.
/// strike : float
///     Positive finite terminal exercise price.
/// effective_time, expiry_time : datetime.datetime
///     Inclusive contract life.
/// barrier_level : float
///     Positive finite trigger level.
/// barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}
///     Trigger direction and knock-in or knock-out behavior.
/// payoff_type : {'cash', 'asset'}
///     Explicit settlement choice.
/// payout : float or None, optional
///     Positive cash amount required for cash settlement; absent for asset
///     settlement.
/// observation_schedule : ObservationSchedule or iterable of datetime.datetime or None, optional
///     Nonempty, strictly increasing times within life; None selects continuous monitoring.
/// touch_state : {'untouched', 'touched'} or None, optional
///     Strictly prior touch history; defaults to unknown.
/// calendar : TradingCalendar, optional
///     Explicit override. Omission or Ellipsis inherits a supplied
///     ObservationSchedule calendar. Otherwise, construction defaults to
///     weekdays and replacement defaults to the instance's calendar.
///
/// Raises
/// ------
/// InvalidInputError
///     If numeric terms, life, schedule or calendar compatibility are invalid.
///
/// Notes
/// -----
/// Barrier equality touches; terminal strike equality pays zero.
///
#[pyclass(frozen, eq, module = "kiyosi._native")]
#[derive(Clone, PartialEq)]
pub(crate) struct BinaryBarrierOption(pub kiyosi::BinaryBarrierOption);

/// Strike-free cash or asset one-touch or no-touch contract.
///
/// Parameters
/// ----------
/// effective_time, expiry_time : datetime.datetime
///     Inclusive contract life.
/// barrier_level : float
///     Positive finite trigger level; equality counts as a touch.
/// barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}
///     In selects one-touch; out selects no-touch. Up/down selects direction.
/// payoff_type : {'cash', 'asset'}
///     Explicit settlement choice.
/// payout : float or None, optional
///     Positive cash amount required for cash settlement; absent for asset
///     settlement.
/// settlement_timing : {'at_hit', 'at_expiry'}, optional
///     Defaults to expiry; at-hit settlement requires a one-touch.
/// observation_schedule : ObservationSchedule or iterable of datetime.datetime or None, optional
///     Nonempty, strictly increasing times within life; None selects continuous monitoring.
/// touch_state : {'untouched', 'touched'} or None, optional
///     Strictly prior touch history; defaults to unknown.
/// calendar : TradingCalendar, optional
///     Explicit override. Omission or Ellipsis inherits a supplied
///     ObservationSchedule calendar. Otherwise, construction defaults to
///     weekdays and replacement defaults to the instance's calendar.
///
/// Raises
/// ------
/// InvalidInputError
///     If numeric terms, life, monitoring or calendar terms are invalid, or
///     at-hit settlement is requested for a no-touch.
///
/// Notes
/// -----
/// Prior at-hit payments are settled. A current asset hit transfers spot;
/// a future continuous asset hit transfers the barrier amount.
///
#[pyclass(frozen, eq, module = "kiyosi._native")]
#[derive(Clone, PartialEq)]
pub(crate) struct TouchOption(pub kiyosi::TouchOption);

macro_rules! binary_properties {
    ($name:ident,
     @replace $changes:ident, $replace:ident $parameters:tt |$slf:ident| |$times:ident, $start:ident, $end:ident| $fields:tt $documentation:tt,
     $($extra:item),* $(,)?) => {
        monitoring_properties!(
            $name,
            @replace $changes, $replace $parameters |$slf| |$times, $start, $end| $fields $documentation,
            $($extra,)*
            /// Return positive finite trigger level; equality counts as a touch.
            #[getter]
            fn barrier_level(&self) -> f64 { self.0.barrier_level() },
            /// Return trigger direction and knock-in or knock-out behavior.
            #[getter]
            fn barrier_type(&self) -> &'static str {
                crate::conversions::barrier_type_name(self.0.barrier_type())
            },
            /// Return cash or asset settlement as a choice string.
            #[getter]
            fn payoff_type(&self) -> &'static str { if self.0.payout().is_some() { "cash" } else { "asset" } },
            /// Return the cash payout, or None for asset settlement.
            #[getter]
            fn payout(&self) -> Option<f64> { self.0.payout() },
        );
    };
}
binary_properties!(
    BinaryBarrierOption,
    @replace BinaryBarrierOptionChanges, replace_binary_barrier [option_type, strike, effective_time, expiry_time, barrier_level, barrier_type, observation_schedule, touch_state, payoff_type, payout, calendar] |self| |times, start, end| {
        calendar: crate::calendar::explicit_calendar(calendar)?,
        option_type: option_type.map(crate::conversions::direction).transpose()?,
        strike: strike.map(crate::conversions::real).transpose()?,
        effective_time: {
            start = effective_time.map(crate::conversions::timestamp).transpose()?;
            start
        },
        expiry_time: {
            end = expiry_time.map(crate::conversions::timestamp).transpose()?;
            end
        },
        barrier_level: barrier_level.map(crate::conversions::real).transpose()?,
        barrier_type: barrier_type.map(crate::instruments::barrier::kind).transpose()?,
        observation_schedule: {
            let (schedule, raw_times) = crate::conversions::monitoring_schedule(
                observation_schedule,
                start.unwrap_or_else(|| self.0.effective_time()),
                end.unwrap_or_else(|| self.0.expiry_time()),
            )?;
            times = raw_times;
            schedule
        },
        touch_state: touch_state.map(crate::instruments::barrier::history).transpose()?,
        payoff: replace_payoff(self.0.payout(), payoff_type, payout)?,
    }
    [
    /// Return a validated replacement.
    ///
    /// Omitted fields and fields set to Ellipsis default to the instance's values.
    ///
    /// Parameters
    /// ----------
    /// option_type : {'call', 'put'}, optional
    ///     Call or put payoff direction.
    /// strike : float, optional
    ///     Positive finite strike price.
    /// effective_time, expiry_time : datetime.datetime, optional
    ///     Inclusive contract start and expiry timestamps.
    /// barrier_level : float, optional
    ///     Positive finite trigger level; equality counts as a touch.
    /// barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}, optional
    ///     Barrier direction and knock-in or knock-out behavior.
    /// observation_schedule : ObservationSchedule or iterable of datetime.datetime or None, optional
    ///     The instance's monitoring is the default. None selects continuous monitoring.
    ///     A nonempty iterable selects scheduled monitoring.
    /// touch_state : {'untouched', 'touched'} or None, optional
    ///     Strictly prior touch history; None clears it to unknown.
    /// payoff_type : {'cash', 'asset'}, optional
    ///     Settlement kind, defaulting to the instance's kind.
    /// payout : float or None, optional
    ///     A cash payoff requires a cash amount. Select the settlement kind with payoff_type.
    /// calendar : TradingCalendar, optional
    ///     Explicit override. Omission or Ellipsis inherits a supplied
    ///     ObservationSchedule calendar. Otherwise, construction defaults to
    ///     weekdays and replacement defaults to the instance's calendar.
    ///
    /// Returns
    /// -------
    /// BinaryBarrierOption
    ///     Validated copy of the same class.
    ///
    /// Raises
    /// ------
    /// KiyosiError
    ///     If the resulting contract fails core validation.
    /// TypeError
    ///     If a representation or field name is invalid.
    ///
    ],
    #[new]
    #[pyo3(signature = (*, option_type, strike, effective_time, expiry_time, barrier_level, barrier_type, payoff_type, payout=None, observation_schedule=None, touch_state=None, calendar=crate::conversions::OMITTED))]
    #[expect(clippy::too_many_arguments, reason = "keyword-only contract terms")]
    pub(crate) fn new(
        py: Python<'_>,
        option_type: &Bound<'_, PyAny>,
        strike: &Bound<'_, PyAny>,
        effective_time: &Bound<'_, PyAny>,
        expiry_time: &Bound<'_, PyAny>,
        barrier_level: &Bound<'_, PyAny>,
        barrier_type: &Bound<'_, PyAny>,
        payoff_type: &str,
        payout: Option<&Bound<'_, PyAny>>,

        observation_schedule: Option<&Bound<'_, PyAny>>,
        #[pyo3(from_py_with = barrier::history)] touch_state: Option<kiyosi::BarrierTouchState>,
        #[pyo3(from_py_with = crate::conversions::supplied)] calendar: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut terms = kiyosi::BinaryBarrierTerms::new(
            direction(option_type)?,
            real(strike)?,
            timestamp(effective_time)?,
            timestamp(expiry_time)?,
            real(barrier_level)?,
            barrier::kind(barrier_type)?,
        );
        let payoff = payoff(payoff_type, payout.map(real).transpose()?)?;
        let (schedule, times) = crate::conversions::monitoring_schedule(
            observation_schedule,
            terms.effective_time,
            terms.expiry_time,
        )?;
        terms.observation_schedule = schedule.flatten();
        terms.touch_state = touch_state;
        terms.calendar = crate::calendar::explicit_calendar(calendar)?;
        let work = super::monitoring_work(
            terms.observation_schedule.as_ref(),
            times.as_deref(),
            terms.calendar.as_ref(),
        );
        run_date_scan(py, work, || kiyosi::binding_support::barrier_monitoring::new_binary_barrier(terms, times, payoff)).map(Self)
    },
    /// Return call or put payoff direction.
    #[getter]
    fn option_type(&self) -> &'static str {
        crate::conversions::direction_name(self.0.option_type())
    },
    /// Return the strike price in underlying price units.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike()
    }
);
binary_properties!(
    TouchOption,
    @replace TouchOptionChanges, replace_touch [effective_time, expiry_time, barrier_level, barrier_type, settlement_timing, observation_schedule, touch_state, payoff_type, payout, calendar] |self| |times, start, end| {
        calendar: crate::calendar::explicit_calendar(calendar)?,
        effective_time: {
            start = effective_time.map(crate::conversions::timestamp).transpose()?;
            start
        },
        expiry_time: {
            end = expiry_time.map(crate::conversions::timestamp).transpose()?;
            end
        },
        barrier_level: barrier_level.map(crate::conversions::real).transpose()?,
        barrier_type: barrier_type.map(crate::instruments::barrier::kind).transpose()?,
        settlement_timing: settlement_timing.map(crate::instruments::binary_barrier::settlement).transpose()?,
        observation_schedule: {
            let (schedule, raw_times) = crate::conversions::monitoring_schedule(
                observation_schedule,
                start.unwrap_or_else(|| self.0.effective_time()),
                end.unwrap_or_else(|| self.0.expiry_time()),
            )?;
            times = raw_times;
            schedule
        },
        touch_state: touch_state.map(crate::instruments::barrier::history).transpose()?,
        payoff: replace_payoff(self.0.payout(), payoff_type, payout)?,
    }
    [
    /// Return a validated replacement.
    ///
    /// Omitted fields and fields set to Ellipsis default to the instance's values.
    ///
    /// Parameters
    /// ----------
    /// effective_time, expiry_time : datetime.datetime, optional
    ///     Inclusive contract start and expiry timestamps.
    /// barrier_level : float, optional
    ///     Positive finite trigger level; equality counts as a touch.
    /// barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}, optional
    ///     Barrier direction and knock-in or knock-out behavior.
    /// settlement_timing : {'at_hit', 'at_expiry'}, optional
    ///     Payment timing; at-hit settlement requires a one-touch contract.
    /// observation_schedule : ObservationSchedule or iterable of datetime.datetime or None, optional
    ///     The instance's monitoring is the default. None selects continuous monitoring.
    ///     A nonempty iterable selects scheduled monitoring.
    /// touch_state : {'untouched', 'touched'} or None, optional
    ///     Strictly prior touch history; None clears it to unknown.
    /// payoff_type : {'cash', 'asset'}, optional
    ///     Settlement kind, defaulting to the instance's kind.
    /// payout : float or None, optional
    ///     A cash payoff requires a cash amount. Select the settlement kind with payoff_type.
    /// calendar : TradingCalendar, optional
    ///     Explicit override. Omission or Ellipsis inherits a supplied
    ///     ObservationSchedule calendar. Otherwise, construction defaults to
    ///     weekdays and replacement defaults to the instance's calendar.
    ///
    /// Returns
    /// -------
    /// TouchOption
    ///     Validated copy of the same class.
    ///
    /// Raises
    /// ------
    /// KiyosiError
    ///     If the resulting contract fails core validation.
    /// TypeError
    ///     If a representation or field name is invalid.
    ///
    ],
    #[new]
    #[pyo3(signature = (*, effective_time, expiry_time, barrier_level, barrier_type, payoff_type, payout=None, settlement_timing=kiyosi::SettlementTiming::default(), observation_schedule=None, touch_state=None, calendar=crate::conversions::OMITTED))]
    #[expect(clippy::too_many_arguments, reason = "keyword-only contract terms")]
    pub(crate) fn new(
        py: Python<'_>,
        effective_time: &Bound<'_, PyAny>,
        expiry_time: &Bound<'_, PyAny>,
        barrier_level: &Bound<'_, PyAny>,
        barrier_type: &Bound<'_, PyAny>,
        payoff_type: &str,
        payout: Option<&Bound<'_, PyAny>>,
        #[pyo3(from_py_with = settlement)] settlement_timing: kiyosi::SettlementTiming,

        observation_schedule: Option<&Bound<'_, PyAny>>,
        #[pyo3(from_py_with = barrier::history)] touch_state: Option<kiyosi::BarrierTouchState>,
        #[pyo3(from_py_with = crate::conversions::supplied)] calendar: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut terms = kiyosi::TouchOptionTerms::new(
            timestamp(effective_time)?,
            timestamp(expiry_time)?,
            real(barrier_level)?,
            barrier::kind(barrier_type)?,
        );
        // Convert the payoff before monitoring to preserve error precedence.
        let payoff = payoff(payoff_type, payout.map(real).transpose()?)?;
        terms.settlement_timing = settlement_timing;
        let (schedule, times) = crate::conversions::monitoring_schedule(
            observation_schedule,
            terms.effective_time,
            terms.expiry_time,
        )?;
        terms.observation_schedule = schedule.flatten();
        terms.touch_state = touch_state;
        terms.calendar = crate::calendar::explicit_calendar(calendar)?;
        let work = super::monitoring_work(
            terms.observation_schedule.as_ref(),
            times.as_deref(),
            terms.calendar.as_ref(),
        );
        run_date_scan(py, work, || kiyosi::binding_support::barrier_monitoring::new_touch(terms, times, payoff)).map(Self)
    },
    /// Return at-hit or expiry payment; no-touch contracts settle only at expiry.
    #[getter]
    fn settlement_timing(&self) -> &'static str {
        crate::conversions::settlement_timing_name(self.0.settlement_timing())
    }
);

pub(crate) fn settlement(value: &Bound<'_, PyAny>) -> PyResult<kiyosi::SettlementTiming> {
    match value.extract::<&str>()? {
        "at_hit" => Ok(kiyosi::SettlementTiming::AtHit),
        "at_expiry" => Ok(kiyosi::SettlementTiming::AtExpiry),
        _ => Err(PyValueError::new_err("unknown settlement_timing")),
    }
}

#[derive(FromPyObject)]
pub(crate) enum BinaryInstrument<'py> {
    Binary(PyRef<'py, BinaryBarrierOption>),
    Touch(PyRef<'py, TouchOption>),
}

macro_rules! with_binary {
    ($instrument:expr, $option:ident, $body:expr) => {{
        match $instrument {
            $crate::instruments::binary_barrier::BinaryInstrument::Binary(option) => {
                let $option = &option.0;
                $body
            }
            $crate::instruments::binary_barrier::BinaryInstrument::Touch(option) => {
                let $option = &option.0;
                $body
            }
        }
    }};
}
pub(crate) use with_binary;
