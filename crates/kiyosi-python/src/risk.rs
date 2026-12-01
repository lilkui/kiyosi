use crate::error::domain;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyString, PyTuple};

/// Describe how an engine estimates Greeks.
///
/// Obtain this value from an engine's greek_method. The method and controls
/// describe the estimation path for a contract and market snapshot.
///
#[pyclass(frozen, module = "kiyosi._native")]
pub(crate) struct GreekMethod {
    /// Return the name of the estimation method.
    #[pyo3(get)]
    name: Py<PyString>,

    /// Return the shift controls that an estimation method may use.
    #[pyo3(get)]
    active_controls: Py<PyTuple>,
}

impl GreekMethod {
    pub(crate) fn from_core(py: Python<'_>, method: kiyosi::GreekMethod) -> PyResult<Py<Self>> {
        use kiyosi::GreekMethod as Method;

        // Each result depends only on the method, so queries can share its Python values.
        static METHODS: [PyOnceLock<Py<GreekMethod>>; 7] = [const { PyOnceLock::new() }; 7];
        let index = match method {
            Method::Native => 0,
            Method::Numerical => 1,
            Method::Mixed => 2,
            Method::NativeWithSpotControl => 3,
            Method::Terminal => 4,
            Method::Unsupported => 5,
            Method::NumericalWithSpotControl => 6,
        };
        let result = METHODS[index].get_or_try_init(py, || {
            Py::new(
                py,
                Self {
                    name: PyString::new(py, method.name()).unbind(),
                    active_controls: PyTuple::new(py, method.active_controls().iter().copied())?
                        .unbind(),
                },
            )
        })?;
        Ok(result.clone_ref(py))
    }
}

pub(crate) fn greek(value: &Bound<'_, PyAny>) -> PyResult<kiyosi::Greek> {
    let name = value.extract::<&str>()?;
    kiyosi::Greek::ALL
        .into_iter()
        .find(|g| g.name() == name)
        .ok_or_else(|| PyValueError::new_err("unknown Greek name"))
}

pub(crate) fn greeks_request(greeks: &Bound<'_, PyAny>) -> PyResult<kiyosi::GreeksRequest> {
    if greeks.is_instance_of::<pyo3::types::PyString>() {
        if greeks.extract::<&str>()? == "all" {
            return Ok(kiyosi::GreeksRequest::all());
        }
        return Ok(kiyosi::GreeksRequest::new([greek(greeks)?]));
    }
    let mut measures = [None; kiyosi::Greek::ALL.len()];
    for (index, item) in greeks.try_iter()?.enumerate() {
        let item = item?;
        if index % 1024 == 0 {
            greeks.py().check_signals()?;
        }
        let measure = greek(&item)?;
        measures[measure as usize] = Some(measure);
    }
    Ok(kiyosi::GreeksRequest::new(measures.into_iter().flatten()))
}

/// Finite price and optional finite price sensitivities.
///
/// Notes
/// -----
/// Unavailable or unrequested Greeks are None. All derivatives are unscaled:
/// spot uses spot units, volatility and rates use decimal values, and forward
/// valuation time uses years (Actual/365 Fixed). Other inputs, including
/// expiry, are held fixed. With price V, spot S, volatility σ and valuation
/// time t: delta = ∂V/∂S, gamma = ∂²V/∂S², speed = ∂³V/∂S³, theta = ∂V/∂t,
/// charm = ∂²V/(∂S∂t), color = ∂³V/(∂S²∂t), vega = ∂V/∂σ, volga = ∂²V/∂σ²,
/// vanna = ∂²V/(∂S∂σ), and zomma = ∂³V/(∂S²∂σ). Rho shifts the risk-free curve
/// in parallel; dividend rho shifts the dividend-yield curve in parallel: rho
/// = ∂V/∂r and dividend_rho = ∂V/∂q, with decimal continuously compounded
/// shifts r and q. Time derivatives hold market curves fixed. Positive time
/// increments advance valuation.
///
#[pyclass(frozen, eq, module = "kiyosi._native")]
#[derive(PartialEq)]
pub(crate) struct PricingResult(pub kiyosi::PricingResult);

