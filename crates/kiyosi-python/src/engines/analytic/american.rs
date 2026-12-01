use crate::instruments::american::AmericanOption;
use crate::market::PricingContext;
use pyo3::prelude::*;

analytic_engine!(
    /// Bjerksund-Stensland 2002 American approximation with flat rates.
    ///
    /// See Also
    /// --------
    /// AmericanOption : Supported contract.
    ///
    /// Notes
    /// -----
    /// Requires BSM with constant rates. At positive volatility before expiry,
    /// negative transformed interest rates (risk-free rate for calls, dividend
    /// yield for puts) and invalid exercise boundaries raise
    /// UnsupportedOperationError. The boundaries decrease over time and exceed
    /// the strike. Zero volatility uses exact deterministic exercise. At expiry
    /// the engine returns intrinsic value.
    ///
    BjerksundStenslandVanillaEngine,
    PyRef<'_, AmericanOption>,
    with_contract,
    |_option, _context| true
);
