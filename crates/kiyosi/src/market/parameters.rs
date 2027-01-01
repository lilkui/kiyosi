use std::cmp::Ordering;

use crate::VarianceTimeConvention;
use crate::{Error, RateTermStructure, Result, Timestamp, error::finite};

/// Supplies a continuously compounded flat rate or an owned term structure.
///
/// Non-finite scalar inputs return [`Error::InvalidInput`] on validation.
/// See [`BlackScholesMertonParameters::new`] for mixing scalar rates and curves.
#[derive(Clone, Debug, PartialEq)]
pub enum Rate {
    /// Supplies a continuously compounded scalar rate, validated by the model.
    Flat(f64),
    /// Supplies an owned, validated rate curve.
    Curve(RateTermStructure),
}

impl From<f64> for Rate {
    fn from(rate: f64) -> Self {
        Self::Flat(rate)
    }
}
impl From<RateTermStructure> for Rate {
    fn from(curve: RateTermStructure) -> Self {
        Self::Curve(curve)
    }
}
impl Rate {
    pub(super) fn into_curve(self, field: &str) -> Result<RateTermStructure> {
        match self {
            Self::Flat(rate) => RateTermStructure::flat_rate(rate, None, field),
            Self::Curve(curve) => Ok(curve),
        }
    }
}

/// Selects model replacements. Absent fields default to the source values.
/// See [`BlackScholesMertonParameters::new`] for a volatility replacement example.
///
/// See [`BlackScholesMertonParameters::replace`].
#[derive(Clone, Debug, Default)]
pub struct BlackScholesMertonParameterChanges {
    /// Replaces the variance clock without converting volatility values.
    pub variance_time_convention: Option<VarianceTimeConvention>,
    /// Replaces the risk-free rate or curve.
    pub risk_free_rate: Option<Rate>,
    /// Replaces the dividend yield or curve.
    pub dividend_yield: Option<Rate>,
    /// Replaces the nonnegative annualized volatility in decimal units.
    pub volatility: Option<f64>,
}

/// Owns Black-Scholes-Merton (BSM) rate curves and annualized log-return volatility.
///
/// Volatility is nonnegative and expressed in decimal units. Zero selects the
/// deterministic path implied by the rate and dividend curves. BSM engines use
/// exact deterministic payoffs and contractual observations instead of stochastic
/// grids or draws. See [`Self::new`] for construction and [`crate::Greek`] for
/// sensitivity conventions.
#[derive(Clone, Debug, PartialEq)]
pub struct BlackScholesMertonParameters {
    variance_time_convention: VarianceTimeConvention,
    risk_free_curve: RateTermStructure,
    dividend_curve: RateTermStructure,
    volatility: f64,
}

impl BlackScholesMertonParameters {
    pub(crate) fn validate_volatility(volatility: f64) -> Result<()> {
        finite(volatility, false, "volatility")?;
        if volatility < 0.0 {
            return Err(Error::InvalidInput("volatility must be nonnegative".into()));
        }
        Ok(())
    }

    // Callers bound spot and volatility and stay within both curves.
    pub(crate) fn scenario(
        &self,
        spot_price: f64,
        volatility: f64,
        valuation_time: Timestamp,
    ) -> PricingContext {
        PricingContext {
            model_parameters: Self {
                volatility,
                ..self.clone()
            }
            .into(),
            spot_price,
            valuation_time,
        }
    }

    /// Borrows the variance clock. The rate curves define `r` and `q` accrual.
    ///
    /// See [`Self::new_with_variance_time_convention`] for construction.
    pub fn variance_time_convention(&self) -> &VarianceTimeConvention {
        &self.variance_time_convention
    }

