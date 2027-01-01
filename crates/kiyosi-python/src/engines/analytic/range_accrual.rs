use crate::instruments::range_accrual::RangeAccrualOption;
use crate::market::PricingContext;
use pyo3::prelude::*;

analytic_engine!(
    /// Exact BSM range-coupon marginals with deterministic rate curves.
    ///
    /// See Also
    /// --------
    /// RangeAccrualOption : Supported contract.
    ///
    AnalyticRangeAccrualEngine,
    PyRef<'_, RangeAccrualOption>,
    with_contract,
    |option, context| crate::engines::range_accrual_short_pricing(&option.0, context)
);