#[pymethods]
impl PricingResult {
    /// Return the simulation seed used by this request, or None without sampling.
    #[getter]
    fn seed(&self) -> Option<u64> {
        self.0.seed()
    }
    /// Return the finite price in contract payment units.
    #[getter]
    fn price(&self) -> f64 {
        self.0.price()
    }
    /// Return delta, or None if unrequested or unavailable.
    #[getter]
    fn delta(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Delta)
    }
    /// Return gamma, or None if unrequested or unavailable.
    #[getter]
    fn gamma(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Gamma)
    }
    /// Return speed, or None if unrequested or unavailable.
    #[getter]
    fn speed(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Speed)
    }
    /// Return theta, or None if unrequested or unavailable.
    #[getter]
    fn theta(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Theta)
    }
    /// Return charm, or None if unrequested or unavailable.
    #[getter]
    fn charm(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Charm)
    }
    /// Return color, or None if unrequested or unavailable.
    #[getter]
    fn color(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Color)
    }
    /// Return vega, or None if unrequested or unavailable.
    #[getter]
    fn vega(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Vega)
    }
    /// Return volga, or None if unrequested or unavailable.
    #[getter]
    fn volga(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Volga)
    }
    /// Return vanna, or None if unrequested or unavailable.
    #[getter]
    fn vanna(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Vanna)
    }
    /// Return zomma, or None if unrequested or unavailable.
    #[getter]
    fn zomma(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Zomma)
    }
    /// Return rho, or None if unrequested or unavailable.
    #[getter]
    fn rho(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::Rho)
    }
    /// Return dividend rho, or None if unrequested or unavailable.
    #[getter]
    fn dividend_rho(&self) -> Option<f64> {
        self.0.get(kiyosi::Greek::DividendRho)
    }
    /// Return the availability status of a Greek.
    ///
    /// Parameters
    /// ----------
    /// measure : str
    ///     Greek name.
    ///
    /// Returns
    /// -------
    /// str
    ///     "available", "not_requested", "unsupported" (engine/model coverage),
    ///     "undefined" (no derivative at this valuation), or "stencil_unavailable"
    ///     (try different numerical controls).
    ///
    /// Raises
    /// ------
    /// ValueError
    ///     If the Greek name is unknown.
    /// TypeError
    ///     If the measure is not a string.
    ///
    fn status(&self, measure: &Bound<'_, PyAny>) -> PyResult<&'static str> {
        Ok(self.0.status(greek(measure)?).name())
    }
    /// Return requested Greek names in the library's stable measure order.
    #[getter]
    #[expect(
        clippy::needless_collect,
        reason = "PyTuple::new requires ExactSizeIterator, which filter does not implement"
    )]
    fn requested<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            kiyosi::Greek::ALL
                .into_iter()
                .filter(|&g| self.0.requested().has(g))
                .map(kiyosi::Greek::name)
                .collect::<Vec<_>>(),
        )
    }
    /// Return engine/model-supported names, regardless of availability.
    ///
    #[getter]
    #[expect(
        clippy::needless_collect,
        reason = "PyTuple::new requires ExactSizeIterator, which filter does not implement"
    )]
    fn supported<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            kiyosi::Greek::ALL
                .into_iter()
                .filter(|&g| self.0.supported().has(g))
                .map(kiyosi::Greek::name)
                .collect::<Vec<_>>(),
        )
    }
    /// Return a requested Greek or raise when it is unavailable.
    ///
    /// Parameters
    /// ----------
    /// measure : str
    ///     Greek name, such as delta or vega.
    ///
    /// Returns
    /// -------
    /// float
    ///     Finite sensitivity in PricingResult reporting units.
    ///
    /// Raises
    /// ------
    /// GreekUnavailableError
    ///     If the measure has no value. Its greek and status attributes identify
    ///     the measure and reason. Also inherits UnsupportedOperationError.
    /// ValueError
    ///     If the Greek name is unknown.
    /// TypeError
    ///     If the measure is not a string.
    ///
    fn require(&self, measure: &Bound<'_, PyAny>) -> PyResult<f64> {
        domain(self.0.require(greek(measure)?))
    }
}