    /// Creates a model from scalar rates, curves or a mixture.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for non-finite scalar rates or negative
    /// or non-finite volatility. Risk-free rate validation precedes dividend
    /// yield and volatility validation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{BlackScholesMertonParameterChanges, BlackScholesMertonParameters,
    ///     Date, Error, RateTermStructure};
    /// # fn main() -> kiyosi::Result<()> {
    /// let start = Date::new(2025, 1, 1)?.start_of_day();
    /// let end = Date::new(2026, 1, 1)?.start_of_day();
    /// let discounts = RateTermStructure::new(start, vec![start.add_days(180)?, end], vec![0.98, 0.95])?;
    /// let model = BlackScholesMertonParameters::new(discounts, 0.02, 0.2)?;
    /// assert!((model.risk_free_curve().factor(start, end)? - 0.95).abs() < 1e-14);
    /// assert_eq!(model.flat_dividend_yield()?, 0.02);
    /// assert!(matches!(model.flat_risk_free_rate(), Err(Error::UnsupportedOperation(_))));
    /// let bumped = model.replace(BlackScholesMertonParameterChanges {
    ///     volatility: Some(0.25), ..Default::default()
    /// })?;
    /// assert_eq!(bumped.volatility(), 0.25);
    /// # Ok(()) }
    /// ```
    pub fn new(
        risk_free_rate: impl Into<Rate>,
        dividend_yield: impl Into<Rate>,
        volatility: f64,
    ) -> Result<Self> {
        Self::new_with_variance_time_convention(
            risk_free_rate,
            dividend_yield,
            volatility,
            VarianceTimeConvention::default(),
        )
    }

    /// Creates a model with an explicit volatility annualization convention.
    ///
    /// Scalar rates and dividend yields use A/365F. Volatility values are interpreted
    /// in the supplied convention without conversion; see [`Self::new`].
    ///
    /// # Errors
    ///
    /// Reuses [`Self::new`] rate and volatility validation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{BlackScholesMertonParameters, VarianceTimeConvention, TradingCalendar};
    /// # fn main() -> kiyosi::Result<()> {
    /// let model = BlackScholesMertonParameters::new_with_variance_time_convention(0.05, 0.02, 0.2,
    ///     VarianceTimeConvention::Business(TradingCalendar::weekdays()))?;
    /// assert_eq!(model.volatility(), 0.2);
    /// assert!(model.variance_time_convention().calendar().is_some());
    /// # Ok(()) }
    /// ```
    pub fn new_with_variance_time_convention(
        risk_free_rate: impl Into<Rate>,
        dividend_yield: impl Into<Rate>,
        volatility: f64,
        variance_time_convention: VarianceTimeConvention,
    ) -> Result<Self> {
        let risk_free_curve = risk_free_rate.into().into_curve("risk_free_rate")?;
        let dividend_curve = dividend_yield.into().into_curve("dividend_yield")?;
        Self::validate_volatility(volatility)?;
        Ok(Self {
            variance_time_convention,
            risk_free_curve,
            dividend_curve,
            volatility,
        })
    }
    /// Returns a validated copy with the supplied model parameters.
    ///
    /// # Errors
    ///
    /// Reuses [`Self::new`] validation for the resulting model.
    /// See [`crate::implied_volatility`] for an example of changing volatility.
    pub fn replace(&self, changes: BlackScholesMertonParameterChanges) -> Result<Self> {
        Self::new_with_variance_time_convention(
            changes
                .risk_free_rate
                .unwrap_or_else(|| self.risk_free_curve.clone().into()),
            changes
                .dividend_yield
                .unwrap_or_else(|| self.dividend_curve.clone().into()),
            changes.volatility.unwrap_or(self.volatility),
            changes
                .variance_time_convention
                .unwrap_or_else(|| self.variance_time_convention.clone()),
        )
    }
    pub(crate) fn flat_inputs(&self) -> Result<(f64, f64, f64)> {
        Ok((
            self.flat_risk_free_rate()?,
            self.flat_dividend_yield()?,
            self.volatility,
        ))
    }

    /// Returns the constant risk-free rate.
    ///
    /// This scalar omits coverage bounds; use [`Self::risk_free_curve`] when
    /// reconstructing a model.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for curves with nonconstant forwards. See [`Self::new`] for scalar-rate construction.
    pub fn flat_risk_free_rate(&self) -> Result<f64> {
        self.risk_free_curve.require_flat_rate("risk-free")
    }
    /// Returns the constant dividend yield.
    ///
    /// This scalar omits coverage bounds; use [`Self::dividend_curve`] when
    /// reconstructing a model.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for curves with nonconstant forwards. See [`Self::new`] for scalar-rate construction.
    pub fn flat_dividend_yield(&self) -> Result<f64> {
        self.dividend_curve.require_flat_rate("dividend")
    }
    /// Borrows the model's risk-free curve.
    ///
    /// See [`Self::new`] for a curve-based model example.
    pub fn risk_free_curve(&self) -> &RateTermStructure {
        &self.risk_free_curve
    }
    /// Borrows the model's dividend curve.
    ///
    /// Scalar yields become undated flat curves; see [`Self::new`].
    pub fn dividend_curve(&self) -> &RateTermStructure {
        &self.dividend_curve
    }
    /// Returns annualized volatility in decimal units; see [`Self::new`].
    pub fn volatility(&self) -> f64 {
        self.volatility
    }
}

/// Selects a concrete pricing model at the valuation boundary.
///
/// Numerical engines dispatch before entering their hot loops. See
/// [`crate::LocalVolatilityParameters::new`] for a local-volatility context example.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelParameters {
    /// Supplies BSM parameters; see [`BlackScholesMertonParameters::new`].
    BlackScholesMerton(BlackScholesMertonParameters),
    /// Supplies local volatility; see [`crate::LocalVolatilityParameters::new`].
    LocalVolatility(crate::LocalVolatilityParameters),
    /// Supplies stochastic variance; see [`crate::HestonParameters::new`].
    Heston(crate::HestonParameters),
}

impl From<BlackScholesMertonParameters> for ModelParameters {
    fn from(value: BlackScholesMertonParameters) -> Self {
        Self::BlackScholesMerton(value)
    }
}
impl From<crate::LocalVolatilityParameters> for ModelParameters {
    fn from(value: crate::LocalVolatilityParameters) -> Self {
        Self::LocalVolatility(value)
    }
}
impl From<crate::HestonParameters> for ModelParameters {
    fn from(value: crate::HestonParameters) -> Self {
        Self::Heston(value)
    }
}
impl ModelParameters {
    pub(crate) fn has_flat_rate_curves(&self) -> bool {
        self.risk_free_curve().exact_flat_rate().is_some()
            && self.dividend_curve().exact_flat_rate().is_some()
    }

    /// Borrows the model variance clock; see [`VarianceTimeConvention`].
    pub fn variance_time_convention(&self) -> &VarianceTimeConvention {
        match self {
            Self::BlackScholesMerton(m) => m.variance_time_convention(),
            Self::LocalVolatility(m) => m.variance_time_convention(),
            Self::Heston(m) => m.variance_time_convention(),
        }
    }

    /// Borrows Heston parameters; see [`crate::HestonParameters::new`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for other models.
    pub fn as_heston(&self) -> Result<&crate::HestonParameters> {
        match self {
            Self::Heston(model) => Ok(model),
            _ => Err(Error::UnsupportedOperation(
                "operation requires the Heston model".into(),
            )),
        }
    }
    /// Borrows BSM parameters.
    ///
    /// See [`BlackScholesMertonParameters::new`] for a BSM example.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedOperation`] for a non-BSM model.
    pub fn as_bsm(&self) -> Result<&BlackScholesMertonParameters> {
        match self {
            Self::BlackScholesMerton(model) => Ok(model),
            Self::LocalVolatility(_) | Self::Heston(_) => Err(Error::UnsupportedOperation(
                "operation requires the BSM model".into(),
            )),
        }
    }
    /// Borrows the risk-free curve; see [`PricingContext::new`] for an example.
    pub fn risk_free_curve(&self) -> &RateTermStructure {
        match self {
            Self::BlackScholesMerton(m) => m.risk_free_curve(),
            Self::LocalVolatility(m) => m.risk_free_curve(),
            Self::Heston(m) => m.risk_free_curve(),
        }
    }
    /// Borrows the dividend curve; see [`PricingContext::new`] for an example.
    pub fn dividend_curve(&self) -> &RateTermStructure {
        match self {
            Self::BlackScholesMerton(m) => m.dividend_curve(),
            Self::LocalVolatility(m) => m.dividend_curve(),
            Self::Heston(m) => m.dividend_curve(),
        }
    }
}