mod coupon;
mod implied;
pub(crate) use coupon::implied_coupon;
pub(crate) use implied::implied_volatility;

/// Compute numerical BSM Greeks through any supported built-in scalar engine.
///
/// Parameters
/// ----------
/// engine, instrument : object
///     Built-in engine and one of its supported contracts.
/// context : PricingContext
///     BSM market snapshot; local-volatility and Heston models are rejected.
/// greeks : str or iterable of str
///     Required measure names or "all". Unsupported instrument/engine pairs
///     are checked before Greek names.
/// spot_shift : float or None, optional
///     Positive absolute spot bump. Omission, Ellipsis or None selects the
///     automatic engine/product bump.
/// volatility_shift : float or None, optional
///     Positive decimal volatility bump. None selects the smaller of 0.0001
///     and half the current volatility. Omission or Ellipsis uses shared
///     defaults.
/// rate_shift : float, optional
///     Positive decimal rate bump; defaults to 0.0001. Ellipsis uses the
///     default.
/// time_shift : datetime.timedelta or None, optional
///     Positive whole-microsecond bump. Omission, Ellipsis or None selects an
///     automatic bump up to one day, shortened to avoid observations. Use
///     smaller durations to check convergence for intraday valuations and
///     between observations.
///
/// Returns
/// -------
/// PricingResult
///     Numerical sensitivities with request and availability metadata. An
///     unavailable numerical stencil has status "stencil_unavailable";
///     undefined derivatives retain "undefined". Units match native
///     price_with_greeks.
///
/// Raises
/// ------
/// KiyosiError
///     If settings are invalid, or model, contract or bumped pricing fails.
/// ValueError
///     If a Greek name is unknown.
/// TypeError
///     If greeks is not a string or iterable of strings.
/// OSError
///     If system entropy or worker creation fails.
///
/// Notes
/// -----
/// Monte Carlo draws use a fixed seed throughout the request, matching the
/// Rust numerical_greeks operation.
/// American Monte Carlo uses the exercise grid for both rate bumps when
/// the bumps fall on opposite sides of the terminal-sampling boundary.
///
#[pyfunction]
#[pyo3(signature = (engine, instrument, context, greeks, *, spot_shift=crate::conversions::OMITTED, volatility_shift=crate::conversions::OMITTED, rate_shift=crate::conversions::OMITTED, time_shift=crate::conversions::OMITTED))]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit Python numerical controls"
)]
pub(crate) fn numerical_greeks(
    py: Python<'_>,
    engine: &Bound<'_, PyAny>,
    instrument: &Bound<'_, PyAny>,
    context: &crate::market::PricingContext,
    greeks: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::conversions::supplied)] spot_shift: Option<&Bound<'_, PyAny>>,
    #[pyo3(from_py_with = crate::conversions::supplied)] volatility_shift: Option<
        &Bound<'_, PyAny>,
    >,
    #[pyo3(from_py_with = crate::conversions::supplied)] rate_shift: Option<&Bound<'_, PyAny>>,
    #[pyo3(from_py_with = crate::conversions::supplied)] time_shift: Option<&Bound<'_, PyAny>>,
) -> PyResult<PricingResult> {
    let result = crate::registration::evaluate(py, engine, instrument, context, || {
        Ok(crate::engines::NumericalGreeksRequest(
            crate::engines::NativeGreeksRequest::from_python(
                greeks,
                spot_shift,
                volatility_shift,
                rate_shift,
                time_shift,
            )?,
        ))
    })?;
    Ok(PricingResult(result))
}