/// Selects context replacements. Absent fields default to the source values.
/// See [`PricingContext::new`] for a spot replacement example.
///
/// See [`PricingContext::replace`].
#[derive(Clone, Debug, Default)]
pub struct PricingContextChanges {
    /// Replaces the model parameters.
    pub model_parameters: Option<ModelParameters>,
    /// Replaces the positive spot price.
    pub spot_price: Option<f64>,
    /// Replaces the valuation instant.
    pub valuation_time: Option<Timestamp>,
}

/// Owns a validated valuation snapshot.
///
/// Contract-life validation occurs at pricing time; see [`Self::new`].
#[derive(Clone, Debug)]
pub struct PricingContext {
    model_parameters: ModelParameters,
    spot_price: f64,
    valuation_time: Timestamp,
}

impl PartialEq for PricingContext {
    fn eq(&self, other: &Self) -> bool {
        self.spot_price == other.spot_price
            && self.valuation_time == other.valuation_time
            && self.model_parameters == other.model_parameters
    }
}

impl PricingContext {
    /// Creates a validated valuation snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidInput`] for a non-finite or nonpositive spot,
    /// then for valuation outside either curve or the local-volatility surface coverage.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use kiyosi::{BlackScholesMertonParameters, Date, PricingContext, PricingContextChanges};
    /// # fn main() -> kiyosi::Result<()> {
    /// let model = BlackScholesMertonParameters::new(0.05, 0.02, 0.2)?;
    /// let context = PricingContext::new(model, 100.0, Date::new(2025, 1, 1)?.start_of_day().into())?;
    /// assert_eq!(context.spot_price(), 100.0);
    /// let bumped = context.replace(PricingContextChanges {
    ///     spot_price: Some(101.0), ..Default::default()
    /// })?;
    /// assert_eq!(bumped.spot_price(), 101.0);
    /// # Ok(()) }
    /// ```
    pub fn new(
        model_parameters: impl Into<ModelParameters>,
        spot_price: f64,
        valuation_time: Timestamp,
    ) -> Result<Self> {
        let model_parameters = model_parameters.into();
        finite(spot_price, true, "spot_price")?;
        model_parameters
            .risk_free_curve()
            .validate_time(valuation_time)?;
        model_parameters
            .dividend_curve()
            .validate_time(valuation_time)?;
        if let ModelParameters::LocalVolatility(model) = &model_parameters {
            model.surface().validate_time(valuation_time)?;
        }
        Ok(Self {
            model_parameters,
            spot_price,
            valuation_time,
        })
    }

    /// Returns a validated copy with the supplied context fields.
    ///
    /// Contract-life and expiry coverage are checked at pricing time.
    ///
    /// # Errors
    ///
    /// Reuses [`Self::new`] spot and valuation-coverage validation.
    /// See [`Self::new`] for context construction.
    pub fn replace(&self, changes: PricingContextChanges) -> Result<Self> {
        Self::new(
            changes
                .model_parameters
                .unwrap_or_else(|| self.model_parameters.clone()),
            changes.spot_price.unwrap_or(self.spot_price),
            changes.valuation_time.unwrap_or(self.valuation_time),
        )
    }

    // The caller has already bounded the spot by a valid stencil or solution range.
    pub(crate) fn at_spot(&self, spot_price: f64) -> Self {
        Self {
            spot_price,
            ..self.clone()
        }
    }

    /// Borrows the concrete model selection; see [`Self::new`].
    ///
    /// Match [`ModelParameters`] or use [`ModelParameters::as_bsm`] before reading
    /// BSM fields.
    pub fn model_parameters(&self) -> &ModelParameters {
        &self.model_parameters
    }
    pub(crate) fn deterministic_until(&self, end: Timestamp) -> Result<Timestamp> {
        let model = self.model_parameters();
        if matches!(model, ModelParameters::BlackScholesMerton(m) if m.volatility() == 0.0) {
            return Ok(end);
        }
        model
            .variance_time_convention()
            .variance_start(self.valuation_time, end)
    }

    pub(crate) fn deterministic_crosses(&self, time: Timestamp, level: f64, radius: f64) -> bool {
        time >= self.valuation_time
            && matches!(self.deterministic_until(time), Ok(end) if end == time)
            && self.forward_crosses(time, level, radius)
    }

    pub(crate) fn forward_carry(&self, time: Timestamp) -> Result<f64> {
        self.forward_factors(time).map(|(carry, _)| carry)
    }

    // Use the same interval as the terminal payoff. Summing between fixings
    // can move an interpolated forward across a barrier by one rounding step.
    pub(crate) fn forward_factors(&self, time: Timestamp) -> Result<(f64, f64)> {
        crate::cancellation::check()?;
        self.validate_curve_coverage(time)?;
        self.covered_forward_factors(time)
    }

    pub(crate) fn covered_forward_factors(&self, time: Timestamp) -> Result<(f64, f64)> {
        let (r, q) = self.covered_log_discounts(time)?;
        Ok((crate::numerics::finite_price(q - r)?, r))
    }

    pub(crate) fn exact_spot_cmp(
        &self,
        time: Timestamp,
        spot: f64,
        level: f64,
    ) -> Option<Ordering> {
        let (left, right) = self.exact_spot_products(time, spot, level)?;
        Some(crate::numerics::compare_positive_products(left, right))
    }

    fn exact_spot_products(
        &self,
        time: Timestamp,
        spot: f64,
        level: f64,
    ) -> Option<([f64; 3], [f64; 3])> {
        if spot <= 0.0 || level <= 0.0 || !spot.is_finite() || !level.is_finite() {
            return None;
        }
        let model = self.model_parameters();
        let [risk_start, risk_end] = model
            .risk_free_curve()
            .unshifted_exact_factors(self.valuation_time, time)?;
        let [dividend_start, dividend_end] = model
            .dividend_curve()
            .unshifted_exact_factors(self.valuation_time, time)?;
        Some((
            [spot, dividend_end, risk_start],
            [level, risk_end, dividend_start],
        ))
    }

    pub(crate) fn log_forward_moneyness(
        &self,
        time: Timestamp,
        strike: f64,
        log_carry: f64,
    ) -> f64 {
        self.exact_factor_log_forward_moneyness(time, strike)
            .unwrap_or_else(|| crate::numerics::log_ratio(self.spot_price, strike) + log_carry)
    }

    pub(crate) fn exact_factor_log_forward_moneyness(
        &self,
        time: Timestamp,
        strike: f64,
    ) -> Option<f64> {
        self.exact_spot_products(time, self.spot_price, strike)
            .and_then(|(left, right)| crate::numerics::nearby_product_log_ratio(left, right))
    }

    pub(crate) fn forward_spot_cmp(
        &self,
        time: Timestamp,
        spot: f64,
        level: f64,
        carry: f64,
    ) -> Option<Ordering> {
        self.exact_spot_cmp(time, spot, level).or_else(|| {
            if spot > 0.0 && level > 0.0 {
                carry.partial_cmp(&crate::numerics::log_ratio(level, spot))
            } else {
                spot.partial_cmp(&level)
            }
        })
    }

    // Equal means the level lies inside the closed interval of bumped forwards.
    pub(crate) fn forward_range_cmp(
        &self,
        time: Timestamp,
        level: f64,
        radius: f64,
    ) -> Option<Ordering> {
        let carry = self.forward_carry(time).ok()?;
        let compare = |spot| self.forward_spot_cmp(time, spot, level, carry);
        if compare((self.spot_price - radius).max(0.0))?.is_gt() {
            Some(Ordering::Greater)
        } else if compare(self.spot_price + radius)?.is_lt() {
            Some(Ordering::Less)
        } else {
            Some(Ordering::Equal)
        }
    }

    pub(crate) fn forward_crosses(&self, time: Timestamp, level: f64, radius: f64) -> bool {
        self.forward_range_cmp(time, level, radius) == Some(Ordering::Equal)
    }

    pub(crate) fn natural_bsm_parameters(&self) -> Result<&BlackScholesMertonParameters> {
        self.model_parameters
            .variance_time_convention()
            .require_actual365()?;
        self.bsm_parameters()
    }
    pub(crate) fn bsm_parameters(&self) -> Result<&BlackScholesMertonParameters> {
        self.model_parameters.as_bsm()
    }

    pub(crate) fn curve_checkpoints(
        &self,
        start: Timestamp,
        end: Timestamp,
    ) -> impl Iterator<Item = Timestamp> + '_ {
        self.checkpoints(start, end, RateTermStructure::nodes_after)
    }

    pub(crate) fn rate_checkpoints(
        &self,
        start: Timestamp,
        end: Timestamp,
    ) -> impl Iterator<Item = Timestamp> + '_ {
        self.checkpoints(start, end, RateTermStructure::rate_change_nodes_after)
    }

    fn checkpoints(
        &self,
        start: Timestamp,
        end: Timestamp,
        nodes_after: impl Fn(&RateTermStructure, Timestamp) -> &[Timestamp],
    ) -> impl Iterator<Item = Timestamp> + '_ {
        let model = self.model_parameters();
        let [mut risk, mut dividend] =
            [model.risk_free_curve(), model.dividend_curve()].map(|curve| {
                let nodes = nodes_after(curve, start);
                let last = nodes.partition_point(|&time| time < end);
                let coverage_end = curve
                    .max_time()
                    .filter(|&time| time > start && time < end && nodes.last() != Some(&time));
                nodes[..last].iter().copied().chain(coverage_end).peekable()
            });
        std::iter::from_fn(move || match (risk.peek(), dividend.peek()) {
            (Some(r), Some(q)) if r == q => {
                dividend.next();
                risk.next()
            }
            (Some(r), Some(q)) if r < q => risk.next(),
            (_, Some(_)) => dividend.next(),
            _ => risk.next(),
        })
        .chain([end])
    }

    pub(crate) fn log_discounts(&self, expiry: Timestamp) -> Result<(f64, f64)> {
        self.validate_curve_coverage(expiry)?;
        self.covered_log_discounts(expiry)
    }

    pub(crate) fn covered_log_discounts(&self, expiry: Timestamp) -> Result<(f64, f64)> {
        let log = |curve: &RateTermStructure| curve.covered_log_factor(self.valuation_time, expiry);
        let model = self.model_parameters();
        Ok((log(model.risk_free_curve())?, log(model.dividend_curve())?))
    }

    pub(crate) fn validate_curve_coverage(&self, expiry: Timestamp) -> Result<()> {
        self.model_parameters
            .risk_free_curve()
            .validate_time(expiry)?;
        self.model_parameters.dividend_curve().validate_time(expiry)
    }

    pub(crate) fn validate_curve_horizon(&self, expiry: Timestamp) -> Result<()> {
        self.model_parameters
            .risk_free_curve()
            .validate_horizon(self.valuation_time, expiry)?;
        self.model_parameters
            .dividend_curve()
            .validate_horizon(self.valuation_time, expiry)
    }
    /// Returns the positive spot price; see [`Self::new`].
    pub fn spot_price(&self) -> f64 {
        self.spot_price
    }
    /// Returns the valuation instant; see [`Self::new`].
    pub fn valuation_time(&self) -> Timestamp {
        self.valuation_time
    }
}
