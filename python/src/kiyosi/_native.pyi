"""Typed interfaces for the native contract, market data, and pricing API."""

from collections.abc import Iterable, Iterator
from datetime import date, datetime, time, timedelta
from decimal import Decimal as _Decimal
from numbers import Real as _RealNumber
from types import EllipsisType
from typing import Literal, Never, Self, SupportsIndex, overload

from . import pricing as _pricing

type _Real = float | _RealNumber | _Decimal
__version__: str

class KiyosiError(Exception):
    """Base exception for structured domain failures."""

class InvalidInputError(KiyosiError, ValueError):
    """Invalid parameters, dates, schedules or contract history."""

class MissingHistoryError(InvalidInputError):
    """Required history payload is missing."""

class UnsupportedOperationError(KiyosiError):
    """Unsupported pricing combination or unavailable result measure."""

class GreekUnavailableError(UnsupportedOperationError):
    """Unavailable Greek, identified by its greek and status attributes."""

    greek: Greek
    status: Literal["not_requested", "unsupported", "undefined", "stencil_unavailable"]

class ComputationFailureError(KiyosiError):
    """Non-finite numerical result or unavailable computation state."""

class RootNotBracketedError(KiyosiError):
    """Supplied interval does not bracket a root in the engine's domain."""

class NonConvergenceError(KiyosiError):
    """Iteration or integration limit reached without convergence."""

class GreekMethod:
    """Describe how an engine estimates Greeks.

    Obtain this value from an engine's greek_method. The method and controls
    describe the estimation path for a contract and market snapshot.
    """

    def __new__(cls, _token: Never, /) -> Self: ...
    @property
    def name(
        self,
    ) -> Literal[
        "native",
        "numerical",
        "mixed",
        "native_with_spot_control",
        "numerical_with_spot_control",
        "terminal",
        "unsupported",
    ]:
        """Return the name of the estimation method."""

    @property
    def active_controls(self) -> tuple[_pricing.GreekControl, ...]:
        """Return the shift controls that an estimation method may use."""

def configure_monte_carlo_pool(*, max_workers: SupportsIndex) -> None:
    """Cap the process-wide Monte Carlo pool before its first parallel request.

    Parameters
    ----------
    max_workers : int
        Positive maximum worker count, limited further by available CPUs.

    Raises
    ------
    InvalidInputError
        If max_workers is nonpositive.
    UnsupportedOperationError
        If a different cap is supplied after pool initialization or the
        calling process forked after the parent's first parallel request.
    TypeError
        If max_workers is a bool or does not support integer indexing.
    OverflowError
        If max_workers is outside the signed 32-bit integer range.

    Notes
    -----
    Creates no threads. The default pool size is available CPU parallelism.
    Configure each process before submitting parallel pricing work. Successful
    calls set the cap before initialization. An initialized pool accepts only
    the configured cap.
    Engine max_active_workers caps active work per request within this pool.
    Use multiprocessing's spawn start method if the parent has already run
    parallel Monte Carlo. Serial engines support pricing in a forked child.
    """

@overload
def implied_coupon(
    engine: QuadratureAutocallableEngine
    | FiniteDifferenceAutocallableEngine
    | MonteCarloAutocallableEngine,
    instrument: SnowballOption | BinarySnowballOption | TernarySnowballOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    quote_convention: _pricing.CouponQuoteConvention,
    lower_bound: _Real = ...,
    upper_bound: _Real = ...,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> _pricing.SnowballCouponQuote:
    """Solve for the coupon that reproduces an autocallable note's price.

    Parameters
    ----------
    engine : object
        QuadratureAutocallableEngine, FiniteDifferenceAutocallableEngine or
        MonteCarloAutocallableEngine.
    instrument : object
        SnowballOption, BinarySnowballOption, TernarySnowballOption or
        PhoenixOption.
    context : PricingContext
        Market snapshot.
    observed_price : float
        Finite target price in the engine's payment units.
    quote_convention : CouponQuoteConvention, optional
        Required for snowballs. Use shift_maturity_coupon to shift the maturity
        coupon with observation coupons or preserve_maturity_coupon to keep it
        fixed. Omit for Phoenix.
    lower_bound : float, optional
        Finite lower coupon in the contract's units; defaults to 0. Signed
        bounds are accepted when the resulting contract terms are valid. For
        shifted ternary maturity coupons, the bracket is intersected with the
        valid domain that keeps maturity at or above the fixed minimum.
    upper_bound : float, optional
        Finite upper coupon in the same units, above lower_bound; defaults to
        2.
    price_tolerance : float, optional
        Positive finite absolute price residual tolerance; defaults to 1e-8.
    parameter_tolerance : float, optional
        Positive finite bracket-width tolerance in the contract's coupon units;
        defaults to 1e-8. Bracket convergence without a price match raises
        NonConvergenceError.
    max_iterations : int, optional
        Positive iteration budget; defaults to 100. Endpoint and
        affine-interpolation evaluations do not use this budget.

    Returns
    -------
    SnowballCouponQuote or PhoenixCouponQuote
        Apply with instrument.with_coupon(**quote). A snowball quote contains
        first_observation_coupon, an annual decimal rate, and quote_convention.
        A Phoenix quote contains coupon_per_period, a decimal rate per
        qualifying observation.

    Raises
    ------
    TypeError
        If an argument has the wrong representation or the quote convention
        is missing for a snowball or supplied for Phoenix.
    ValueError
        If the quote convention is unknown.
    InvalidInputError
        If the quote, settings or repriced terms are invalid.
    UnsupportedOperationError
        If the combination is unsupported or the parameter is not identifiable.
    RootNotBracketedError
        If the supplied endpoints do not bracket the target. Also raised when
        the bracket has no nondegenerate interval in the valid domain.
    NonConvergenceError
        If the iteration budget is exhausted or the bracket converges without a
        price match.
    ComputationFailureError
        If a price, residual or numerical evaluation is non-finite.

    Notes
    -----
    Pricing failures propagate. Monte Carlo solves require an explicit seed;
    call with_resolved_seed() first; tolerances constrain the sampled price
    curve, not its sampling error. Snowballs shift all observation coupons
    relative to the first one, including past observations. The maturity
    convention controls the final coupon. The ternary minimum is a fixed lower
    bound. Rates, brackets and parameter tolerances use annual decimal units
    for snowballs and periodic decimal units for Phoenix. Trials use affine
    interpolation, then bisection. Model support follows the engine, including
    local volatility with finite differences.
    """

@overload
def implied_coupon(
    engine: QuadratureAutocallableEngine
    | FiniteDifferenceAutocallableEngine
    | MonteCarloAutocallableEngine,
    instrument: PhoenixOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real = ...,
    upper_bound: _Real = ...,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> _pricing.PhoenixCouponQuote: ...

class EuropeanOption:
    """European vanilla option.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.

    Raises
    ------
    InvalidInputError
        If strike is nonpositive or non-finite, or expiry precedes
        effective_time.

    Notes
    -----
    Pricing permits valuation before effective_time for this fixed-strike
    terminal payoff. Model data must cover valuation through expiry. Valuation
    after expiry is invalid.
    """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
    ) -> None: ...
    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
    ) -> EuropeanOption:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

class AmericanOption:
    """Vanilla option exercisable throughout its inclusive contract life.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.

    Raises
    ------
    InvalidInputError
        If strike is nonpositive or non-finite, or expiry precedes
        effective_time.
    """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
    ) -> None: ...
    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
    ) -> AmericanOption:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

class CashOrNothingOption:
    """European cash-or-nothing option paying only strictly in the money.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    payout : float
        Positive finite cash payment.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.

    Raises
    ------
    InvalidInputError
        If payout or strike is nonpositive or non-finite, or expiry precedes
        effective_time.
    """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        payout: _Real,
        effective_time: datetime,
        expiry_time: datetime,
    ) -> None: ...
    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        payout: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
    ) -> CashOrNothingOption:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        payout : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def payout(self) -> float:
        """Return the fixed cash payout."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

class AssetOrNothingOption:
    """European asset-or-nothing option paying only strictly in the money.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.

    Raises
    ------
    InvalidInputError
        If strike is nonpositive or non-finite, or expiry precedes
        effective_time.
    """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
    ) -> None: ...
    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
    ) -> AssetOrNothingOption:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

class RateTermStructure:
    """Rate term structure with log-linear discount factors.

    Parameters
    ----------
    reference_time : datetime.datetime
        Inclusive curve reference; factors equal one at this instant.
    times : iterable of datetime.datetime
        Strictly increasing nodes after the reference.
    factors : iterable of float
        Positive finite factors at the nodes; log factors interpolate linearly.

    Raises
    ------
    InvalidInputError
        If nodes or factors are empty or mismatched, the curve has more than
        1,048,576 nodes, times do not increase after the reference, factors are
        nonpositive or non-finite, or implied forward rates are non-finite.

    Notes
    -----
    Uses Actual/365 Fixed by default. Factor nodes interpolate log-linearly.
    A bounded flat quote can accrue on a calendar. Dated curves reject times
    outside their coverage. Negative rates are allowed.
    Constructing a large node curve releases the GIL and polls Python signals
    during core validation.
    """

    def __init__(
        self,
        *,
        reference_time: datetime,
        times: Iterable[datetime],
        factors: Iterable[_Real],
    ) -> None: ...
    @staticmethod
    @overload
    def flat(
        rate: _Real,
        *,
        reference_time: datetime | None = None,
        max_time: None = None,
        calendar: None = None,
    ) -> RateTermStructure:
        """Create a flat curve from a continuously compounded annual rate.

        Parameters
        ----------
        rate : float
            Finite annual rate in decimal units. Negative rates are allowed.
        reference_time : datetime.datetime or None, optional
            Inclusive lower coverage bound. None creates an undated curve.
        max_time : datetime.datetime or None, optional
            Inclusive upper coverage bound. Requires reference_time.
            Equal bounds select a single instant.
        calendar : TradingCalendar or None, optional
            Actual/365 Fixed applies by default. A calendar requires both coverage
            bounds. Open days accrue their elapsed fraction divided by the
            calendar's annualization basis. Closed days contribute zero.

        Returns
        -------
        RateTermStructure
            Owned curve retaining its annual quote and coverage through shifts.
            Calendar transitions within the bounds appear in nodes.

        Raises
        ------
        TypeError
            If max_time is supplied without reference_time, or a calendar is
            supplied without both coverage bounds.
        InvalidInputError
            If the rate or an implied forward is non-finite, or max_time precedes
            reference_time.

        Notes
        -----
        Long calendar scans release the GIL and poll Python signals.
        """

    @staticmethod
    @overload
    def flat(
        rate: _Real,
        *,
        reference_time: datetime,
        max_time: datetime,
        calendar: TradingCalendar | None = None,
    ) -> RateTermStructure: ...
    @property
    def exact_flat_rate(self) -> float | None:
        """Return the scalar rate when all implied forwards are exactly constant.

        This read-only query returns None for nonconstant curves.
        """

    @property
    def reference_time(self) -> datetime | None:
        """Return the inclusive lower coverage bound, or None if undated."""

    @property
    def max_time(self) -> datetime | None:
        """Return the inclusive upper bound, or None for an unbounded flat curve."""

    @property
    def nodes(self) -> tuple[datetime, ...]:
        """Return a copy of factor nodes or calendar transition times."""

    @property
    def factors(self) -> tuple[float, ...]:
        """Return owned node factors including shifts, allowing underflow to zero.

        Raises
        ------
        ComputationFailureError
            If a log factor is non-finite or exponentiation overflows.

        Notes
        -----
        Calendar curves return factors at their transition times.
        Reconstruct factor-node curves from base_factors, then apply
        shifted(parallel_shift).
        Large factor calculations release the GIL and poll Python signals.
        """

    @property
    def base_factors(self) -> tuple[float, ...]:
        """Return original node factors without parallel shifts.

        Quote-based curves have no supplied factors. For factor-node curves, pass
        these factors with reference_time and nodes to RateTermStructure, then call
        shifted(parallel_shift).
        """

    @property
    def parallel_shift(self) -> float:
        """Return the accumulated node-curve parallel shift in decimal units.

        Quote-based curves include shifts in their rate and return zero here.
        """

    def factor(self, start_time: datetime, end_time: datetime) -> float:
        """Return the factor over an ordered, covered interval.

        Parameters
        ----------
        start_time, end_time : datetime.datetime
            Ordered interval endpoints.

        Returns
        -------
        float
            Interval factor; underflow to zero is allowed.

        Raises
        ------
        InvalidInputError
            If endpoints are reversed or outside curve coverage.
        ComputationFailureError
            If the log factor is non-finite or exponentiation overflows.
        """

    def log_factor(self, start_time: datetime, end_time: datetime) -> float:
        """Return the log factor over an ordered, covered interval.

        Parameters
        ----------
        start_time, end_time : datetime.datetime
            Ordered interval endpoints.

        Returns
        -------
        float
            Log of the interval factor, using the curve's accrual convention.

        Raises
        ------
        InvalidInputError
            If endpoints are reversed or outside curve coverage.
        ComputationFailureError
            If the result is non-finite.
        """

    def forward_rate(self, time: datetime) -> float:
        """Return the right-hand instantaneous forward rate.

        Parameters
        ----------
        time : datetime.datetime
            Query instant. The coverage endpoint uses its left interval.

        Returns
        -------
        float
            Continuously compounded forward rate in Actual/365 Fixed decimal units.

        Raises
        ------
        InvalidInputError
            If the instant is outside curve coverage.
        """

    def shifted(self, shift: _Real) -> RateTermStructure:
        """Return a parallel-shifted copy of this curve.

        Parameters
        ----------
        shift : float
            Finite additive rate shift in the curve's annual quote units.

        Returns
        -------
        RateTermStructure
            Independent curve with the source curve's coverage bounds.

        Raises
        ------
        InvalidInputError
            If the shift or resulting rates are non-finite.
        """

class BlackScholesMertonParameters:
    """Black-Scholes-Merton (BSM) model parameters.

    Parameters
    ----------
    risk_free_rate : float or RateTermStructure
        Continuously compounded risk-free rate or owned rate curve.
    dividend_yield : float or RateTermStructure
        Continuously compounded dividend yield or owned rate curve.
    volatility : float
        Nonnegative finite annualized log-return volatility in decimal units.
        Zero selects the exact deterministic path implied by the rate curves.

    variance_time_convention : {"actual_365_fixed", "business"}, optional
        Volatility annualization and variance clock. The Rust default is
        actual_365_fixed. The rate curves define rate and dividend accrual.
    calendar : TradingCalendar or None, optional
        Required for business time and rejected for actual_365_fixed. Business
        time accumulates uniformly over each trading date's 24 hours, divided
        by the calendar's fixed annualization basis; closed dates contribute
        zero. Contract observation calendars are independent. Replacement
        preserves omitted volatility values without unit conversion when
        changing the clock.

    Raises
    ------
    InvalidInputError
        If scalar rates are non-finite or volatility is negative or non-finite.
    """

    def __init__(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure,
        dividend_yield: _Real | RateTermStructure,
        volatility: _Real,
        variance_time_convention: Literal["actual_365_fixed", "business"] = ...,
        calendar: TradingCalendar | None = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure | EllipsisType = ...,
        dividend_yield: _Real | RateTermStructure | EllipsisType = ...,
        volatility: _Real | EllipsisType = ...,
        variance_time_convention: Literal["actual_365_fixed", "business"]
        | EllipsisType = ...,
        calendar: TradingCalendar | None | EllipsisType = ...,
    ) -> BlackScholesMertonParameters:
        """Return a validated copy with the supplied fields applied.

        Omit a field or pass ``Ellipsis`` to use its instance value.

        Parameters
        ----------
        risk_free_rate : float or RateTermStructure, optional
            Continuously compounded risk-free rate or discount curve.
        dividend_yield : float or RateTermStructure, optional
            Continuously compounded dividend yield or curve.
        volatility : float, optional
            Nonnegative annualized log-return volatility.
        variance_time_convention : {'actual_365_fixed', 'business'}, optional
            Clock for accumulating variance.
        calendar : TradingCalendar or None, optional
            Calendar for business time. Pass ``None`` to clear it.

        Returns
        -------
        object
            Validated copy of the same class.

        Raises
        ------
        InvalidInputError
            If the merged fields fail model validation.
        TypeError
            If a representation or keyword is invalid.
        ValueError
            If the variance_time_convention choice is unknown.
        """

    @property
    def flat_risk_free_rate(self) -> float:
        """Return the scalar rate for dated or undated constant curves.

        Use ``risk_free_curve`` to preserve coverage when passing rates to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def flat_dividend_yield(self) -> float:
        """Return the scalar yield for dated or undated constant curves.

        Use ``dividend_curve`` to preserve coverage when passing yields to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def risk_free_curve(self) -> RateTermStructure:
        """Return an owned copy of the risk-free curve."""

    @property
    def dividend_curve(self) -> RateTermStructure:
        """Return an owned copy of the dividend curve."""

    @property
    def volatility(self) -> float:
        """Return nonnegative finite annualized volatility in decimal units."""

    @property
    def variance_time_convention(self) -> Literal["actual_365_fixed", "business"]:
        """Return the model's variance time convention."""

    @property
    def calendar(self) -> TradingCalendar | None:
        """Return an owned variance calendar, or None for Actual/365 Fixed."""

class HestonParameters:
    """Heston stochastic-volatility parameters under the risk-neutral measure.

    Variance parameters use Actual/365 Fixed. The rate curves define rate
    and dividend accrual independently.

    Parameters
    ----------
    risk_free_rate, dividend_yield : float or RateTermStructure
        Continuously compounded annual rates or owned deterministic curves.
    initial_variance : float
        Variance at valuation; 20% initial volatility means 0.04 variance.
    long_run_variance : float
        Long-run variance level theta.
    mean_reversion_speed : float
        Mean-reversion coefficient kappa, with time measured in years.
    vol_of_vol : float
        Volatility-of-volatility parameter xi in dv = kappa * (theta - v) dt +
        xi * sqrt(v) dW.
    correlation : float
        Correlation between the asset and variance Brownian motions in [-1, 1],
        including endpoints.

    Raises
    ------
    InvalidInputError
        For non-finite inputs, negative variance parameters or invalid
        correlation.

    Notes
    -----
    Zero parameters and violations of the Feller condition (2 * kappa * theta
    >= xi**2) are accepted. AnalyticHestonEuropeanEngine prices European
    options; FiniteDifferenceHestonVanillaEngine prices European and American
    options. Requested Greeks have status "unsupported"; implied-parameter
    solvers raise UnsupportedOperationError. Numeric conversion rejects
    booleans. Replacement uses Rust validation and returns a separate owned
    model.
    """

    def __init__(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure,
        dividend_yield: _Real | RateTermStructure,
        initial_variance: _Real,
        long_run_variance: _Real,
        mean_reversion_speed: _Real,
        vol_of_vol: _Real,
        correlation: _Real,
    ) -> None: ...
    def replace(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure | EllipsisType = ...,
        dividend_yield: _Real | RateTermStructure | EllipsisType = ...,
        initial_variance: _Real | EllipsisType = ...,
        long_run_variance: _Real | EllipsisType = ...,
        mean_reversion_speed: _Real | EllipsisType = ...,
        vol_of_vol: _Real | EllipsisType = ...,
        correlation: _Real | EllipsisType = ...,
    ) -> HestonParameters:
        """Return a validated copy with the supplied fields applied.

        Omit a field or pass ``Ellipsis`` to use its instance value.

        Parameters
        ----------
        risk_free_rate : float or RateTermStructure, optional
            Continuously compounded risk-free rate or discount curve.
        dividend_yield : float or RateTermStructure, optional
            Continuously compounded dividend yield or curve.
        initial_variance : float, optional
            Initial instantaneous variance.
        long_run_variance : float, optional
            Long-run mean variance.
        mean_reversion_speed : float, optional
            Rate of mean reversion of variance.
        vol_of_vol : float, optional
            Volatility of the variance process.
        correlation : float, optional
            Correlation between the spot and variance shocks.

        Returns
        -------
        object
            Validated copy of the same class.

        Raises
        ------
        InvalidInputError
            If the merged fields fail model validation.
        TypeError
            If a representation or keyword is invalid.
        """

    @property
    def flat_risk_free_rate(self) -> float:
        """Return the scalar rate for dated or undated constant curves.

        Use ``risk_free_curve`` to preserve coverage when passing rates to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def flat_dividend_yield(self) -> float:
        """Return the scalar yield for dated or undated constant curves.

        Use ``dividend_curve`` to preserve coverage when passing yields to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def risk_free_curve(self) -> RateTermStructure:
        """Return an owned copy of the risk-free curve."""

    @property
    def dividend_curve(self) -> RateTermStructure:
        """Return an owned copy of the dividend curve."""

    @property
    def initial_variance(self) -> float:
        """Return instantaneous variance at valuation."""

    @property
    def long_run_variance(self) -> float:
        """Return the long-run variance level."""

    @property
    def mean_reversion_speed(self) -> float:
        """Return mean-reversion speed per year."""

    @property
    def vol_of_vol(self) -> float:
        """Return the volatility-of-volatility parameter xi."""

    @property
    def correlation(self) -> float:
        """Return the correlation between the asset and variance Brownian motions."""

    @property
    def variance_time_convention(self) -> Literal["actual_365_fixed"]:
        """Return the model's variance time convention."""

    @property
    def calendar(self) -> None:
        """Return an owned variance calendar, or None for Actual/365 Fixed."""

class LocalVolatilitySurface:
    """Local-volatility table indexed by time (rows) and absolute spot (columns).

    Parameters
    ----------
    times : iterable of datetime.datetime
        At least two strictly increasing instants; the first is the reference.
    spots : iterable of float
        At least two strictly increasing positive finite prices.
    values : iterable of iterable of float
        Rectangular positive finite annualized volatilities (20% is 0.2).

    Raises
    ------
    InvalidInputError
        If the table shape, nodes or values are invalid, or the table exceeds
        16,777,216 cells.

    Notes
    -----
    Local volatility interpolates bilinearly in time and absolute spot price,
    using Actual/365 Fixed year fractions. Time extrapolation is rejected;
    extrapolation in the spot dimension holds the nearest endpoint volatility
    constant. Inputs are copied. Properties return owned copies; spot changes
    and time rolls never translate the surface. Native conversion errors reject
    booleans, dates, timezone-aware datetimes and invalid iterable elements.
    Construction polls Python signals. Large tables release the GIL during
    native validation and copying.
    """

    def __init__(
        self,
        *,
        times: Iterable[datetime],
        spots: Iterable[_Real],
        values: Iterable[Iterable[_Real]],
    ) -> None: ...
    @property
    def times(self) -> tuple[datetime, ...]:
        """Return copied absolute time nodes as datetimes."""

    @property
    def spots(self) -> tuple[float, ...]:
        """Return copied absolute price nodes."""

    @property
    def values(self) -> tuple[tuple[float, ...], ...]:
        """Return copied volatility rows, indexed by time then price."""

    @property
    def maximum_volatility(self) -> float:
        """Return the largest supplied annualized volatility."""

    def volatility(self, time: datetime, spot: _Real) -> float:
        """Interpolate sigma at an absolute time and positive spot.

        Parameters
        ----------
        time : datetime.datetime
            Covered query instant.
        spot : float
            Positive finite underlying price; extrapolation holds endpoint
            volatility constant.

        Returns
        -------
        float
            Annualized local volatility in decimal units.

        Raises
        ------
        InvalidInputError
            If time is outside coverage or spot is nonpositive or non-finite.
        """

class LocalVolatilityParameters:
    """Local-volatility model parameters.

    Parameters
    ----------
    risk_free_rate, dividend_yield : float or RateTermStructure
        Finite continuously compounded rates or validated rate curves.
    surface : LocalVolatilitySurface
        Validated surface in absolute time and price coordinates.

    variance_time_convention : {"actual_365_fixed", "business"}, optional
        Volatility annualization and variance clock. The Rust default is
        actual_365_fixed. The rate curves define rate and dividend accrual.
    calendar : TradingCalendar or None, optional
        Required for business time and rejected for actual_365_fixed. Business
        time accumulates uniformly over each trading date's 24 hours, divided
        by the calendar's fixed annualization basis; closed dates contribute
        zero. Contract observation calendars are independent. Replacement
        preserves omitted volatility values without unit conversion when
        changing the clock.

    Raises
    ------
    InvalidInputError
        If a scalar rate is non-finite.

    Notes
    -----
    Surface and curve coverage are checked by the context and during pricing
    over the required remaining horizons. The one-dimensional finite-difference
    engines support price, delta and gamma with deterministic rate curves.
    """

    def __init__(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure,
        dividend_yield: _Real | RateTermStructure,
        surface: LocalVolatilitySurface,
        variance_time_convention: Literal["actual_365_fixed", "business"] = ...,
        calendar: TradingCalendar | None = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        risk_free_rate: _Real | RateTermStructure | EllipsisType = ...,
        dividend_yield: _Real | RateTermStructure | EllipsisType = ...,
        surface: LocalVolatilitySurface | EllipsisType = ...,
        variance_time_convention: Literal["actual_365_fixed", "business"]
        | EllipsisType = ...,
        calendar: TradingCalendar | None | EllipsisType = ...,
    ) -> LocalVolatilityParameters:
        """Return a validated copy with the supplied fields applied.

        Omit a field or pass ``Ellipsis`` to use its instance value.

        Parameters
        ----------
        risk_free_rate : float or RateTermStructure, optional
            Continuously compounded risk-free rate or discount curve.
        dividend_yield : float or RateTermStructure, optional
            Continuously compounded dividend yield or curve.
        surface : LocalVolatilitySurface, optional
            Local volatility by absolute timestamp and spot.
        variance_time_convention : {'actual_365_fixed', 'business'}, optional
            Clock for accumulating variance.
        calendar : TradingCalendar or None, optional
            Calendar for business time. Pass ``None`` to clear it.

        Returns
        -------
        object
            Validated copy of the same class.

        Raises
        ------
        InvalidInputError
            If the merged fields fail model validation.
        TypeError
            If a representation or keyword is invalid.
        ValueError
            If the variance_time_convention choice is unknown.
        """

    @property
    def surface(self) -> LocalVolatilitySurface:
        """Return an owned copy of the fixed surface."""

    @property
    def flat_risk_free_rate(self) -> float:
        """Return the scalar rate for dated or undated constant curves.

        Use ``risk_free_curve`` to preserve coverage when passing rates to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def flat_dividend_yield(self) -> float:
        """Return the scalar yield for dated or undated constant curves.

        Use ``dividend_curve`` to preserve coverage when passing yields to
        constructors or replacements.

        Raises
        ------
        UnsupportedOperationError
            If the curve is nonconstant.
        """

    @property
    def risk_free_curve(self) -> RateTermStructure:
        """Return an owned copy of the risk-free curve."""

    @property
    def dividend_curve(self) -> RateTermStructure:
        """Return an owned copy of the dividend curve."""

    @property
    def variance_time_convention(self) -> Literal["actual_365_fixed", "business"]:
        """Return the model's variance time convention."""

    @property
    def calendar(self) -> TradingCalendar | None:
        """Return an owned variance calendar, or None for Actual/365 Fixed."""

class TradingCalendar:
    """Trading calendar with a fixed annualization basis.

    Notes
    -----
    Use the calendar factory functions to construct instances. Calendars with
    equal bases, normalized overrides and annualization bases compare equal.
    Empty overrides retain the base calendar's kind.
    Long searches and date counts release the GIL and poll Python signals.
    """

    def __new__(cls, _token: Never, /) -> Self: ...
    @property
    def trading_days_per_year(self) -> int:
        """Return the positive calendar annualization basis."""

    def is_trading_day(self, value: date) -> bool:
        """Return whether a date is open in this calendar.

        Parameters
        ----------
        value : datetime.date
            Date to test; datetime values are not accepted.

        Returns
        -------
        bool
            Whether the date is a trading day, including explicit overrides.
        """

    def adjust(
        self, nominal: date, convention: Literal["following", "preceding"]
    ) -> date:
        """Find a trading date in the selected direction, including the input date.

        Parameters
        ----------
        nominal : datetime.date
            Unadjusted date.
        convention : {'following', 'preceding'}
            Direction to search.

        Returns
        -------
        datetime.date
            First trading date encountered.

        Raises
        ------
        InvalidInputError
            If the Rust core's supported date range is exhausted.
        ValueError
            If the resulting date is outside Python's years 1 through 9999. For
            example, preceding adjustment of a closed datetime.date.min cannot be
            converted back to a Python date.
        """

    def trading_days_between(self, start: date, end: date) -> int:
        """Count trading dates in the half-open interval [start, end).

        Parameters
        ----------
        start, end : datetime.date
            Ordered interval endpoints.

        Returns
        -------
        int
            Number of trading dates.

        Raises
        ------
        InvalidInputError
            If end precedes start.
        """

    def trading_year_fraction(self, start: date, end: date) -> float:
        """Return trading-day count divided by the calendar annualization basis.

        Parameters
        ----------
        start, end : datetime.date
            Ordered endpoints of the half-open interval [start, end).

        Returns
        -------
        float
            Trading-year fraction.

        Raises
        ------
        InvalidInputError
            If end precedes start.
        """

    @staticmethod
    def weekdays() -> TradingCalendar:
        """Create a Monday-through-Friday calendar with a 261-day basis.

        Returns
        -------
        TradingCalendar
            Calendar with the stated annualization basis.
        """

    @staticmethod
    def all_days() -> TradingCalendar:
        """Create a calendar with every date open and a 365-day basis.

        Returns
        -------
        TradingCalendar
            Calendar with the stated annualization basis.
        """

    @staticmethod
    def sse() -> TradingCalendar:
        """Create a Shanghai Stock Exchange (SSE) calendar with a 243-day basis.

        Returns
        -------
        TradingCalendar
            Calendar with the stated annualization basis.

        Notes
        -----
        Uses recorded and forecast weekday closures for 1991-2099, and weekdays
        outside that range. Forecasts omit ad-hoc closures.
        """

    @staticmethod
    def custom(
        *,
        base: TradingCalendar,
        closed_dates: Iterable[date] = (),
        open_dates: Iterable[date] = (),
        trading_days_per_year: SupportsIndex | None = None,
    ) -> TradingCalendar:
        """Derive a calendar from a base calendar and open and closed date overrides.

        Parameters
        ----------
        base : TradingCalendar
            Base calendar.
        closed_dates : iterable of date, optional
            Dates forced closed; duplicates and unsorted input are accepted.
        open_dates : iterable of date, optional
            Dates forced open, including weekends; must not also be closed.
        trading_days_per_year : int or None, optional
            Positive annualization basis, or None to retain the base basis.

        Returns
        -------
        TradingCalendar
            Calendar with normalized overrides and the selected annualization
            basis.

        Raises
        ------
        InvalidInputError
            If a date is both open and closed, or the annualization basis is
            nonpositive.

        Notes
        -----
        Date conversion polls Python signals. Large override merges release the GIL
        and poll Python signals during normalization.
        """

class ObservationSchedule:
    """Ordered observation times with sequence access.

    Parameters
    ----------
    times : iterable of datetime.datetime
        Strictly increasing observation timestamps; empty input is valid.
    start_time, end_time : datetime.datetime
        Inclusive validation bounds, with start_time at or before end_time.
    calendar : TradingCalendar, optional
        Calendar used to validate each observation date. Omission or Ellipsis
        inherits times.calendar for an ObservationSchedule, otherwise weekdays.

    Raises
    ------
    InvalidInputError
        If life bounds are reversed, the count exceeds 4,194,304, times are
        unordered or outside life, or an observation date is closed.

    Notes
    -----
    Construct from explicit times, or use fixed_interval or monthly. Bounds and
    calendar validate the input; the schedule owns its times and calendar. The
    times property returns a copy; forward and reverse iteration retrieve
    timestamps lazily and retain the schedule owner. Integer indexing accepts
    negative indices, rejects bool, and raises IndexError outside the sequence.
    Slices return independent schedules with the same calendar. Decreasing
    selections raise InvalidInputError. Slice bounds and steps accept integers
    excluding bool; a zero step raises ValueError. len(schedule) counts
    observations. Long validation and slicing release the GIL and poll Python
    signals.
    """

    def __init__(
        self,
        *,
        times: Iterable[datetime],
        start_time: datetime,
        end_time: datetime,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the calendar used to validate the schedule."""

    @property
    def times(self) -> tuple[datetime, ...]:
        """Return a copy of the strictly ordered observation times."""

    def __len__(self) -> int: ...
    @overload
    def __getitem__(self, index: SupportsIndex) -> datetime: ...
    @overload
    def __getitem__(self, index: slice) -> ObservationSchedule: ...
    def __iter__(self) -> Iterator[datetime]: ...
    def __reversed__(self) -> Iterator[datetime]: ...
    @staticmethod
    def fixed_interval(
        *,
        start_time: datetime,
        end_time: datetime,
        interval_days: SupportsIndex,
        observation_clock_time: time,
        calendar: TradingCalendar = ...,
    ) -> ObservationSchedule:
        """Create adjusted observations at positive fixed calendar-day intervals.

        Parameters
        ----------
        start_time : datetime.datetime
            First timestamp of the interval.
        end_time : datetime.datetime
            Last timestamp of the interval.
        interval_days : int
            Positive calendar-day spacing of unadjusted observations, up to 2**63 -
            1.
        observation_clock_time : datetime.time
            Required observation time of day, without timezone information.
        calendar : TradingCalendar, optional
            Trading calendar. Defaults to weekdays with a 261-day basis.

        Returns
        -------
        ObservationSchedule
            Ordered observation times and their validation calendar.

        Raises
        ------
        InvalidInputError
            If end_time precedes start_time, interval_days is nonpositive, or
            the schedule exceeds 4,194,304 observations.
        TypeError
            If interval_days is not an integer or is bool.
        OverflowError
            If interval_days is outside the signed 64-bit range.

        Notes
        -----
        Exclude start_time and include candidates through end_time. Following
        adjustment merges collisions and stops before crossing ``end_time``;
        ``end_time`` need not appear.
        Long scans release the GIL and poll Python signals.
        """

    @staticmethod
    def monthly(
        *,
        start_time: datetime,
        end_time: datetime,
        first_observation_month: SupportsIndex,
        observation_clock_time: time,
        calendar: TradingCalendar = ...,
    ) -> ObservationSchedule:
        """Create monthly observations anchored to the start_time day.

        Parameters
        ----------
        start_time : datetime.datetime
            First timestamp of the interval.
        end_time : datetime.datetime
            Last timestamp of the interval.
        first_observation_month : int
            Positive month offset from start_time to the first observation.
        observation_clock_time : datetime.time
            Required observation time of day, without timezone information.
        calendar : TradingCalendar, optional
            Trading calendar. Defaults to weekdays with a 261-day basis.

        Returns
        -------
        ObservationSchedule
            Ordered observation times and their validation calendar.

        Raises
        ------
        InvalidInputError
            If end_time precedes start_time, first_observation_month is
            nonpositive, or the schedule exceeds 4,194,304 observations.

        Notes
        -----
        Clamp each candidate to its month end while retaining the original
        starting-day anchor for later months. Exclude start_time and include
        candidates through end_time. Following adjustment merges collisions and
        stops before crossing ``end_time``; ``end_time`` need not appear.
        Long scans release the GIL and poll Python signals.
        """

class PricingContext:
    """Market snapshot for one valuation instant.

    Parameters
    ----------
    model_parameters : model object
        A BlackScholesMertonParameters, LocalVolatilityParameters, or
        HestonParameters object with validated rates and volatility inputs.
    spot_price : float
        Positive finite underlying spot price.
    valuation_time : datetime.datetime
        Valuation time.

    Raises
    ------
    InvalidInputError
        If spot_price is nonpositive or non-finite or valuation_time is outside
        either rate curve or the local-volatility surface. Contract-life and
        expiry coverage checks occur at pricing.
    """

    def __init__(
        self,
        *,
        model_parameters: BlackScholesMertonParameters
        | LocalVolatilityParameters
        | HestonParameters,
        spot_price: _Real,
        valuation_time: datetime,
    ) -> None: ...
    def replace(
        self,
        *,
        model_parameters: BlackScholesMertonParameters
        | LocalVolatilityParameters
        | HestonParameters
        | EllipsisType = ...,
        spot_price: _Real | EllipsisType = ...,
        valuation_time: datetime | EllipsisType = ...,
    ) -> PricingContext:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        model_parameters : object, optional
            Replacement field.
        spot_price : object, optional
            Replacement field.
        valuation_time : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def model_parameters(
        self,
    ) -> BlackScholesMertonParameters | LocalVolatilityParameters | HestonParameters:
        """Return an owned copy of the model parameters."""

    @property
    def spot_price(self) -> float:
        """Return positive finite underlying spot price."""

    @property
    def valuation_time(self) -> datetime:
        """Return valuation time."""

class _PricingMethods[Instrument]:
    """Shared pricing signatures; concrete engines specify supported contracts."""

    def greek_method(
        self, instrument: Instrument, context: PricingContext
    ) -> GreekMethod:
        """Return the Greek estimation method and its potential shift controls.

        Checks model applicability; pricing validates life and history.

        Parameters
        ----------
        instrument : object
            Contract supported by this engine.
        context : PricingContext
            Market snapshot.

        Returns
        -------
        GreekMethod
            Method name and the shift controls this estimation path may use.

        Raises
        ------
        KiyosiError
            If the model is unsupported by this engine.
        """

    def price(self, instrument: Instrument, context: PricingContext) -> float:
        """Return the price.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.

        Returns
        -------
        float
            Present value of remaining contractual payments.

        Raises
        ------
        KiyosiError
            If domain validation, engine applicability or numerical pricing fails.
        """

    def price_with_greeks(
        self,
        instrument: Instrument,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Before expiry, requested Greeks use scalar numerical differences with
        the request's shift controls. Omitted controls use engine defaults.
        """

class AnalyticEuropeanEngine(_PricingMethods[EuropeanOption]):
    """Analytic European vanilla pricing with deterministic rate curves.

    See Also
    --------
    EuropeanOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...
    def price_with_greeks(
        self,
        instrument: EuropeanOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Uses analytic Greeks at positive volatility before expiry and scalar
        differences at zero volatility. At expiry, supported Greeks use exact
        payoff derivatives; spot derivatives are undefined at the strike and
        time Greeks are absent. Use numerical_greeks for scalar differences.
        """

class AnalyticHestonEuropeanEngine(_PricingMethods[EuropeanOption]):
    """Price European calls and puts under Heston by adaptive Fourier integration.

    Parameters
    ----------
    absolute_tolerance : float, optional
        Finite nonnegative tolerance in price units; defaults to 1e-8.
    relative_tolerance : float, optional
        Finite nonnegative relative tolerance; defaults to 1e-8.
    max_evaluations : int, optional
        Positive per-quote characteristic-function budget; defaults to
        1,000,000.

    Raises
    ------
    InvalidInputError
        If tolerances are invalid or both zero, or the budget is zero.

    Notes
    -----
    Supports HestonParameters and EuropeanOption only, including zero variance
    parameters and correlation endpoints. Deterministic rates may be curves.
    The target price error is absolute_tolerance + relative_tolerance *
    abs(price). Integration compares the sum of analytic bounds and four times
    the sampled quadrature error estimate with that target. The budget counts
    Heston and control-variate characteristic-function evaluations. Expiry and
    deterministic-variance branches need no evaluations. Requested Greeks have
    status "unsupported"; implied-parameter solvers raise
    UnsupportedOperationError. Pricing releases the GIL for core computation,
    with independent state for concurrent calls.
    """

    def price_strikes(
        self,
        instrument: EuropeanOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price European calls or puts across strikes on one market snapshot.

        Parameters
        ----------
        instrument : EuropeanOption
            Template supplying direction and dates.
        context : PricingContext
            Heston market snapshot.
        strikes : iterable of float
            Up to 1,048,576 finite positive strikes in the desired output order.
            Duplicates count toward the limit.

        Returns
        -------
        tuple of float
            Prices in input order, including duplicates. An empty input
            validates the market and returns an empty tuple.

        Raises
        ------
        KiyosiError
            If applicability, coverage, strike count, strike or numerical checks
            fail.
        TypeError, ValueError, OverflowError
            If an input representation is invalid.

        Notes
        -----
        Groups of up to 16,384 distinct strikes can share a fast Fourier transform
        with interpolation. Other quotes share transform samples and retain
        adaptive convergence budgets. Excessive total Fourier work raises
        InvalidInputError. Pricing releases the GIL and cancellation returns no
        partial result.
        """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        absolute_tolerance: _Real = ...,
        relative_tolerance: _Real = ...,
        max_evaluations: SupportsIndex = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        absolute_tolerance: _Real | EllipsisType = ...,
        relative_tolerance: _Real | EllipsisType = ...,
        max_evaluations: SupportsIndex | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        absolute_tolerance : object, optional
            Replacement field.
        relative_tolerance : object, optional
            Replacement field.
        max_evaluations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def absolute_tolerance(self) -> float:
        """Return the absolute tolerance in price units."""

    @property
    def relative_tolerance(self) -> float:
        """Return the dimensionless relative tolerance."""

    @property
    def max_evaluations(self) -> int:
        """Return the characteristic-function budget per quote."""

    def price(self, instrument: EuropeanOption, context: PricingContext) -> float:
        """Return the price.

        Parameters
        ----------
        instrument : EuropeanOption
            European call or put; valuation may precede effective_time.
        context : PricingContext
            Heston market snapshot; initial variance is at valuation. Rate/dividend
            curves must cover valuation through expiry.

        Returns
        -------
        float
            Price, or intrinsic payoff at the expiry instant.

        Raises
        ------
        UnsupportedOperationError
            For unsupported instruments or models, including at expiry.
        InvalidInputError
            If valuation follows expiry or lies outside curve coverage.
        NonConvergenceError
            If the budget or numerical resolution cannot meet the estimated target.
        ComputationFailureError
            For invalid numerical intermediates or prices.
        """

    def price_with_greeks(
        self,
        instrument: EuropeanOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Requested Greeks have status "unsupported". Bump controls are
        validated but unused; numerical_greeks rejects Heston.
        """

class BjerksundStenslandVanillaEngine(_PricingMethods[AmericanOption]):
    """Bjerksund-Stensland 2002 American approximation with flat rates.

    See Also
    --------
    AmericanOption : Supported contract.

    Notes
    -----
    Requires BSM with constant rates. At positive volatility before expiry,
    negative transformed interest rates (risk-free rate for calls, dividend
    yield for puts) and invalid exercise boundaries raise
    UnsupportedOperationError. The boundaries decrease over time and exceed
    the strike. Zero volatility uses exact deterministic exercise. At expiry
    the engine returns intrinsic value.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class AnalyticDigitalEngine(
    _PricingMethods[CashOrNothingOption | AssetOrNothingOption]
):
    """Analytic European digital pricing with deterministic rate curves.

    See Also
    --------
    CashOrNothingOption : Supported contract.
    AssetOrNothingOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...
    def price_with_greeks(
        self,
        instrument: CashOrNothingOption | AssetOrNothingOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Delta and gamma are analytic at positive volatility before expiry. At zero
        volatility they use scalar differences. Other Greeks use numerical
        differences with the supplied shifts. At expiry spot Greeks use the
        supplied terminal-payoff stencils. Use numerical_greeks for scalar-only
        differences.
        """

class CoxRossRubinsteinBarrierEngine(_PricingMethods[BarrierOption]):
    """Flat-rate Cox-Ross-Rubinstein tree pricing.

    Parameters
    ----------
    step_count : int, optional
        Number of tree time steps, from 1 through 1,000,000.

    Raises
    ------
    InvalidInputError
        If step_count is outside 1 through 1,000,000. Pricing paths that roll
        back every tree level also reject counts above 16,000.

    See Also
    --------
    BarrierOption : Supported contract.

    Notes
    -----
    Defaults to 256 steps.
    Reflected trees and sparse schedules can exceed 16,000 steps when
    their rollback fits the work budget.
    For requests from 256 through 16,000 steps, the engine can refine
    the time grid to align a node with a continuous barrier. It uses
    analytic pricing when alignment exceeds the refinement budget.
    Delta and gamma use tree nodes or scalar differences on the analytic
    path. Other Greeks are absent.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self, *, step_count: SupportsIndex = ...) -> None: ...
    def replace(self, *, step_count: SupportsIndex | EllipsisType = ...) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        step_count : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def step_count(self) -> int:
        """Return the configured number of binomial time steps."""

    def price_with_greeks(
        self,
        instrument: BarrierOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        At positive volatility before expiry delta and gamma use tree nodes. Zero
        volatility uses scalar differences. Other Greeks are unsupported. At expiry
        spot Greeks use terminal-payoff stencils with the request's shifts.
        Use numerical_greeks for scalar differences throughout.
        """

class QuadratureBarrierEngine(_PricingMethods[BarrierOption]):
    """Flat-rate quadrature pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Base number of spatial intervals, at least 4; defaults to 512. Event
        boundaries may add intervals; Simpson panels round up to even.
    integration_standard_deviations : float, optional
        Positive finite integration extent in standard deviations; defaults to
        8.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 4 or integration_standard_deviations is
        nonpositive or non-finite.
        Gaussian grid pricing also raises this if the estimated grid or
        transition workspace exceeds 256 MiB, or rollback exceeds one
        billion node and cell visits.
        Simpson integration, when used, rejects more than 250 million panels
        across all sections.

    See Also
    --------
    BarrierOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        integration_standard_deviations: _Real = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        integration_standard_deviations: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        integration_standard_deviations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def integration_standard_deviations(self) -> float:
        """Return the integration extent in standard deviations."""

class QuadratureDigitalEngine(
    _PricingMethods[CashOrNothingOption | AssetOrNothingOption]
):
    """Flat-rate quadrature pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Base number of spatial intervals, at least 4; defaults to 512. Event
        boundaries may add intervals; Simpson panels round up to even.
    integration_standard_deviations : float, optional
        Positive finite integration extent in standard deviations; defaults to
        8.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 4 or integration_standard_deviations is
        nonpositive or non-finite.
        Gaussian grid pricing also raises this if the estimated grid or
        transition workspace exceeds 256 MiB, or rollback exceeds one
        billion node and cell visits.
        Simpson integration, when used, rejects more than 250 million panels
        across all sections.

    See Also
    --------
    CashOrNothingOption : Supported European cash payment.
    AssetOrNothingOption : Supported European asset payment.

    Notes
    -----
    Uses Simpson integration on the paying side of the strike under flat-rate
    BSM. The extent is centered on the payment-weighted normal density; omitted
    tails are zero. Equality at expiry pays zero. Check step-count and extent
    convergence separately; completion provides no error estimate. Numerical
    Greeks also require bump convergence checks.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        integration_standard_deviations: _Real = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        integration_standard_deviations: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        integration_standard_deviations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def integration_standard_deviations(self) -> float:
        """Return the integration extent in standard deviations."""

class QuadratureVanillaEngine(_PricingMethods[EuropeanOption | AmericanOption]):
    """Flat-rate quadrature pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Base number of spatial intervals, at least 4; defaults to 512. Event
        boundaries may add intervals; Simpson panels round up to even.
    time_step_count : int, optional
        American exercise intervals, at least 1, with a default of 200.
        European pricing ignores this setting.
    integration_standard_deviations : float, optional
        Positive finite integration extent in standard deviations; defaults to
        8.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 4 or integration_standard_deviations is
        nonpositive or non-finite.
        Gaussian grid pricing also raises this if the estimated grid or
        transition workspace exceeds 256 MiB, or rollback exceeds one
        billion node and cell visits.
        Simpson integration, when used, rejects more than 250 million panels
        across all sections.
        Also raised if time_step_count is below 1.

    See Also
    --------
    EuropeanOption : Supported contract.
    AmericanOption : Supported contract.

    Notes
    -----
    Uses Simpson integration for European options and Gaussian backward
    induction with piecewise cubic continuation interpolation for American
    options. American calls with nonnegative rates and nonpositive dividend
    yields use the analytic European price. American puts use it when rates
    are nonpositive and dividend yields are nonnegative. With one exercise interval,
    American pricing takes the greater of immediate exercise and the analytic
    European price without using a spatial grid. With more intervals both
    values are lower bounds on the rollback price. Requires flat-rate BSM
    parameters. Check spatial, time and integration-extent convergence
    separately; fixed-grid completion does not estimate error. Higher Greeks
    near exercise boundaries also require bump convergence checks.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        time_step_count: SupportsIndex = ...,
        integration_standard_deviations: _Real = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        time_step_count: SupportsIndex | EllipsisType = ...,
        integration_standard_deviations: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        time_step_count : object, optional
            Replacement field.
        integration_standard_deviations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def time_step_count(self) -> int:
        """Return the configured American exercise interval count."""

    @property
    def integration_standard_deviations(self) -> float:
        """Return the integration extent in standard deviations."""

    def price_strikes(
        self,
        instrument: AmericanOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price American options at multiple strikes on one continuation curve.

        Parameters
        ----------
        instrument : AmericanOption
            Template for option direction and dates.
        context : PricingContext
            Flat-rate Black–Scholes–Merton snapshot.
        strikes : iterable of float
            Up to 1,048,576 finite positive strikes, including duplicates.

        Returns
        -------
        tuple of float
            Prices in strike order, preserving duplicates.

        Raises
        ------
        InvalidInputError
            If the batch exceeds the strike limit or one billion estimated
            rollback and query visits.
        KiyosiError
            If contract, market, strike or pricing validation fails.
        OSError
            If interrupted.
        """

class CoxRossRubinsteinVanillaEngine(_PricingMethods[EuropeanOption | AmericanOption]):
    """Flat-rate Cox-Ross-Rubinstein tree pricing.

    Parameters
    ----------
    step_count : int, optional
        Number of tree time steps, from 1 through 1,000,000.
    rollback_tolerance : float or None, optional
        Positive absolute price tolerance for discarded lattice tails in
        American pricing, Greeks, and implied volatility. The default,
        ``None``, uses the full rollback.

    Raises
    ------
    InvalidInputError
        If step_count is outside 1 through 1,000,000. Pricing paths that roll
        back every tree level also reject counts above 16,000.

    Notes
    -----
    Accepts EuropeanOption and AmericanOption.
    Defaults to 256 steps.
    Grid discretization and rounding errors are separate. Greek stencils
    can tighten the truncation bound.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self, *, step_count: SupportsIndex = ..., rollback_tolerance: _Real | None = ...
    ) -> None: ...
    def price_many(
        self,
        instruments: Iterable[EuropeanOption | AmericanOption],
        context: PricingContext,
    ) -> tuple[float, ...]:
        """Price vanilla options in input order on one market snapshot.

        Parameters
        ----------
        instruments : iterable of EuropeanOption or AmericanOption
            Contracts to price. An empty iterable is valid.
        context : PricingContext
            Shared model inputs, spot and valuation time.

        Returns
        -------
        tuple of float
            Prices in input order, preserving duplicates.

        Raises
        ------
        KiyosiError
            If contract applicability, pricing validation or computation fails.
        OSError
            If interrupted or the pricing worker cannot start.

        Notes
        -----
        Pricing runs in one cancellable request with the GIL released.
        Compatible contracts can share lattice geometry and run in parallel.
        The engine's rollback tolerance applies to American contracts.
        The request accepts up to 1,048,576 contracts, including duplicates.
        The one-billion-update limit counts combined terminal-node, rollback
        and deterministic exercise work across distinct contracts.
        A failed request returns no partial results.
        """

    def replace(
        self,
        *,
        step_count: SupportsIndex | EllipsisType = ...,
        rollback_tolerance: _Real | None | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        step_count : object, optional
            Replacement field.
        rollback_tolerance : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def rollback_tolerance(self) -> float | None:
        """Return the American option lattice truncation tolerance in price units."""

    @property
    def step_count(self) -> int:
        """Return the configured number of binomial time steps."""

    def price_with_greeks(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        At positive volatility before expiry delta and gamma use tree nodes;
        one-step gamma and other Greeks use numerical differences with the
        request's shifts. Zero volatility also uses scalar differences. At expiry
        spot Greeks use terminal-payoff stencils with the request's shifts.
        Use numerical_greeks for scalar differences throughout.
        """

class CoxRossRubinsteinDigitalEngine(
    _PricingMethods[CashOrNothingOption | AssetOrNothingOption]
):
    """Flat-rate Cox-Ross-Rubinstein tree pricing.

    Parameters
    ----------
    step_count : int, optional
        Number of tree time steps, from 1 through 1,000,000.

    Raises
    ------
    InvalidInputError
        If step_count is outside 1 through 1,000,000. Pricing paths that roll
        back every tree level also reject counts above 16,000.

    See Also
    --------
    CashOrNothingOption : Supported contract.
    AssetOrNothingOption : Supported contract.

    Notes
    -----
    Defaults to 257 steps so there is no terminal node at the initial spot. A
    digital price is sensitive to how the strike aligns with the terminal
    nodes. Provides node delta/gamma for its product family; other Greeks are
    absent.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self, *, step_count: SupportsIndex = ...) -> None: ...
    def replace(self, *, step_count: SupportsIndex | EllipsisType = ...) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        step_count : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def step_count(self) -> int:
        """Return the configured number of binomial time steps."""

    def price_with_greeks(
        self,
        instrument: CashOrNothingOption | AssetOrNothingOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        At positive volatility before expiry delta and gamma use tree nodes. Zero
        volatility uses scalar differences. Other Greeks are unsupported. At expiry
        spot Greeks use terminal-payoff stencils with the request's shifts.
        Use numerical_greeks for scalar differences throughout.
        """

class _FiniteDifferenceMethods[Instrument](_PricingMethods[Instrument]):
    """Shared finite-difference controls and pricing signatures."""

    def solve(
        self,
        instrument: Instrument,
        context: PricingContext,
        *,
        spot_range: tuple[_Real, _Real],
    ) -> FiniteDifferenceSolution:
        """Prepare an owned fixed-time solution for repeated spot queries.

        Parameters
        ----------
        instrument : object
            Contract supported by this engine.
        context : PricingContext
            Fixed model inputs, valuation time and supplied history.
        spot_range : tuple of float
            Two finite positive, strictly increasing bounds. Both endpoints
            are queryable; the context spot need not be inside the interval.

        Returns
        -------
        FiniteDifferenceSolution
            Owned reusable solution; queries perform no new rollback.

        Raises
        ------
        KiyosiError
            If applicability, interval, history, coverage or numerical checks fail.
        TypeError, ValueError
            If the interval or input representations are invalid.

        Notes
        -----
        Current observations are evaluated per queried spot. Numerical domains
        use log spot and cover the states that need rollback. Active explicit
        engine bounds must provide coverage.
        Some products prepare several state layers or continuation components.
        Accuracy requires grid and truncation convergence checks. Long work
        releases the GIL; cancellation returns no partial solution.
        """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        time_step_count: SupportsIndex = ...,
        scheme: _pricing.FiniteDifferenceScheme = ...,
        asset_upper_boundary: _Real | None = None,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        time_step_count: SupportsIndex | EllipsisType = ...,
        scheme: _pricing.FiniteDifferenceScheme | EllipsisType = ...,
        asset_upper_boundary: _Real | None | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        time_step_count : object, optional
            Replacement field.
        scheme : object, optional
            Replacement field.
        asset_upper_boundary : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def time_step_count(self) -> int:
        """Return the configured base number of time intervals."""

    @property
    def scheme(self) -> _pricing.FiniteDifferenceScheme:
        """Return the configured time-marching choice string."""

    @property
    def asset_upper_boundary(self) -> float | None:
        """Return the explicit upper spot boundary, or None for automatic selection."""

    def price_with_greeks(
        self,
        instrument: Instrument,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Before expiry grid pricing uses the spatial solution for delta and gamma.
        Direct accumulator pricing and zero BSM volatility use scalar differences.
        The vanilla engine can reuse
        the same grid for default rate and volatility Greeks on flat-rate BSM
        European options. Other BSM Greeks use numerical differences with
        request-level shifts. Local volatility provides only
        delta and gamma. At expiry vanilla Greeks use exact supported payoff
        derivatives; other products use terminal-payoff stencils with the
        request's shifts. Use numerical_greeks for scalar differences under BSM.
        """

class FiniteDifferenceAccumulatorEngine(_FiniteDifferenceMethods[Accumulator]):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    The rollback work limit counts both layers when future purchases are
    possible. Default settings integrate each fixing directly for calendar-time
    flat-rate BSM contracts with no future knock-out. Custom grid controls and
    solve() use a numerical grid.
    """

class FiniteDifferenceBarrierEngine(_FiniteDifferenceMethods[BarrierOption]):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.
    """

class FiniteDifferenceDoubleBarrierEngine(
    _FiniteDifferenceMethods[DoubleBarrierOption]
):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.
    """

class FiniteDifferenceAutocallableEngine(
    _FiniteDifferenceMethods[
        SnowballOption | BinarySnowballOption | TernarySnowballOption | PhoenixOption
    ]
):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    When daily knock-in is active, implicit schemes subdivide the gaps between
    mandatory dates to place the base time intervals. With calendar-time BSM,
    the common cash-flow layer can use a separate grid.

    With flat BSM rates and one valuation layer, default first-order market
    Greeks can reuse the pricing rollback. Nondefault shifts use repricing.
    """

class FiniteDifferenceDoubleTouchEngine(_FiniteDifferenceMethods[DoubleTouchOption]):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    With automatic asset bounds, non-explicit BSM schemes use exact terminal
    probabilities for a sole remaining fixing at expiry.
    """

class FiniteDifferenceBinaryBarrierEngine(
    _FiniteDifferenceMethods[BinaryBarrierOption | TouchOption]
):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    Non-explicit schemes concentrate spatial nodes when needed to resolve the
    barrier or strike. With automatic asset bounds, these schemes use exact
    terminal probabilities for a sole remaining BSM fixing at expiry or a
    scheduled binary payoff that implies a touch at expiry.
    """

class FiniteDifferenceHestonVanillaEngine(
    _PricingMethods[EuropeanOption | AmericanOption]
):
    """Finite-difference prices for European and American options under Heston.

    Parameters
    ----------
    asset_step_count : int, optional
        Asset intervals, at least 3; read the property for the Rust-defined
        default.
    variance_step_count : int, optional
        Variance intervals, at least 3; read the property for the default.
    time_step_count : int, optional
        Base time intervals, at least 1; rate/dividend knots are added.
    asset_upper_boundary : float or None, optional
        Finite positive bound, or automatic selection. Must exceed spot and
        strike when a numerical grid is needed.
    variance_upper_boundary : float or None, optional
        Finite positive bound, or automatic selection. Must exceed initial
        variance when a variance grid is needed.

    Raises
    ------
    InvalidInputError
        For invalid counts or bounds. Context-dependent coverage is checked at
        pricing.

    Notes
    -----
    The asset grid uses log spot and an automatically selected positive lower
    boundary. Uses the modified Craig-Sneyd (MCS) alternating direction
    implicit (ADI) scheme on nonuniform grids, with Ikonen-Toivanen splitting
    for American exercise. Supports HestonParameters and
    EuropeanOption/AmericanOption, including violations of the Feller
    condition, zero parameters, correlation endpoints and deterministic rate
    curves. European prices and batches skip the grid when a terminal spot
    bound fixes the payoff at perfect correlation. With automatic spatial
    bounds, European quotes close to the lower terminal spot bound use Fourier
    integration for perfectly positively correlated models that violate the
    Feller condition when the square root of integrated variance is at least
    0.04. Saved spot batches budget for Fourier work in this region. Pricing
    rejects grids whose estimated workspace exceeds 1 GiB or whose spatial grid
    point count times the number of time intervals, including curve knots,
    exceeds one billion. American pricing also limits estimated
    exercise-boundary work to 25 million curve-knot visits. With automatic
    spatial bounds and absolute correlation of at least 0.9, European grids use
    at least 400 variance intervals if the model violates the Feller condition
    or the square root of expected integrated variance at the first priced
    maturity is at most 0.06. Models that violate the Feller condition with
    correlation of at least 0.95 or at most -0.98 use at least 800 asset
    intervals. For European scalar prices and saved spot solutions, automatic
    grids can retry a discounted payoff-bound failure with at least 200
    variance intervals and, for narrow distributions or grids with at least 400
    variance intervals, at least 800 asset intervals. If spatial refinement
    does not recover a payoff-bound failure, the engine tries twice the base
    time intervals within the rollback work budget. Narrow grids with absolute
    correlation below 0.9 can also retry other numerical failures with 200
    variance intervals. Automatic European rollback grids remove deterministic
    carry and concentrate spot nodes near the payoff for low-variance models
    with large volatility of volatility. Check spatial and time refinement and
    domain enlargement separately. Non-finite or materially negative results
    raise ComputationFailureError. European grid prices outside discounted
    payoff bounds beyond roundoff raise NonConvergenceError. Requested Greeks
    have status "unsupported". Implied-parameter solvers raise
    UnsupportedOperationError. Inputs and settings are immutable; core pricing
    releases the GIL and permits concurrent calls with independent state.
    """

    def price_strikes(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price European or American vanilla options across strikes.

        Parameters
        ----------
        instrument : EuropeanOption or AmericanOption
            Template supplying the option type, exercise style and dates.
        context : PricingContext
            Fixed Heston market and valuation time.
        strikes : iterable of float
            Finite positive strikes. Empty input is valid.

        Returns
        -------
        tuple of float
            Prices in strike order, preserving duplicates.

        Raises
        ------
        KiyosiError
            If applicability, contract, strike, coverage or numerical checks fail.
        TypeError, ValueError, OverflowError
            If an input representation is invalid.

        Notes
        -----
        The automatic asset domain shares one rollback over the full
        spot-to-strike range. Compatible strikes with an explicit asset bound share
        an absolute grid. European batches can reuse one set of payoff weights.
        Check mesh convergence over the full range. Pricing releases the GIL
        and cancellation returns no partial result. The request caps combined
        rollback work at one billion grid updates and bounds strike inputs
        by the batch workspace limit.
        """

    def price_surface(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        *,
        expiries: Iterable[datetime],
        strikes: Iterable[_Real],
    ) -> tuple[tuple[float, ...], ...]:
        """Price a vanilla strike and expiry surface.

        Parameters
        ----------
        instrument : EuropeanOption or AmericanOption
            Template supplying the payoff direction and effective time.
        context : PricingContext
            Fixed Heston market and valuation time.
        expiries : iterable of datetime
            Expiries at or after valuation and the effective time. American
            valuation must be at or after the effective time.
        strikes : iterable of float
            Finite positive strikes.

        Returns
        -------
        tuple of tuple of float
            Rows in expiry order, with prices in strike order and duplicates
            preserved.

        Raises
        ------
        KiyosiError
            If applicability, input, workspace or numerical checks fail.
        TypeError, ValueError, OverflowError
            If a Python input representation is invalid.

        Notes
        -----
        European surfaces can share a forward grid spanning the longest maturity.
        Pricing handles expiries separately when a terminal spot bound fixes a
        shared payoff or the shared grid fails numerically.
        Compatible American surfaces share rollback across tenors or factored
        operators in expiry tiles. Check mesh and domain convergence across
        the surface. The combined rollback work limit applies across the
        request. Cancellation returns no partial result.
        """

    def solve(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        *,
        spot_range: tuple[_Real, _Real],
    ) -> FiniteDifferenceSolution:
        """Prepare an owned fixed-time solution for repeated spot queries.

        Parameters
        ----------
        instrument : object
            Contract supported by this engine.
        context : PricingContext
            Fixed model inputs, valuation time and supplied history.
        spot_range : tuple of float
            Two finite positive, strictly increasing bounds. Both endpoints
            are queryable; the context spot need not be inside the interval.

        Returns
        -------
        FiniteDifferenceSolution
            Owned reusable solution; queries perform no new rollback.

        Raises
        ------
        KiyosiError
            If applicability, interval, history, coverage or numerical checks fail.
        TypeError, ValueError
            If the interval or input representations are invalid.

        Notes
        -----
        Current observations are evaluated per queried spot. Numerical domains
        cover the interval; active explicit engine bounds must provide coverage.
        Some products prepare several state layers or continuation components.
        Accuracy requires grid and truncation convergence checks. Long work
        releases the GIL; cancellation returns no partial solution.
        """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        variance_step_count: SupportsIndex = ...,
        time_step_count: SupportsIndex = ...,
        asset_upper_boundary: _Real | None = None,
        variance_upper_boundary: _Real | None = None,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        variance_step_count: SupportsIndex | EllipsisType = ...,
        time_step_count: SupportsIndex | EllipsisType = ...,
        asset_upper_boundary: _Real | None | EllipsisType = ...,
        variance_upper_boundary: _Real | None | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        variance_step_count : object, optional
            Replacement field.
        time_step_count : object, optional
            Replacement field.
        asset_upper_boundary : object, optional
            Replacement field.
        variance_upper_boundary : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of asset intervals."""

    @property
    def variance_step_count(self) -> int:
        """Return the configured number of variance intervals."""

    @property
    def time_step_count(self) -> int:
        """Return the base time intervals before inserting curve knots."""

    @property
    def asset_upper_boundary(self) -> float | None:
        """Return the explicit asset upper bound, or None."""

    @property
    def variance_upper_boundary(self) -> float | None:
        """Return the explicit variance upper bound, or None."""

    def price(
        self, instrument: EuropeanOption | AmericanOption, context: PricingContext
    ) -> float:
        """Return the price.

        Parameters
        ----------
        instrument : EuropeanOption or AmericanOption
            European or American call or put. European valuation may precede
            effective_time; American valuation must be within contract life.
        context : PricingContext
            Heston market snapshot, with initial variance at valuation.
            Rate/dividend curves must cover valuation through expiry.

        Returns
        -------
        float
            Price, or intrinsic value at the expiry instant.

        Raises
        ------
        UnsupportedOperationError
            For other models or instruments, including at expiry.
        InvalidInputError
            Outside permitted valuation bounds or curve coverage, or for
            insufficient explicit bounds.
        ComputationFailureError
            For unrepresentable grids or invalid numerical results.
        NonConvergenceError
            If a European grid price falls outside its discounted payoff bounds.
        """

    def price_with_greeks(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.

        Notes
        -----
        Requested Greeks have status "unsupported". Bump controls are
        validated but unused; numerical_greeks rejects Heston.
        """

class FiniteDifferenceVanillaEngine(
    _FiniteDifferenceMethods[EuropeanOption | AmericanOption]
):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    The grid uses log spot and an automatically selected positive lower
    boundary. Automatic domains with non-explicit schemes concentrate nodes
    around the strike. Automatic Rannacher grids for European contracts with
    constant volatility shift the terminal strike by the deterministic carry
    and apply the corresponding discount after rollback.
    """

    def price_strikes(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price vanilla options across strikes on a fixed market snapshot.

        Parameters
        ----------
        instrument : EuropeanOption or AmericanOption
            Template supplying direction and dates.
        context : PricingContext
            Fixed model inputs and valuation time.
        strikes : iterable of float
            Finite positive strikes. Empty input is valid.

        Returns
        -------
        tuple of float
            Prices in strike order, preserving duplicates.

        Notes
        -----
        Compatible BSM strikes share a rescaled solution with automatic boundaries.
        European calendar-time BSM strikes with fixed boundaries and compatible
        local-volatility strikes share an absolute-spot grid. Outliers can use
        individual solves. Check grid convergence across the strike range. The
        request caps combined work at one billion grid updates or deterministic
        American exercise interval visits. Strike inputs are bounded by the batch
        workspace limit. Cancellation returns no partial result.
        """

    def price_surface(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        *,
        expiries: Iterable[datetime],
        strikes: Iterable[_Real],
    ) -> tuple[tuple[float, ...], ...]:
        """Price a vanilla strike and expiry surface.

        Parameters
        ----------
        instrument : EuropeanOption or AmericanOption
            Template supplying direction and effective time.
        context : PricingContext
            Fixed model inputs and valuation time.
        expiries : iterable of datetime
            Expiries at or after valuation and the effective time. American
            valuation must be at or after the effective time.
        strikes : iterable of float
            Finite positive strikes.

        Returns
        -------
        tuple of tuple of float
            Prices in expiry and strike order, preserving duplicates.

        Raises
        ------
        KiyosiError
            If applicability, input, workspace or numerical checks fail.
        TypeError, ValueError, OverflowError
            If a Python input representation is invalid.

        Notes
        -----
        European surfaces can share one log-spot grid and propagation across
        expiries. Compatible American surfaces share rollback on a normalized
        grid for flat-rate BSM or step factors on an absolute grid for local
        volatility. Other strips use price_strikes. Check mesh and domain
        convergence across the surface. The combined work limit, including
        deterministic American exercise interval visits,
        applies across the request. Cancellation returns no partial result.
        """

class FiniteDifferenceDigitalEngine(
    _FiniteDifferenceMethods[CashOrNothingOption | AssetOrNothingOption]
):
    """Finite-difference pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Number of spatial steps, at least 3; defaults to 800. Continuous
        barrier grids use all steps between their actual domain edges.
    time_step_count : int, optional
        Positive base number of time intervals. The grid includes event dates
        and curve knots.
        Read ``time_step_count`` on a default instance for this engine.
    scheme : FiniteDifferenceScheme, optional
        Time-marching scheme; defaults to "rannacher" (damped Crank-Nicolson).
        "crank_nicolson" uses standard Crank-Nicolson without time-step
        damping.
    asset_upper_boundary : float or None, optional
        Finite positive upper spot boundary, or None (default) for the
        automatic domain. Must exceed spot, strike and barriers at pricing.
        Continuous up and double barriers fix their own upper grid edge; this
        bound is inactive for that grid. Local-volatility knock-in vanilla
        components and scheduled monitoring use the full domain.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 3, time_step_count is below 1, the
        estimated grid workspace exceeds 1 GiB, the asset and time step counts
        multiply to more than one billion, or an explicit upper boundary is
        invalid. Pricing checks the work limit after adding event and curve
        steps and damping half-steps. It also checks boundary coverage and
        explicit-Euler stability.

    Notes
    -----
    The engine name selects its product family. The vanilla engine accepts
    EuropeanOption and AmericanOption. The digital engine accepts
    CashOrNothingOption and AssetOrNothingOption. The binary-barrier engine
    also accepts TouchOption. The autocallable engine accepts all snowball
    variants and PhoenixOption. Other engines accept their named product. All
    FD product families accept deterministic rate curves and support
    local-volatility price, delta and gamma, including American exercise. Other
    requested Greeks are None. Autocallable coupon solvers support local
    volatility; implied volatility raises UnsupportedOperationError. The
    local-volatility surface stays fixed in absolute coordinates; expiry Greeks
    follow terminal payoffs and are absent where their stencils cross product
    events. Vanilla expiry Greeks use exact supported payoff derivatives,
    undefined at the strike. Surface coverage follows remaining stochastic
    evolution; rate coverage follows required future discounting. Automatic
    local-volatility domains require convergence checks.

    The grid uses log spot and an automatically selected positive lower
    boundary. Automatic domains with non-explicit schemes concentrate nodes
    around the strike. Automatic Rannacher grids with constant volatility shift
    the terminal strike by the deterministic carry and apply the corresponding
    discount after rollback.
    """

class _MonteCarloMethods[Instrument, StatisticsInstrument](_PricingMethods[Instrument]):
    """Shared Monte Carlo methods with separate pricing and statistics contracts."""

    def with_resolved_seed(self) -> Self:
        """Return an engine with a concrete seed, preserving all other controls.

        The returned engine uses the source seed if present. Reuse it to replay
        the draws within the same build.

        Returns
        -------
        object
            Engine of the same class with a concrete seed.

        Raises
        ------
        OSError
            If system entropy is unavailable.
        """

    @property
    def path_count(self) -> int:
        """Return the exact number of sampled paths."""

    @property
    def seed(self) -> int | None:
        """Return the unsigned 64-bit seed, or None for system entropy."""

    @property
    def max_active_workers(self) -> int:
        """Return the per-call active worker cap; zero selects automatic sizing.

        Parallel calls share a CPU-sized pool; this cap does not bound thread
        creation.
        """

    @property
    def sampling(self) -> _pricing.MonteCarloSampling:
        """Return the sampling choice string: pseudo_random or sobol."""

    @property
    def antithetic(self) -> bool:
        """Return whether opposite normal draws are paired."""

    def price_with_seed(
        self, instrument: Instrument, context: PricingContext
    ) -> tuple[float, int | None]:
        """Return the scalar price and the seed used by this request.

        Parameters
        ----------
        instrument : object
            Any contract supported by price(), including American vanilla options.
        context : PricingContext
            Market snapshot and valuation instant.

        Returns
        -------
        tuple[float, int or None]
            Price and actual sampling seed; None when no sampling is needed.
            Reprice with replace(seed=seed) and the same inputs and controls to
            replay the result within the same build.

        Raises
        ------
        KiyosiError
            If domain validation, engine applicability or scalar pricing fails.
        OSError
            If system entropy or worker creation fails.

        Notes
        -----
        Does not compute sampling uncertainty. Signal exceptions cancel the request
        and propagate without a partial result, as for price().
        """

    def price(self, instrument: Instrument, context: PricingContext) -> float:
        """Return the price.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.

        Returns
        -------
        float
            Present value of remaining contractual payments.

        Raises
        ------
        KiyosiError
            If domain validation, engine applicability or numerical pricing fails.

        OSError
            If system entropy or worker creation fails.
        """

    def price_with_statistics(
        self, instrument: StatisticsInstrument, context: PricingContext
    ) -> MonteCarloEstimate:
        """Return a price with sampling uncertainty.

        Parameters
        ----------
        instrument : object
            A supported contract. Vanilla statistics require EuropeanOption; other
            engines accept the same contracts as price().
        context : PricingContext
            Market snapshot and valuation instant.

        Returns
        -------
        MonteCarloEstimate
            Mean, optional standard error and asymptotic 95% confidence interval.
            Sobol, insufficient independent samples, odd antithetic counts and
            zero observed sampling variance omit uncertainty. Known pseudorandom
            analytic values have zero error.
            Sampling uncertainty does not measure numerical integration bias.

        Raises
        ------
        KiyosiError
            If pricing or uncertainty validation fails, or the contract is
            unsupported.
        OSError
            If system entropy or worker creation fails.
        """

    def price_with_greeks(
        self,
        instrument: Instrument,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.
        OSError
            If system entropy or worker creation fails.

        Notes
        -----
        Barrier engines use spot_shift for event-availability checks and continuous
        at-hit rebate derivatives. Autocallable and accumulator engines use
        numerical differences with the request's shifts. At expiry spot Greeks use
        terminal-payoff stencils with those shifts. Use numerical_greeks for scalar
        bump calculations on supported BSM pairs.
        """

class MonteCarloVanillaEngine(
    _MonteCarloMethods[EuropeanOption | AmericanOption, EuropeanOption]
):
    """Flat-rate Monte Carlo pricing for European and American vanilla options.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    step_count : int, optional
        Exercise intervals, 1 through 10,000; defaults to 50. Validated even
        when unused; see Notes for product-specific use.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.
        Also raised if step_count is outside 1 through 10,000.

    See Also
    --------
    EuropeanOption : Supported contract.
    AmericanOption : Supported contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    European pricing samples the exact terminal
    distribution and ignores step_count. Near-strike payoffs preserve small
    movements even when the terminal spot rounds to the strike. American
    pricing uses least-squares Monte Carlo (Longstaff-Schwartz) with step_count
    exercise intervals and requires at least two before expiry.
    Calls with nonnegative rates and nonpositive dividend yields use terminal
    sampling with an immediate-exercise floor. The same applies to puts with
    nonpositive rates and nonnegative dividend yields.
    Greek scenarios with a common grid share Brownian coordinates.
    Large normalized exercise grids sample Brownian coordinates backward and
    retain one date at a time. Extreme spot ranges use checkpointed windows.
    Exercise workspace is capped at 1 GiB per request. Each rollback allows one
    billion simulated path steps and exercise updates combined, counting
    replayed steps and the exercise updates of each sensitivity scenario.
    Concurrent requests own separate workspaces. A failed workspace
    reservation raises ComputationFailureError if the allocator reports it.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        step_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        step_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        step_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def step_count(self) -> int:
        """Return the configured grid size."""

    def price_with_greeks(
        self,
        instrument: EuropeanOption | AmericanOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.
        """

    def price_strikes(
        self,
        instrument: AmericanOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price American strikes on the same simulated spot paths.

        Parameters
        ----------
        instrument : AmericanOption
            Template for option direction and dates.
        context : PricingContext
            Flat-rate calendar-time Black–Scholes–Merton snapshot.
        strikes : iterable of float
            Finite positive strikes.

        Returns
        -------
        tuple of float
            Prices in strike order, preserving duplicates.

        Raises
        ------
        KiyosiError
            If contract, market, strike or sampling validation fails.
        OSError
            If interrupted or entropy retrieval or worker creation fails.

        Notes
        -----
        The request uses one seed and fits a separate exercise rule for each
        distinct strike. Call ``with_resolved_seed()`` to set a replay seed.
        Simulation and exercise work share a limit of one billion updates.
        The strike batch has a separate 1 GiB workspace limit.
        """

    def price_american_out_of_sample(
        self,
        instrument: AmericanOption,
        context: PricingContext,
        *,
        training_path_count: SupportsIndex,
    ) -> float:
        """Fit an American exercise rule and price it on separate paths.

        Parameters
        ----------
        instrument : AmericanOption
            American call or put.
        context : PricingContext
            Flat-rate calendar-time Black–Scholes–Merton snapshot.
        training_path_count : int
            Number of paths used to fit the exercise rule. Sobol requires a
            power of two. The engine's path_count controls valuation paths.

        Returns
        -------
        float
            The estimated value of the fitted exercise strategy.

        Notes
        -----
        The engine seed determines the separate training and valuation streams.
        Training decides whether to exercise immediately. If the policy continues,
        the estimate can fall below intrinsic value due to fitting and sampling
        error. Accuracy depends on both path counts and the number of exercise
        dates. Cancellation propagates without a partial price.
        """

class MonteCarloEstimate:
    """Monte Carlo price with optional sampling uncertainty.

    Notes
    -----
    Standard error uses independent pseudorandom observations or even
    antithetic pair means. The interval is an asymptotic 95% normal confidence
    interval. Uncertainty is absent for Sobol, insufficient independent
    samples, odd antithetic counts and zero observed sampling variance. Known
    pseudorandom settlements have zero uncertainty. The seed property
    identifies the actual draws, including for unseeded engines. None means no
    sampling occurred. Replay requires the same inputs, engine controls and
    build.
    """

    def __eq__(self, other: object) -> bool: ...
    def __new__(cls, _token: Never, /) -> Self: ...
    @property
    def price(self) -> float:
        """Return the finite price in contract payment units."""

    @property
    def seed(self) -> int | None:
        """Return the sampling seed, or None when no sampling occurred."""

    @property
    def standard_error(self) -> float | None:
        """Return sampling standard error, or None when unavailable."""

    @property
    def uncertainty_status(self) -> _pricing.MonteCarloUncertaintyStatus:
        """Return availability or the reason sampling uncertainty is absent."""

    @property
    def confidence_interval(self) -> tuple[float, float] | None:
        """Return the asymptotic 95% confidence interval, or None when unavailable."""

class MonteCarloDigitalEngine(
    _MonteCarloMethods[
        CashOrNothingOption | AssetOrNothingOption,
        CashOrNothingOption | AssetOrNothingOption,
    ]
):
    """Flat-rate CPU Monte Carlo pricing for European digitals.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.

    See Also
    --------
    CashOrNothingOption : Supported contract.
    AssetOrNothingOption : Supported contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    Only likelihood-ratio delta and gamma are returned;
    other requested Greeks are absent.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    def price_with_greeks(
        self,
        instrument: CashOrNothingOption | AssetOrNothingOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.
        OSError
            If system entropy or worker creation fails.

        Notes
        -----
        At positive volatility before expiry delta and gamma use native
        likelihood-ratio estimators. Zero volatility uses scalar differences. At
        expiry they use terminal-payoff stencils with the request's shifts.
        Use numerical_greeks for scalar differences throughout.
        """

class MonteCarloBarrierEngine(
    _MonteCarloMethods[
        BarrierOption | DoubleBarrierOption, BarrierOption | DoubleBarrierOption
    ]
):
    """Flat-rate Monte Carlo pricing for single- and double-barrier options.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.

    See Also
    --------
    BarrierOption : Supported single-barrier contract.
    DoubleBarrierOption : Supported double-barrier contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    Monitoring uses continuous survival or the original
    fixing dates. Dense scheduled knock-ins can integrate the terminal payoff
    conditional on the first hit. Near-strike payoffs retain movements even
    when terminal spot rounds to strike. Only delta and gamma are returned.
    Scheduled transition and sampling workspace is capped at 1 GiB per request.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

class MonteCarloAutocallableEngine(
    _MonteCarloMethods[
        SnowballOption | BinarySnowballOption | TernarySnowballOption | PhoenixOption,
        SnowballOption | BinarySnowballOption | TernarySnowballOption | PhoenixOption,
    ]
):
    """Flat-rate CPU Monte Carlo pricing for snowball and Phoenix notes.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.

    See Also
    --------
    SnowballOption : Supported contract.
    BinarySnowballOption : Supported contract.
    TernarySnowballOption : Supported contract.
    PhoenixOption : Supported contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    Simulation uses trading days when knock-in matters,
    or observation dates and expiry otherwise.
    Scheduled transition and sampling workspace is capped at 1 GiB per request.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def price_many(
        self,
        instruments: Iterable[SnowballOption]
        | Iterable[BinarySnowballOption]
        | Iterable[TernarySnowballOption]
        | Iterable[PhoenixOption],
        context: PricingContext,
        *,
        shared_grid: bool = ...,
    ) -> tuple[float, ...]:
        """Price a batch of notes of one product type using one market snapshot.

        Parameters
        ----------
        instruments : iterable of autocallable contracts
            Up to 1,048,576 notes of the same concrete type. Accepts
            SnowballOption, BinarySnowballOption, TernarySnowballOption, and
            PhoenixOption. Compatible grids share paths within the workspace.
        context : PricingContext
            Shared market snapshot and valuation instant.
        shared_grid : bool, optional
            Share paths between compatible daily knock-in grids across cash-flow
            dates and maturities that fall on the grid. Defaults to False. Repeated
            references share one quote when False, or when the note has no daily
            knock-in monitoring. With True, seeded batch prices can differ from
            individually seeded scalar prices. Notes that differ only by maturity,
            periodic coupon or knock-in level can share cash-flow exposures.

        Returns
        -------
        tuple of float
            Prices in input order. All simulation in the batch uses one seed.
            Configure a seed or call with_resolved_seed() to replay the prices.

        Raises
        ------
        UnsupportedOperationError
            If the instruments have different types or the market is unsupported.
        InvalidInputError
            If the batch exceeds one billion estimated path and note visits,
            including deterministic schedule work.
        KiyosiError
            If scalar pricing validation or computation fails.
        OSError
            If interrupted or worker creation or entropy retrieval fails.
        """

    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

class MonteCarloAccumulatorEngine(_MonteCarloMethods[Accumulator, Accumulator]):
    """Flat-rate CPU Monte Carlo pricing for accumulators.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.

    See Also
    --------
    Accumulator : Supported contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    Simulation uses future observation dates and expiry. When an explicit
    knock-out schedule groups multiple fixed purchase dates, only knock-out
    dates and expiry require simulation. A current knock-out settles before
    any purchase.
    Scheduled transition and sampling workspace is capped at 1 GiB per request.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

class MonteCarloAsianEngine(
    _MonteCarloMethods[
        GeometricAveragePriceOption | ArithmeticAveragePriceOption,
        GeometricAveragePriceOption | ArithmeticAveragePriceOption,
    ]
):
    """BSM Monte Carlo pricing for continuous average-price options.

    Parameters
    ----------
    path_count : int, optional
        Exact path count, 1 through 10,000,000; defaults to 131,072. Sobol
        sampling requires a power of two.
    step_count : int, optional
        Grid size, 2 through 10,000; defaults to 50. Validated even
        when unused; see Notes for product-specific use.
    seed : int or None, optional
        Unsigned 64-bit seed, or None (default) to use system entropy.
    max_active_workers : int, optional
        Nonnegative active worker cap per call: zero (default) is automatic,
        one is serial. Does not bound thread creation; parallel calls share a
        worker pool, bounded by configure_monte_carlo_pool().
    sampling : MonteCarloSampling, optional
        Sampling method; defaults to pseudo_random.
    antithetic : bool, optional
        Pair opposite normal draws; defaults to False. An odd path count leaves
        one unpaired path.

    Raises
    ------
    InvalidInputError
        If paths are outside 1 through 10,000,000, max_active_workers is
        negative, or Sobol paths are not a power of two.
        Pricing with the shared sampler rejects more than one billion path
        steps, measured as the path count times the number of draws per path.
        Also raised if step_count is outside 2 through 10,000.

    See Also
    --------
    GeometricAveragePriceOption : Supported contract.
    ArithmeticAveragePriceOption : Supported contract.

    Notes
    -----
    Fixed seeds reproduce results across thread counts in the same build. Calls
    own their samples and share a library-owned Rayon pool. A worker cap does
    not reserve workers. Greeks pin a seed per request. Solves require an
    explicit seed; call with_resolved_seed() first. Solver tolerances do not
    measure sampling error.
    Parallel pricing raises UnsupportedOperationError in a child forked after
    the parent's first parallel request. Use spawn or max_active_workers=1.
    Geometric averages and single fixings sample exact
    distributions. Arithmetic averages use step_count trapezoidal intervals
    with the first interval integrated conditionally. On suitable grids and
    market scales, a geometric call payoff on the same grid reduces sampling
    variance for arithmetic call prices and spot Greeks. Geometric pricing
    requires constant rates before expiry; arithmetic pricing accepts
    deterministic rate curves.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        path_count: SupportsIndex = ...,
        step_count: SupportsIndex = ...,
        seed: SupportsIndex | None = None,
        max_active_workers: SupportsIndex = ...,
        sampling: _pricing.MonteCarloSampling = ...,
        antithetic: bool = ...,
    ) -> None: ...
    def price_strikes(
        self,
        instrument: ArithmeticAveragePriceOption,
        context: PricingContext,
        *,
        strikes: Iterable[_Real],
    ) -> tuple[float, ...]:
        """Price arithmetic-average options across strikes on common simulated paths.

        Parameters
        ----------
        instrument : ArithmeticAveragePriceOption
            Template for option direction, dates, and realized history.
        context : PricingContext
            Black–Scholes–Merton market snapshot.
        strikes : iterable of float
            Finite positive strikes in output order, including duplicates.

        Returns
        -------
        tuple of float
            Prices in input order. Empty input validates the contract and market.

        Raises
        ------
        KiyosiError
            If contract, market, strike, workspace, or sampling validation fails.
        TypeError, ValueError, OverflowError
            If a strike representation is invalid.
        OSError
            If interrupted or entropy retrieval or worker creation fails.

        Notes
        -----
        A stochastic request uses one seed. Call with_resolved_seed() to
        replay results from an engine configured without a seed.
        """

    def replace(
        self,
        *,
        path_count: SupportsIndex | EllipsisType = ...,
        step_count: SupportsIndex | EllipsisType = ...,
        seed: SupportsIndex | None | EllipsisType = ...,
        max_active_workers: SupportsIndex | EllipsisType = ...,
        sampling: _pricing.MonteCarloSampling | EllipsisType = ...,
        antithetic: bool | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        path_count : object, optional
            Replacement field.
        step_count : object, optional
            Replacement field.
        seed : object, optional
            Replacement field.
        max_active_workers : object, optional
            Replacement field.
        sampling : object, optional
            Replacement field.
        antithetic : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def step_count(self) -> int:
        """Return the configured grid size."""

    def price_with_greeks(
        self,
        instrument: GeometricAveragePriceOption | ArithmeticAveragePriceOption,
        context: PricingContext,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
        volatility_shift: _Real | None | EllipsisType = ...,
        rate_shift: _Real | EllipsisType = ...,
        time_shift: timedelta | None | EllipsisType = ...,
    ) -> PricingResult:
        """Return the price and selected sensitivities using engine estimators.

        Omitted controls or Ellipsis use shared defaults. Shifts affect numerical
        fallbacks, event checks and terminal stencils; native estimators and
        engine/model Greek coverage are preserved. Every supplied control is
        validated.

        Parameters
        ----------
        instrument : object
            Supported contract; see the engine class for accepted types.
        context : PricingContext
            Market snapshot and valuation instant.
        greeks : str or iterable of str
            Greek names or "all" to request every measure; duplicates are ignored.
            An empty iterable requests price only.
        spot_shift : float or None, optional
            Positive absolute spot bump; None selects the product's automatic bump.
        volatility_shift : float or None, optional
            Positive decimal volatility bump. None selects the smaller of 0.0001
            and half the current volatility.
        rate_shift : float, optional
            Positive decimal rate bump; defaults to 0.0001.
        time_shift : datetime.timedelta or None, optional
            Positive whole-microsecond bump; None selects an automatic time step.

        Returns
        -------
        PricingResult
            Price and requested Greeks. Unsupported or undefined Greeks are None,
            with time Greeks absent at expiry; other terminal Greeks follow the
            payoff.

        Raises
        ------
        KiyosiError
            If controls are invalid, pricing fails or a feasible bumped valuation
            fails.
        ValueError
            If a Greek name is unknown.
        TypeError
            If representations, Greek names or keyword arguments are invalid.
        OSError
            If system entropy or worker creation fails.

        Notes
        -----
        At positive volatility before expiry delta and gamma use native estimators.
        Zero volatility uses scalar differences. At expiry delta and gamma use
        terminal-payoff stencils with the request's shifts. Use numerical_greeks
        for scalar differences throughout.
        """

type Greek = Literal[
    "delta",
    "gamma",
    "speed",
    "theta",
    "charm",
    "color",
    "vega",
    "volga",
    "vanna",
    "zomma",
    "rho",
    "dividend_rho",
]

class PricingResult:
    """Finite price and optional finite price sensitivities.

    Notes
    -----
    Unavailable or unrequested Greeks are None. All derivatives are unscaled:
    spot uses spot units, volatility and rates use decimal values, and forward
    valuation time uses years (Actual/365 Fixed). Other inputs, including
    expiry, are held fixed. With price V, spot S, volatility σ and valuation
    time t: delta = ∂V/∂S, gamma = ∂²V/∂S², speed = ∂³V/∂S³, theta = ∂V/∂t,
    charm = ∂²V/(∂S∂t), color = ∂³V/(∂S²∂t), vega = ∂V/∂σ, volga = ∂²V/∂σ²,
    vanna = ∂²V/(∂S∂σ), and zomma = ∂³V/(∂S²∂σ). Rho shifts the risk-free curve
    in parallel; dividend rho shifts the dividend-yield curve in parallel: rho
    = ∂V/∂r and dividend_rho = ∂V/∂q, with decimal continuously compounded
    shifts r and q. Time derivatives hold market curves fixed. Positive time
    increments advance valuation.
    """

    def __eq__(self, other: object) -> bool: ...
    def __new__(cls, _token: Never, /) -> Self: ...
    @property
    def seed(self) -> int | None:
        """Return the simulation seed used by this request, or None without sampling."""

    @property
    def price(self) -> float:
        """Return the finite price in contract payment units."""

    @property
    def delta(self) -> float | None:
        """Return delta, or None if unrequested or unavailable."""

    @property
    def gamma(self) -> float | None:
        """Return gamma, or None if unrequested or unavailable."""

    @property
    def speed(self) -> float | None:
        """Return speed, or None if unrequested or unavailable."""

    @property
    def theta(self) -> float | None:
        """Return theta, or None if unrequested or unavailable."""

    @property
    def charm(self) -> float | None:
        """Return charm, or None if unrequested or unavailable."""

    @property
    def color(self) -> float | None:
        """Return color, or None if unrequested or unavailable."""

    @property
    def vega(self) -> float | None:
        """Return vega, or None if unrequested or unavailable."""

    @property
    def volga(self) -> float | None:
        """Return volga, or None if unrequested or unavailable."""

    @property
    def vanna(self) -> float | None:
        """Return vanna, or None if unrequested or unavailable."""

    @property
    def zomma(self) -> float | None:
        """Return zomma, or None if unrequested or unavailable."""

    @property
    def rho(self) -> float | None:
        """Return rho, or None if unrequested or unavailable."""

    @property
    def dividend_rho(self) -> float | None:
        """Return dividend rho, or None if unrequested or unavailable."""

    def require(self, measure: Greek) -> float:
        """Return a requested Greek or raise when it is unavailable.

        Parameters
        ----------
        measure : str
            Greek name, such as delta or vega.

        Returns
        -------
        float
            Finite sensitivity in PricingResult reporting units.

        Raises
        ------
        GreekUnavailableError
            If the measure has no value. Its greek and status attributes identify
            the measure and reason. Also inherits UnsupportedOperationError.
        ValueError
            If the Greek name is unknown.
        TypeError
            If the measure is not a string.
        """

    def status(
        self, measure: Greek
    ) -> Literal[
        "available", "not_requested", "unsupported", "undefined", "stencil_unavailable"
    ]:
        """Return the availability status of a Greek.

        Parameters
        ----------
        measure : str
            Greek name.

        Returns
        -------
        str
            "available", "not_requested", "unsupported" (engine/model coverage),
            "undefined" (no derivative at this valuation), or "stencil_unavailable"
            (try different numerical controls).

        Raises
        ------
        ValueError
            If the Greek name is unknown.
        TypeError
            If the measure is not a string.
        """

    @property
    def requested(self) -> tuple[Greek, ...]:
        """Return requested Greek names in the library's stable measure order."""

    @property
    def supported(self) -> tuple[Greek, ...]:
        """Return engine/model-supported names, regardless of availability."""

@overload
def implied_volatility(
    engine: QuadratureAccumulatorEngine
    | FiniteDifferenceAccumulatorEngine
    | MonteCarloAccumulatorEngine,
    instrument: Accumulator,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float:
    """Solve the annualized volatility that reproduces an observed price.

    Parameters
    ----------
    engine : object
        Supported pricing engine for the instrument.
    instrument : object
        Contract to reprice.
    context : PricingContext
        Market snapshot.
    observed_price : float
        Finite target price in the engine's payment units.
    lower_bound : float
        Required nonnegative finite lower annualized volatility in decimal
        units.
    upper_bound : float
        Required finite upper annualized volatility, above lower_bound.
    price_tolerance : float, optional
        Positive finite absolute price residual tolerance; defaults to 1e-8.
    parameter_tolerance : float, optional
        Positive finite bracket-width tolerance in decimal units; defaults to
        1e-8. Bracket convergence without a price match raises
        NonConvergenceError.
    max_iterations : int, optional
        Positive iteration budget; defaults to 100.

    Returns
    -------
    float
        Annualized BSM volatility in decimal units.

    Raises
    ------
    InvalidInputError
        If the quote, settings or repriced terms are invalid.
    UnsupportedOperationError
        If the combination is unsupported or the parameter is not identifiable.
    RootNotBracketedError
        If the supplied endpoints do not bracket the target.
    NonConvergenceError
        If the iteration budget is exhausted or the bracket converges without a
        price match.
    ComputationFailureError
        If a price, residual or numerical evaluation is non-finite.

    Notes
    -----
    Pricing failures propagate. Monte Carlo solves require an explicit seed;
    call with_resolved_seed() first; tolerances constrain the sampled price
    curve, not its sampling error. Digital and barrier prices can have several
    volatility roots. The required bracket selects a root; CRR engines restrict
    it to their admissible tree domain. For American options, a matching
    immediate-exercise value at both bracket endpoints leaves volatility
    unidentified.
    """

@overload
def implied_volatility(
    engine: QuadratureAutocallableEngine
    | FiniteDifferenceAutocallableEngine
    | MonteCarloAutocallableEngine,
    instrument: SnowballOption
    | BinarySnowballOption
    | TernarySnowballOption
    | PhoenixOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticRangeAccrualEngine,
    instrument: RangeAccrualOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticDoubleBarrierEngine
    | FiniteDifferenceDoubleBarrierEngine
    | MonteCarloBarrierEngine,
    instrument: DoubleBarrierOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticDoubleTouchEngine | FiniteDifferenceDoubleTouchEngine,
    instrument: DoubleTouchOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticBarrierEngine
    | CoxRossRubinsteinBarrierEngine
    | MonteCarloBarrierEngine
    | QuadratureBarrierEngine
    | FiniteDifferenceBarrierEngine,
    instrument: BarrierOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticGeometricAveragePriceEngine | MonteCarloAsianEngine,
    instrument: GeometricAveragePriceOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: TurnbullWakemanArithmeticAveragePriceEngine | MonteCarloAsianEngine,
    instrument: ArithmeticAveragePriceOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticEuropeanEngine | MonteCarloVanillaEngine,
    instrument: EuropeanOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticDigitalEngine
    | QuadratureDigitalEngine
    | MonteCarloDigitalEngine
    | CoxRossRubinsteinDigitalEngine
    | FiniteDifferenceDigitalEngine,
    instrument: CashOrNothingOption | AssetOrNothingOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: BjerksundStenslandVanillaEngine | MonteCarloVanillaEngine,
    instrument: AmericanOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: CoxRossRubinsteinVanillaEngine
    | FiniteDifferenceVanillaEngine
    | QuadratureVanillaEngine,
    instrument: EuropeanOption | AmericanOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def implied_volatility(
    engine: AnalyticBinaryBarrierEngine | FiniteDifferenceBinaryBarrierEngine,
    instrument: BinaryBarrierOption | TouchOption,
    context: PricingContext,
    observed_price: _Real,
    *,
    lower_bound: _Real,
    upper_bound: _Real,
    price_tolerance: _Real = ...,
    parameter_tolerance: _Real = ...,
    max_iterations: SupportsIndex = ...,
) -> float: ...
@overload
def numerical_greeks(
    engine: QuadratureAccumulatorEngine
    | FiniteDifferenceAccumulatorEngine
    | MonteCarloAccumulatorEngine,
    instrument: Accumulator,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult:
    """Compute numerical BSM Greeks through any supported built-in scalar engine.

    Parameters
    ----------
    engine, instrument : object
        Built-in engine and one of its supported contracts.
    context : PricingContext
        BSM market snapshot; local-volatility and Heston models are rejected.
    greeks : str or iterable of str
        Required measure names or "all". Unsupported instrument/engine pairs
        are checked before Greek names.
    spot_shift : float or None, optional
        Positive absolute spot bump. Omission, Ellipsis or None selects the
        automatic engine/product bump.
    volatility_shift : float or None, optional
        Positive decimal volatility bump. None selects the smaller of 0.0001
        and half the current volatility. Omission or Ellipsis uses shared
        defaults.
    rate_shift : float, optional
        Positive decimal rate bump; defaults to 0.0001. Ellipsis uses the
        default.
    time_shift : datetime.timedelta or None, optional
        Positive whole-microsecond bump. Omission, Ellipsis or None selects an
        automatic bump up to one day, shortened to avoid observations. Use
        smaller durations to check convergence for intraday valuations and
        between observations.

    Returns
    -------
    PricingResult
        Numerical sensitivities with request and availability metadata. An
        unavailable numerical stencil has status "stencil_unavailable";
        undefined derivatives retain "undefined". Units match native
        price_with_greeks.

    Raises
    ------
    KiyosiError
        If settings are invalid, or model, contract or bumped pricing fails.
    ValueError
        If a Greek name is unknown.
    TypeError
        If greeks is not a string or iterable of strings.
    OSError
        If system entropy or worker creation fails.

    Notes
    -----
    Monte Carlo draws use a fixed seed throughout the request, matching the
    Rust numerical_greeks operation.
    American Monte Carlo uses the exercise grid for both rate bumps when
    the bumps fall on opposite sides of the terminal-sampling boundary.
    """

@overload
def numerical_greeks(
    engine: QuadratureAutocallableEngine
    | FiniteDifferenceAutocallableEngine
    | MonteCarloAutocallableEngine,
    instrument: SnowballOption
    | BinarySnowballOption
    | TernarySnowballOption
    | PhoenixOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticRangeAccrualEngine,
    instrument: RangeAccrualOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticDoubleBarrierEngine
    | FiniteDifferenceDoubleBarrierEngine
    | MonteCarloBarrierEngine,
    instrument: DoubleBarrierOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticDoubleTouchEngine | FiniteDifferenceDoubleTouchEngine,
    instrument: DoubleTouchOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticBarrierEngine
    | CoxRossRubinsteinBarrierEngine
    | MonteCarloBarrierEngine
    | QuadratureBarrierEngine
    | FiniteDifferenceBarrierEngine,
    instrument: BarrierOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticGeometricAveragePriceEngine | MonteCarloAsianEngine,
    instrument: GeometricAveragePriceOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: TurnbullWakemanArithmeticAveragePriceEngine | MonteCarloAsianEngine,
    instrument: ArithmeticAveragePriceOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticEuropeanEngine | MonteCarloVanillaEngine,
    instrument: EuropeanOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticDigitalEngine
    | QuadratureDigitalEngine
    | MonteCarloDigitalEngine
    | CoxRossRubinsteinDigitalEngine
    | FiniteDifferenceDigitalEngine,
    instrument: CashOrNothingOption | AssetOrNothingOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: BjerksundStenslandVanillaEngine | MonteCarloVanillaEngine,
    instrument: AmericanOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: CoxRossRubinsteinVanillaEngine
    | FiniteDifferenceVanillaEngine
    | QuadratureVanillaEngine,
    instrument: EuropeanOption | AmericanOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...
@overload
def numerical_greeks(
    engine: AnalyticBinaryBarrierEngine | FiniteDifferenceBinaryBarrierEngine,
    instrument: BinaryBarrierOption | TouchOption,
    context: PricingContext,
    greeks: Greek | Literal["all"] | Iterable[Greek],
    *,
    spot_shift: _Real | None | EllipsisType = ...,
    volatility_shift: _Real | None | EllipsisType = ...,
    rate_shift: _Real | EllipsisType = ...,
    time_shift: timedelta | None | EllipsisType = ...,
) -> PricingResult: ...

class GeometricAveragePriceOption:
    """Continuously monitored average-price Asian option.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    averaging_start_time : datetime.datetime
        First averaging timestamp, within the contract life.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    realized_average : float or None, optional
        Positive finite prior average; defaults to None (unknown). Must be None
        at or before averaging starts, and supplied strictly after it; time
        consistency is checked at pricing. History covers averaging strictly
        before valuation; callers supply the applicable average.

    Raises
    ------
    InvalidInputError
        If strike, realized_average, life times or the averaging window are
        invalid.
    """

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        averaging_start_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        realized_average: _Real | None | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        averaging_start_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.
        realized_average : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        averaging_start_time: datetime,
        expiry_time: datetime,
        realized_average: _Real | None = None,
    ) -> None: ...
    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def averaging_start_time(self) -> datetime:
        """Return first averaging timestamp, within the contract life."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def realized_average(self) -> float | None:
        """Return the supplied historical average, or None if unknown."""

class AnalyticGeometricAveragePriceEngine(_PricingMethods[GeometricAveragePriceOption]):
    """Prices continuously monitored geometric average-price Asian options.

    Supports deterministic risk-free-rate and dividend-yield curves.

    See Also
    --------
    GeometricAveragePriceOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class ArithmeticAveragePriceOption:
    """Continuously monitored average-price Asian option.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    averaging_start_time : datetime.datetime
        First averaging timestamp, within the contract life.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    realized_average : float or None, optional
        Positive finite prior average; defaults to None (unknown). Must be None
        at or before averaging starts, and supplied strictly after it; time
        consistency is checked at pricing. History covers averaging strictly
        before valuation; callers supply the applicable average.

    Raises
    ------
    InvalidInputError
        If strike, realized_average, life times or the averaging window are
        invalid.
    """

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        averaging_start_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        realized_average: _Real | None | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        option_type : object, optional
            Replacement field.
        strike : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        averaging_start_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.
        realized_average : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        averaging_start_time: datetime,
        expiry_time: datetime,
        realized_average: _Real | None = None,
    ) -> None: ...
    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def averaging_start_time(self) -> datetime:
        """Return first averaging timestamp, within the contract life."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def realized_average(self) -> float | None:
        """Return the supplied historical average, or None if unknown."""

class TurnbullWakemanArithmeticAveragePriceEngine(
    _PricingMethods[ArithmeticAveragePriceOption]
):
    """Continuous arithmetic average-price Asian approximation.

    Requires flat rates before expiry. Uses the Turnbull-Wakeman
    (Levy-compatible) lognormal moment-matching approximation.

    See Also
    --------
    ArithmeticAveragePriceOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class BarrierOption:
    """Single-barrier vanilla option with inclusive barrier touches.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    barrier_level : float
        Positive finite trigger level; equality counts as a touch.
    barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}
        Trigger direction and knock-in or knock-out behavior.
    rebate : float, optional
        Nonnegative finite cash rebate; defaults to zero.
    rebate_timing : {'at_hit', 'at_expiry'}, optional
        Payment timing; at-hit rebates are valid only for knock-outs.
    observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Nonempty, strictly increasing times within life; None selects
        continuous monitoring.
    touch_state : {'untouched', 'touched'} or None, optional
        Strictly prior history. None means unknown; untouched means known no
        hit.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If levels, rebate, life times, monitoring schedule, calendar or rebate
        timing are invalid. Trading-day compatibility is checked on
        construction; valuation-history checks occur at pricing.
    """

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        barrier_level: _Real | EllipsisType = ...,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]
        | EllipsisType = ...,
        rebate: _Real | EllipsisType = ...,
        rebate_timing: Literal["at_hit", "at_expiry"] | EllipsisType = ...,
        observation_schedule: Iterable[datetime] | None | EllipsisType = ...,
        touch_state: Literal["untouched", "touched"] | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        option_type : {'call', 'put'}, optional
            Call or put payoff direction.
        strike : float, optional
            Positive finite strike price.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        barrier_level : float, optional
            Positive finite trigger level; equality counts as a touch.
        barrier_type : str, optional
            One of 'up_and_in', 'up_and_out', 'down_and_in', or 'down_and_out'.
            Barrier direction and knock-in or knock-out behavior.
        rebate : float, optional
            Nonnegative finite cash rebate.
        rebate_timing : {'at_hit', 'at_expiry'}, optional
            Rebate payment timing; at-hit rebates require knock-out.
        observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            The instance's monitoring is the default. None selects continuous
            monitoring. A nonempty iterable selects scheduled monitoring.
        touch_state : {'untouched', 'touched'} or None, optional
            Strictly prior touch history; None clears it to unknown.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        BarrierOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        barrier_level: _Real,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"],
        rebate: _Real = ...,
        rebate_timing: Literal["at_hit", "at_expiry"] = ...,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return the inclusive contract start."""

    @property
    def expiry_time(self) -> datetime:
        """Return the inclusive expiry time."""

    @property
    def barrier_level(self) -> float:
        """Return positive finite trigger level; equality counts as a touch."""

    @property
    def barrier_type(
        self,
    ) -> Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]:
        """Return trigger direction and knock-in or knock-out behavior."""

    @property
    def rebate(self) -> float:
        """Return nonnegative finite cash rebate; defaults to zero."""

    @property
    def rebate_timing(self) -> Literal["at_hit", "at_expiry"]:
        """Return payment timing; at-hit rebates are valid only for knock-outs."""

    @property
    def observation_mode(self) -> Literal["continuous", "scheduled"]:
        """Return continuous monitoring or observations on the supplied times."""

    @property
    def observation_times(self) -> tuple[datetime, ...] | None:
        """Return a copy of the contractual observation times."""

    @property
    def observation_schedule(self) -> ObservationSchedule | None:
        """Return an owned schedule, or None for continuous monitoring."""

    @property
    def touch_state(self) -> Literal["untouched", "touched"] | None:
        """Return strictly prior touch history, or None if unknown."""

class AnalyticBarrierEngine(_PricingMethods[BarrierOption]):
    """Analytic single-barrier pricing with flat rates.

    A sole remaining expiry fixing uses the terminal payoff. Multiple remaining
    fixings use the Broadie-Glasserman-Kou (BGK) continuity correction based on
    their remaining spacing. The expiry fixing uses the contractual barrier.
    Knock-outs use survival-weighted quadrature when closed-form payoff
    terms nearly cancel.

    See Also
    --------
    BarrierOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class DoubleBarrierOption:
    """Vanilla option activated or terminated by either inclusive boundary.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Call or put payoff direction.
    strike : float
        Positive finite strike price.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    lower_barrier : float
        Positive finite lower trigger; equality counts as a touch.
    upper_barrier : float
        Finite upper trigger, strictly above the lower trigger.
    barrier_type : {'knock_in', 'knock_out'}
        Knock-in or knock-out activation by either barrier.
    rebate : float, optional
        Nonnegative finite cash rebate; defaults to zero.
    rebate_timing : {'at_hit', 'at_expiry'}, optional
        Payment timing; at-hit rebates are valid only for knock-outs.
    observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Nonempty, strictly increasing times within life; None selects
        continuous monitoring.
    touch_state : {'untouched', 'touched'} or None, optional
        Strictly prior history. None means unknown; untouched means known no
        hit.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If boundaries, strike, rebate, life times, monitoring schedule or
        rebate timing are invalid. Calendar compatibility is checked on
        construction; history is checked during pricing.
    """

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        lower_barrier: _Real | EllipsisType = ...,
        upper_barrier: _Real | EllipsisType = ...,
        barrier_type: Literal["knock_in", "knock_out"] | EllipsisType = ...,
        rebate: _Real | EllipsisType = ...,
        rebate_timing: Literal["at_hit", "at_expiry"] | EllipsisType = ...,
        observation_schedule: Iterable[datetime] | None | EllipsisType = ...,
        touch_state: Literal["untouched", "touched"] | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        option_type : {'call', 'put'}, optional
            Call or put payoff direction.
        strike : float, optional
            Positive finite strike price.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        lower_barrier, upper_barrier : float, optional
            Positive finite lower and upper triggers, with the lower strictly
            smaller.
        barrier_type : {'knock_in', 'knock_out'}, optional
            Knock-in or knock-out activation at either boundary.
        rebate : float, optional
            Nonnegative finite cash rebate.
        rebate_timing : {'at_hit', 'at_expiry'}, optional
            Rebate payment timing; at-hit rebates require knock-out.
        observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            The instance's monitoring is the default. None selects continuous
            monitoring. A nonempty iterable selects scheduled monitoring.
        touch_state : {'untouched', 'touched'} or None, optional
            Strictly prior touch history; None clears it to unknown.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        DoubleBarrierOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        lower_barrier: _Real,
        upper_barrier: _Real,
        barrier_type: Literal["knock_in", "knock_out"],
        rebate: _Real = ...,
        rebate_timing: Literal["at_hit", "at_expiry"] = ...,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

    @property
    def effective_time(self) -> datetime:
        """Return the inclusive contract start."""

    @property
    def expiry_time(self) -> datetime:
        """Return the inclusive expiry time."""

    @property
    def lower_barrier(self) -> float:
        """Return positive finite lower trigger; equality counts as a touch."""

    @property
    def upper_barrier(self) -> float:
        """Return finite upper trigger, strictly above the lower trigger."""

    @property
    def barrier_type(self) -> Literal["knock_in", "knock_out"]:
        """Return knock-in or knock-out activation by either barrier."""

    @property
    def rebate(self) -> float:
        """Return nonnegative finite cash rebate; defaults to zero."""

    @property
    def rebate_timing(self) -> Literal["at_hit", "at_expiry"]:
        """Return payment timing; at-hit rebates are valid only for knock-outs."""

    @property
    def observation_mode(self) -> Literal["continuous", "scheduled"]:
        """Return continuous monitoring or observations on the supplied times."""

    @property
    def observation_times(self) -> tuple[datetime, ...] | None:
        """Return a copy of the contractual observation times."""

    @property
    def observation_schedule(self) -> ObservationSchedule | None:
        """Return an owned schedule, or None for continuous monitoring."""

    @property
    def touch_state(self) -> Literal["untouched", "touched"] | None:
        """Return strictly prior touch history, or None if unknown."""

class RangeAccrualOption:
    """Range coupon paid at expiry without principal repayment.

    Parameters
    ----------
    notional : float
        Positive finite coupon notional, without principal repayment.
    annual_coupon_rate : float
        Nonnegative finite annual coupon rate in decimal units.
    lower_bound : float
        Inclusive nonnegative lower spot boundary.
    upper_bound : float
        Inclusive finite upper spot boundary, above the lower boundary.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    observation_clock_time : datetime.time
        Required daily observation time, without timezone information.
    realized_hit_count : int or None, optional
        Hits strictly before valuation, or None for unknown history.
        Cannot exceed the number of observations strictly before expiry.
    calendar : TradingCalendar, optional
        Owned observation calendar; defaults to weekdays, independently of
        PricingContext.

    Raises
    ------
    InvalidInputError
        If amounts, bounds or history are invalid, or expiry is not after
        effective_time, or the observation schedule is empty. Pricing checks
        the inclusive contract life and history against elapsed observations.

    Notes
    -----
    Observe trading times in (effective_time, expiry_time]. Bounds are
    inclusive. Settlement may fall on a closed date without adding an
    observation. Payment is notional times annual coupon times Actual/365 Fixed
    life times the fraction of observations inside the range. Payment occurs at
    expiry and is discounted to the valuation time, including when the
    observation schedule is complete. Long schedule builds release the GIL and
    poll Python signals during construction and replacement.
    """

    @property
    def observation_schedule(self) -> ObservationSchedule:
        """Return the daily range observation schedule.

        Observations exclude the effective instant.

        Applies the contract calendar and clock through expiry, independently of
        supplied history. Payment adds no observation.
        """

    @property
    def observation_clock_time(self) -> time:
        """Return the explicitly specified daily observation clock time."""

    def replace(
        self,
        *,
        notional: _Real | EllipsisType = ...,
        annual_coupon_rate: _Real | EllipsisType = ...,
        lower_bound: _Real | EllipsisType = ...,
        upper_bound: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        observation_clock_time: time | EllipsisType = ...,
        realized_hit_count: SupportsIndex | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        notional : object, optional
            Replacement field.
        annual_coupon_rate : object, optional
            Replacement field.
        lower_bound : object, optional
            Replacement field.
        upper_bound : object, optional
            Replacement field.
        effective_time : object, optional
            Replacement field.
        expiry_time : object, optional
            Replacement field.
        observation_clock_time : object, optional
            Replacement field.
        realized_hit_count : object, optional
            Replacement field.
        calendar : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    def __init__(
        self,
        *,
        notional: _Real,
        annual_coupon_rate: _Real,
        lower_bound: _Real,
        upper_bound: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        observation_clock_time: time,
        realized_hit_count: SupportsIndex | None = ...,
        calendar: TradingCalendar = ...,
    ) -> None: ...
    @property
    def notional(self) -> float:
        """Return positive finite coupon notional, without principal repayment."""

    @property
    def annual_coupon_rate(self) -> float:
        """Return nonnegative finite annual coupon rate in decimal units."""

    @property
    def lower_bound(self) -> float:
        """Return inclusive nonnegative lower spot boundary."""

    @property
    def upper_bound(self) -> float:
        """Return inclusive finite upper spot boundary, above the lower boundary."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def realized_hit_count(self) -> int | None:
        """Return hits strictly before valuation, or None for unknown history."""

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

class AnalyticRangeAccrualEngine(_PricingMethods[RangeAccrualOption]):
    """Exact BSM range-coupon marginals with deterministic rate curves.

    See Also
    --------
    RangeAccrualOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class AnalyticDoubleBarrierEngine(_PricingMethods[DoubleBarrierOption]):
    """Flat-rate continuous double-barrier analytics.

    Zero-volatility BSM paths are evaluated exactly, including scheduled
    monitoring.

    See Also
    --------
    DoubleBarrierOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class AnalyticDoubleTouchEngine(_PricingMethods[DoubleTouchOption]):
    """Flat-rate continuous cash double-touch and double-no-touch pricing.

    Either inclusive barrier triggers a touch. Supports expiry payments and
    double-touch at-hit payments; past at-hit payments have zero remaining
    value. Uses image/spectral series and adaptive first-exit integration for
    at-hit payments. Nonconstant rate curves are rejected. At positive
    volatility, unresolved scheduled monitoring is unsupported. Resolved cash
    flows and zero-volatility paths support scheduled monitoring after calendar
    and history validation. Greeks use numerical differences. At expiry they
    follow terminal payoffs, with time Greeks absent. Before expiry at positive
    volatility, barrier equality without a prior touch leaves spot Greeks
    absent; rate and volatility Greeks follow the resolved payoff. Stencils
    crossing a barrier omit affected measures.

    See Also
    --------
    DoubleTouchOption : Supported cash contract.
    FiniteDifferenceDoubleTouchEngine :
        Supports schedules and nonconstant rate curves.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class BinaryBarrierOption:
    """Cash-or-nothing or asset-or-nothing option with barrier monitoring.

    Parameters
    ----------
    option_type : {'call', 'put'}
        Terminal payoff direction; strike equality pays zero.
    strike : float
        Positive finite terminal exercise price.
    effective_time, expiry_time : datetime.datetime
        Inclusive contract life.
    barrier_level : float
        Positive finite trigger level.
    barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}
        Trigger direction and knock-in or knock-out behavior.
    payoff_type : {'cash', 'asset'}
        Explicit settlement choice.
    payout : float or None, optional
        Positive cash amount required for cash settlement; absent for asset
        settlement.
    observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Nonempty, strictly increasing times within life; None selects
        continuous monitoring.
    touch_state : {'untouched', 'touched'} or None, optional
        Strictly prior touch history; defaults to unknown.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If numeric terms, life, schedule or calendar compatibility are invalid.

    Notes
    -----
    Barrier equality touches; terminal strike equality pays zero.
    """

    @overload
    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        barrier_level: _Real,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"],
        payoff_type: Literal["cash"],
        payout: _Real,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @overload
    def __init__(
        self,
        *,
        option_type: Literal["call", "put"],
        strike: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        barrier_level: _Real,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"],
        payoff_type: Literal["asset"],
        payout: None = None,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        barrier_level: _Real | EllipsisType = ...,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]
        | EllipsisType = ...,
        observation_schedule: Iterable[datetime] | None | EllipsisType = ...,
        touch_state: Literal["untouched", "touched"] | None | EllipsisType = ...,
        payoff_type: Literal["cash", "asset"] | EllipsisType = ...,
        payout: _Real | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        option_type : {'call', 'put'}, optional
            Call or put payoff direction.
        strike : float, optional
            Positive finite strike price.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        barrier_level : float, optional
            Positive finite trigger level; equality counts as a touch.
        barrier_type : str, optional
            One of 'up_and_in', 'up_and_out', 'down_and_in', or 'down_and_out'.
            Barrier direction and knock-in or knock-out behavior.
        observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            The instance's monitoring is the default. None selects continuous
            monitoring. A nonempty iterable selects scheduled monitoring.
        touch_state : {'untouched', 'touched'} or None, optional
            Strictly prior touch history; None clears it to unknown.
        payoff_type : {'cash', 'asset'}, optional
            Settlement kind, defaulting to the instance's kind.
        payout : float or None, optional
            A cash payoff requires a cash amount. Select the settlement kind with
            payoff_type.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        BinaryBarrierOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    @property
    def effective_time(self) -> datetime:
        """Return the inclusive contract start."""

    @property
    def expiry_time(self) -> datetime:
        """Return the inclusive expiry time."""

    @property
    def barrier_level(self) -> float:
        """Return positive finite trigger level; equality counts as a touch."""

    @property
    def barrier_type(
        self,
    ) -> Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]:
        """Return trigger direction and knock-in or knock-out behavior."""

    @property
    def observation_mode(self) -> Literal["continuous", "scheduled"]:
        """Return continuous monitoring or observations on the supplied times."""

    @property
    def observation_times(self) -> tuple[datetime, ...] | None:
        """Return a copy of the contractual observation times."""

    @property
    def observation_schedule(self) -> ObservationSchedule | None:
        """Return an owned schedule, or None for continuous monitoring."""

    @property
    def touch_state(self) -> Literal["untouched", "touched"] | None:
        """Return strictly prior touch history, or None if unknown."""

    @property
    def payoff_type(self) -> Literal["cash", "asset"]:
        """Return cash or asset settlement as a choice string."""

    @property
    def payout(self) -> float | None:
        """Return the cash payout, or None for asset settlement."""

    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call or put payoff direction."""

    @property
    def strike(self) -> float:
        """Return the strike price in underlying price units."""

class TouchOption:
    """Strike-free cash or asset one-touch or no-touch contract.

    Parameters
    ----------
    effective_time, expiry_time : datetime.datetime
        Inclusive contract life.
    barrier_level : float
        Positive finite trigger level; equality counts as a touch.
    barrier_type : {'up_and_in', 'up_and_out', 'down_and_in', 'down_and_out'}
        In selects one-touch; out selects no-touch. Up/down selects direction.
    payoff_type : {'cash', 'asset'}
        Explicit settlement choice.
    payout : float or None, optional
        Positive cash amount required for cash settlement; absent for asset
        settlement.
    settlement_timing : {'at_hit', 'at_expiry'}, optional
        Defaults to expiry; at-hit settlement requires a one-touch.
    observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Nonempty, strictly increasing times within life; None selects
        continuous monitoring.
    touch_state : {'untouched', 'touched'} or None, optional
        Strictly prior touch history; defaults to unknown.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If numeric terms, life, monitoring or calendar terms are invalid, or
        at-hit settlement is requested for a no-touch.

    Notes
    -----
    Prior at-hit payments are settled. A current asset hit transfers spot;
    a future continuous asset hit transfers the barrier amount.
    """

    @overload
    def __init__(
        self,
        *,
        effective_time: datetime,
        expiry_time: datetime,
        barrier_level: _Real,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"],
        payoff_type: Literal["cash"],
        payout: _Real,
        settlement_timing: Literal["at_hit", "at_expiry"] = ...,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @overload
    def __init__(
        self,
        *,
        effective_time: datetime,
        expiry_time: datetime,
        barrier_level: _Real,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"],
        payoff_type: Literal["asset"],
        payout: None = None,
        settlement_timing: Literal["at_hit", "at_expiry"] = ...,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

    def replace(
        self,
        *,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        barrier_level: _Real | EllipsisType = ...,
        barrier_type: Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]
        | EllipsisType = ...,
        settlement_timing: Literal["at_hit", "at_expiry"] | EllipsisType = ...,
        observation_schedule: Iterable[datetime] | None | EllipsisType = ...,
        touch_state: Literal["untouched", "touched"] | None | EllipsisType = ...,
        payoff_type: Literal["cash", "asset"] | EllipsisType = ...,
        payout: _Real | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        barrier_level : float, optional
            Positive finite trigger level; equality counts as a touch.
        barrier_type : str, optional
            One of 'up_and_in', 'up_and_out', 'down_and_in', or 'down_and_out'.
            Barrier direction and knock-in or knock-out behavior.
        settlement_timing : {'at_hit', 'at_expiry'}, optional
            Payment timing; at-hit settlement requires a one-touch contract.
        observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            The instance's monitoring is the default. None selects continuous
            monitoring. A nonempty iterable selects scheduled monitoring.
        touch_state : {'untouched', 'touched'} or None, optional
            Strictly prior touch history; None clears it to unknown.
        payoff_type : {'cash', 'asset'}, optional
            Settlement kind, defaulting to the instance's kind.
        payout : float or None, optional
            A cash payoff requires a cash amount. Select the settlement kind with
            payoff_type.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        TouchOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    @property
    def effective_time(self) -> datetime:
        """Return the inclusive contract start."""

    @property
    def expiry_time(self) -> datetime:
        """Return the inclusive expiry time."""

    @property
    def barrier_level(self) -> float:
        """Return positive finite trigger level; equality counts as a touch."""

    @property
    def barrier_type(
        self,
    ) -> Literal["up_and_in", "up_and_out", "down_and_in", "down_and_out"]:
        """Return trigger direction and knock-in or knock-out behavior."""

    @property
    def observation_mode(self) -> Literal["continuous", "scheduled"]:
        """Return continuous monitoring or observations on the supplied times."""

    @property
    def observation_times(self) -> tuple[datetime, ...] | None:
        """Return a copy of the contractual observation times."""

    @property
    def observation_schedule(self) -> ObservationSchedule | None:
        """Return an owned schedule, or None for continuous monitoring."""

    @property
    def touch_state(self) -> Literal["untouched", "touched"] | None:
        """Return strictly prior touch history, or None if unknown."""

    @property
    def payoff_type(self) -> Literal["cash", "asset"]:
        """Return cash or asset settlement as a choice string."""

    @property
    def payout(self) -> float | None:
        """Return the cash payout, or None for asset settlement."""

    @property
    def settlement_timing(self) -> Literal["at_hit", "at_expiry"]:
        """Return at-hit or expiry payment; no-touch contracts settle only at expiry."""

class AnalyticBinaryBarrierEngine(_PricingMethods[BinaryBarrierOption | TouchOption]):
    """Flat-rate binary-barrier and single-touch analytics.

    A sole remaining expiry fixing uses the terminal payoff. Multiple remaining
    fixings use the Broadie-Glasserman-Kou (BGK) continuity correction based on
    their remaining spacing. The expiry fixing uses the contractual barrier.
    Binary knock-outs integrate the surviving payoff directly over narrow
    paying intervals.

    See Also
    --------
    BinaryBarrierOption : Supported contract.
    TouchOption : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(self) -> None: ...

class DoubleTouchOption:
    """Cash double one-touch or double no-touch option with inclusive barriers.

    Parameters
    ----------
    effective_time, expiry_time : datetime.datetime
        Inclusive contract life.
    lower_barrier, upper_barrier : float
        Positive finite boundaries, with lower strictly below upper.
    barrier_type : {'knock_in', 'knock_out'}
        Knock-in selects double one-touch; knock-out selects double no-touch.
    payout : float
        Positive finite cash payment.
    settlement_timing : {'at_hit', 'at_expiry'}, optional
        Defaults to expiry; at-hit settlement requires double one-touch.
    observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Nonempty, strictly increasing times within life; None selects
        continuous monitoring.
    touch_state : {'untouched', 'touched'} or None, optional
        Strictly prior touch history; defaults to unknown.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If numeric terms, life, monitoring or calendar terms are invalid, or
        at-hit settlement is requested for double no-touch.

    Notes
    -----
    Double one-touch pays when either barrier is touched; double no-touch pays
    only if neither barrier is touched during monitoring. Prior at-hit payments
    have no remaining value.
    """

    def __init__(
        self,
        *,
        effective_time: datetime,
        expiry_time: datetime,
        lower_barrier: _Real,
        upper_barrier: _Real,
        barrier_type: Literal["knock_in", "knock_out"],
        payout: _Real,
        settlement_timing: Literal["at_hit", "at_expiry"] = ...,
        observation_schedule: Iterable[datetime] | None = None,
        touch_state: Literal["untouched", "touched"] | None = None,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

    def replace(
        self,
        *,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        lower_barrier: _Real | EllipsisType = ...,
        upper_barrier: _Real | EllipsisType = ...,
        barrier_type: Literal["knock_in", "knock_out"] | EllipsisType = ...,
        settlement_timing: Literal["at_hit", "at_expiry"] | EllipsisType = ...,
        observation_schedule: Iterable[datetime] | None | EllipsisType = ...,
        touch_state: Literal["untouched", "touched"] | None | EllipsisType = ...,
        payout: _Real | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        lower_barrier, upper_barrier : float, optional
            Positive finite lower and upper triggers, with the lower strictly
            smaller.
        barrier_type : {'knock_in', 'knock_out'}, optional
            Knock-in or knock-out activation at either boundary.
        settlement_timing : {'at_hit', 'at_expiry'}, optional
            Payment timing; at-hit settlement requires a one-touch contract.
        observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            The instance's monitoring is the default. None selects continuous
            monitoring. A nonempty iterable selects scheduled monitoring.
        touch_state : {'untouched', 'touched'} or None, optional
            Strictly prior touch history; None clears it to unknown.
        payout : float, optional
            Positive finite cash payment.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        DoubleTouchOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    @property
    def effective_time(self) -> datetime:
        """Return the inclusive contract start."""

    @property
    def expiry_time(self) -> datetime:
        """Return the inclusive expiry time."""

    @property
    def lower_barrier(self) -> float:
        """Return positive finite lower trigger; equality counts as a touch."""

    @property
    def upper_barrier(self) -> float:
        """Return finite upper trigger, strictly above the lower trigger."""

    @property
    def payout(self) -> float:
        """Return the positive finite cash payout."""

    @property
    def barrier_type(self) -> Literal["knock_in", "knock_out"]:
        """Return knock_in for one-touch or knock_out for no-touch payment."""

    @property
    def settlement_timing(self) -> Literal["at_hit", "at_expiry"]:
        """Return at-hit or expiry payment; no-touch contracts settle only at expiry."""

    @property
    def observation_mode(self) -> Literal["continuous", "scheduled"]:
        """Return continuous monitoring or observations on the supplied times."""

    @property
    def observation_times(self) -> tuple[datetime, ...] | None:
        """Return a copy of the contractual observation times."""

    @property
    def observation_schedule(self) -> ObservationSchedule | None:
        """Return an owned schedule, or None for continuous monitoring."""

    @property
    def touch_state(self) -> Literal["untouched", "touched"] | None:
        """Return strictly prior touch history, or None if unknown."""

class QuadratureAutocallableEngine(
    _PricingMethods[
        SnowballOption | BinarySnowballOption | TernarySnowballOption | PhoenixOption
    ]
):
    """Flat-rate quadrature pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Base number of spatial intervals, at least 4; defaults to 512. Event
        boundaries may add intervals; Simpson panels round up to even.
    integration_standard_deviations : float, optional
        Positive finite integration extent in standard deviations; defaults to
        8.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 4 or integration_standard_deviations is
        nonpositive or non-finite.
        Gaussian grid pricing also raises this if the estimated grid or
        transition workspace exceeds 256 MiB, or rollback exceeds one
        billion node and cell visits.
        Simpson integration, when used, rejects more than 250 million panels
        across all sections.

    See Also
    --------
    SnowballOption : Supported contract.
    BinarySnowballOption : Supported contract.
    TernarySnowballOption : Supported contract.
    PhoenixOption : Supported contract.

    Notes
    -----
    Preserves cash and asset payments below the spatial grid, including
    zero-lower-strike losses after large spot declines.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        integration_standard_deviations: _Real = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        integration_standard_deviations: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        integration_standard_deviations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def integration_standard_deviations(self) -> float:
        """Return the integration extent in standard deviations."""

class KnockInObservation:
    """Knock-in observation rule with an owned daily clock when applicable.

    Notes
    -----
    Construct with every_trading_day(observation_clock_time) or at_expiry().
    Knock-out and coupon timestamps are supplied independently through
    the corresponding product observation records.
    """

    def __eq__(self, other: object) -> bool: ...
    @staticmethod
    def every_trading_day(observation_clock_time: time) -> KnockInObservation:
        """Create daily knock-in observation on trading days.

        Parameters
        ----------
        observation_clock_time : datetime.time
            Timezone-free daily knock-in clock with microsecond precision.

        Returns
        -------
        KnockInObservation
            Immutable daily observation rule.

        Raises
        ------
        TypeError
            If the clock representation is invalid or timezone-aware.
        """

    @staticmethod
    def at_expiry() -> KnockInObservation:
        """Create knock-in observation only at the contract's expiry timestamp.

        Returns
        -------
        KnockInObservation
            Immutable expiry-only observation rule without a daily clock.
        """

    @property
    def kind(self) -> Literal["every_trading_day", "at_expiry"]:
        """Return every_trading_day or at_expiry."""

    @property
    def observation_clock_time(self) -> time | None:
        """Return the owned daily clock, or None for expiry-only observation."""

class SnowballObservation:
    """Snowball knock-out observation with a finite annual coupon.

    Parameters
    ----------
    time : datetime.datetime
        Exact observation timestamp.
    knock_out_level : float
        Positive finite inclusive knock-out threshold.
    coupon_rate : float
        Finite signed annual knock-out coupon; supply zero explicitly for no
        coupon.

    Raises
    ------
    InvalidInputError
        If the level is nonpositive or non-finite, or the coupon is non-finite.

    Notes
    -----
    Numeric terms are validated in Rust; the note validates ordering, life
    bounds and calendar compatibility. Phoenix uses KnockOutObservation and
    CouponObservation.
    """

    def replace(
        self,
        *,
        time: datetime | EllipsisType = ...,
        knock_out_level: _Real | EllipsisType = ...,
        coupon_rate: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated observation with the supplied fields replaced.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        time : datetime.datetime, optional
            Observation timestamp.
        knock_out_level : float, optional
            Positive finite knock-out threshold.
        coupon_rate : float, optional
            Finite annual snowball coupon.

        Returns
        -------
        SnowballObservation
            Validated copy. The note checks schedule constraints.

        Raises
        ------
        InvalidInputError
            If the level is nonpositive or non-finite, or the coupon is non-finite.
        TypeError
            If a field has an invalid representation.
        """

    def __init__(
        self, time: datetime, knock_out_level: _Real, *, coupon_rate: _Real
    ) -> None: ...
    @property
    def time(self) -> datetime:
        """Return exact observation time."""

    @property
    def knock_out_level(self) -> float:
        """Return the positive finite knock-out threshold."""

    @property
    def coupon_rate(self) -> float:
        """Return the finite annual snowball coupon rate."""

    @staticmethod
    def from_columns(
        autocall_times: Iterable[datetime],
        knock_out_levels: Iterable[_Real],
        *,
        knock_out_coupon_rates: Iterable[_Real],
    ) -> list[SnowballObservation]:
        """Combine parallel sequences into validated snowball observation records.

        Parameters
        ----------
        autocall_times : iterable of datetime.datetime
            Knock-out and coupon observation times; the note checks ordering and
            life bounds.
        knock_out_levels : iterable of float
            Positive inclusive knock-out levels, one per observation timestamp.
        knock_out_coupon_rates : iterable of float
            Explicit annual snowball coupons, including zero for no coupon.

        Returns
        -------
        list of SnowballObservation
            Observation records.

        Raises
        ------
        InvalidInputError
            If sequence lengths differ, the record count exceeds 4,194,304,
            or numeric levels or coupons are invalid.
        TypeError
            If an argument is missing or a value has an invalid representation.

        Notes
        -----
        The note constructor validates ordering, life bounds and calendar
        compatibility.

        Passing an ObservationSchedule copies its timestamps into the records; the
        records carry no calendar. Pass calendar=schedule.calendar to the note
        constructor to preserve its observation calendar. Raw note constructors
        require an explicit calendar, including for daily knock-in monitoring.

        Examples
        --------
        Forward a schedule's custom calendar when constructing a snowball:

        >>> from datetime import datetime, time
        >>> from kiyosi import instruments as ins, market
        >>> start, end = datetime(2025, 1, 2, 15), datetime(2025, 1, 10, 15)
        >>> calendar = market.TradingCalendar.custom(
        ...     base=market.TradingCalendar.weekdays(),
        ...     closed_dates=[datetime(2025, 1, 6).date()],
        ... )
        >>> schedule = market.ObservationSchedule(
        ...     times=[end], start_time=start, end_time=end, calendar=calendar,
        ... )
        >>> records = ins.SnowballObservation.from_columns(
        ...     schedule, [110], knock_out_coupon_rates=[0.1],
        ... )
        >>> daily = ins.KnockInObservation.every_trading_day(time(15))
        >>> note = ins.SnowballOption(
        ...     maturity_coupon_rate=0.1, initial_spot=100, knock_in_level=80,
        ...     upper_strike=100, lower_strike=0,
        ...     knock_in_observation=daily, effective_time=start, expiry_time=end,
        ...     autocall_observations=records,
        ...     calendar=schedule.calendar,
        ... )
        >>> note.calendar == schedule.calendar
        True
        >>> len(note.knock_in_observation_schedule)
        6
        """

class SnowballOption:
    """Snowball with knock-out coupons and capped knock-in downside loss.

    Parameters
    ----------
    maturity_coupon_rate : float
        Finite annual maturity coupon rate in decimal units.
    initial_spot : float
        Positive reference spot used to normalize downside losses.
    knock_in_level : float
        Positive strict downside threshold.
    upper_strike : float
        Positive upper terminal settlement strike.
    lower_strike : float
        Nonnegative lower terminal strike, at most the upper strike.
    knock_in_observation : KnockInObservation
        Observe knock-in on every trading day or only at expiry.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    autocall_observations : iterable of SnowballObservation
        Nonempty, strictly ordered knock-out and coupon observations within
        life, with at most 4,194,304 records.
    barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
        Events strictly before valuation. None is unknown; no_event means no
        prior knock-in or knock-out; knocked_in means an outstanding knocked-in
        note; knocked_out means settled with no remaining value. The engine
        handles observations at valuation using current spot. Callers supply
        applicable state.
    principal_redemption_ratio : float, optional
        Nonnegative normalized principal, independent of coupons and losses.
    rebate_rate : float, optional
        Finite nonnegative flat rebate per unit of original notional, default
        0.
    annual_rebate_rate : float, optional
        Finite nonnegative annualized rebate rate, default 0. Accrues from
        effective time to actual knock-out or expiry using Actual/365 Fixed,
        including intraday time and nontrading days. Both rebates are additive
        to coupons and principal gains or losses and pay once at termination.
        A note knocked out before valuation is settled and has zero value.
    calendar : TradingCalendar
        Required owned observation calendar. Records carry no calendar; pass
        schedule.calendar when constructing from a schedule. Controls
        contractual observations independently of PricingContext.

    Raises
    ------
    InvalidInputError
        If amounts, strikes, life times or observation terms are invalid.
        Calendar compatibility is checked on construction; prior barrier
        history is checked during pricing.
    """

    @property
    def knock_in_observation_schedule(self) -> ObservationSchedule:
        """Return an owned whole-life knock-in schedule, or None without knock-in.

        Daily monitoring includes the effective instant at the contractual clock on
        open dates. Expiry-only monitoring returns just expiry. Observations for
        knock-out and coupons are supplied by the product observation lists.
        Long scans release the GIL and poll Python signals.
        """

    def replace(
        self,
        *,
        maturity_coupon_rate: _Real | EllipsisType = ...,
        initial_spot: _Real | EllipsisType = ...,
        knock_in_level: _Real | EllipsisType = ...,
        upper_strike: _Real | EllipsisType = ...,
        lower_strike: _Real | EllipsisType = ...,
        knock_in_observation: KnockInObservation | EllipsisType = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"]
        | None
        | EllipsisType = ...,
        principal_redemption_ratio: _Real | EllipsisType = ...,
        rebate_rate: _Real | EllipsisType = ...,
        annual_rebate_rate: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        autocall_observations: Iterable[SnowballObservation] | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        maturity_coupon_rate, initial_spot, knock_in_level : float, optional
            Annual maturity coupon, reference spot, and strict downside barrier.
        upper_strike, lower_strike : float, optional
            Upper and lower strikes defining the downside loss interval.
        knock_in_observation : KnockInObservation, optional
            Daily or expiry-only knock-in monitoring rule.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Strictly prior event history; None clears it to unknown.
        principal_redemption_ratio : float, optional
            Finite nonnegative principal redemption per unit of original notional.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional.
            Defaults to the instance's value.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate. Defaults to the instance's
            value. Accrues from effective time to actual knock-out or expiry using
            Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        autocall_observations : iterable of SnowballObservation, optional
            Product-specific knock-out and coupon observations, in time order.
        calendar : TradingCalendar, optional
            Owned contractual observation calendar, defaulting to the instance's
            calendar.

        Returns
        -------
        SnowballOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    def with_coupon(
        self,
        first_observation_coupon: _Real,
        *,
        quote_convention: _pricing.CouponQuoteConvention,
    ) -> Self:
        """Return a note with the quoted first coupon and preserved coupon spreads.

        Parameters
        ----------
        first_observation_coupon : float
            Absolute annual first observation coupon, not an additive shift. All
            observation coupons shift equally to preserve their spreads.
        quote_convention : CouponQuoteConvention
            Whether to shift the maturity coupon or preserve it.

        Returns
        -------
        SnowballOption
            New note of the same type, preserving history and other terms.

        Raises
        ------
        InvalidInputError
            If shifted coupons are non-finite or violate contractual constraints.
        """

    def __init__(
        self,
        *,
        maturity_coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        upper_strike: _Real,
        lower_strike: _Real,
        knock_in_observation: KnockInObservation,
        effective_time: datetime,
        expiry_time: datetime,
        autocall_observations: Iterable[SnowballObservation],
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar,
    ) -> None: ...
    @property
    def autocall_observations(self) -> tuple[SnowballObservation, ...]:
        """Return owned copies of the contractual knock-out and coupon observations.

        Knock-in monitoring is available through knock_in_observation_schedule.
        """

    @property
    def autocall_times(self) -> tuple[datetime, ...]:
        """Return a copy of the contractual knock-out and coupon observation times.

        Excludes independently scheduled knock-in monitoring.
        """

    @property
    def knock_out_levels(self) -> tuple[float, ...]:
        """Return copied knock-out thresholds in observation order."""

    @property
    def knock_out_coupon_rates(self) -> tuple[float, ...]:
        """Return copied annual knock-out coupons in observation order."""

    @property
    def maturity_coupon_rate(self) -> float:
        """Return finite annual maturity coupon rate in decimal units."""

    @property
    def initial_spot(self) -> float:
        """Return positive reference spot used to normalize downside losses."""

    @property
    def knock_in_level(self) -> float:
        """Return positive strict downside threshold."""

    @property
    def upper_strike(self) -> float:
        """Return positive upper terminal settlement strike."""

    @property
    def lower_strike(self) -> float:
        """Return nonnegative lower terminal strike, at most the upper strike."""

    @property
    def rebate_rate(self) -> float:
        """Return the flat rebate proportion paid once at knock-out or maturity."""

    @property
    def annual_rebate_rate(self) -> float:
        """Return the annualized rebate rate accrued from effective time to exit."""

    @property
    def principal_redemption_ratio(self) -> float:
        """Return nonnegative normalized principal, independent of coupons and losses."""

    @property
    def knock_in_observation(self) -> KnockInObservation:
        """Return an owned knock-in observation rule."""

    @property
    def barrier_state(self) -> Literal["no_event", "knocked_in", "knocked_out"] | None:
        """Return strictly prior autocallable history, or None if unknown."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's monitoring calendar."""

    @staticmethod
    def standard(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with flat knock-out terms and daily knock-in.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def european(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with knock-in observed only at expiry.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed only at expiry.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def step_down(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        initial_knock_out_level: _Real,
        knock_out_level_decrement: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with decreasing knock-out levels.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        initial_knock_out_level : float
            Positive knock-out threshold at the first observation.
        knock_out_level_decrement : float
            Absolute price decrement after each observation; may be negative.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.
        Decrements apply after each observation. The first uses the initial
        value. Signed coupons and decrements require valid expanded terms.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def both_down(
        *,
        initial_coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        initial_knock_out_level: _Real,
        coupon_rate_decrement: _Real,
        knock_out_level_decrement: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with decreasing coupons and knock-out levels.

        Parameters
        ----------
        initial_coupon_rate : float
            Annual coupon rate at the first observation.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        initial_knock_out_level : float
            Positive knock-out threshold at the first observation.
        coupon_rate_decrement : float
            Absolute decimal-rate decrement after each observation.
        knock_out_level_decrement : float
            Absolute price decrement after each observation; may be negative.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.
        Decrements apply after each observation. The first uses the initial
        value. Signed coupons and decrements require valid expanded terms.
        Maturity uses the final observation coupon.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def dual_coupon(
        *,
        knock_out_coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        maturity_coupon_rate: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with separate knock-out and maturity coupons.

        Parameters
        ----------
        knock_out_coupon_rate : float
            Annual coupon rate for knock-out settlement.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        maturity_coupon_rate : float
            Finite annual maturity coupon rate in decimal units.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def parachute(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        final_knock_out_level: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with a distinct final knock-out level.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        final_knock_out_level : float
            Positive threshold replacing only the final knock-out level.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def otm(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        upper_strike: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball with a replaced upper terminal strike.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        upper_strike : float
            Positive upper terminal settlement strike.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def loss_capped(
        *,
        coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        lower_strike: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a snowball whose lower terminal strike caps downside loss.

        Parameters
        ----------
        coupon_rate : float
            Finite annual coupon rate in decimal units.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        lower_strike : float
            Nonnegative lower terminal strike, at most the upper strike.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def early_profit(
        *,
        first_coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        second_coupon_rate: _Real,
        first_stage_end_time: datetime,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a two-stage early-profit snowball.

        Parameters
        ----------
        first_coupon_rate : float
            Finite signed annual coupon rate through first_stage_end_time.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        second_coupon_rate : float
            Finite signed annual coupon rate after the cutoff and at maturity.
        first_stage_end_time : datetime.datetime
            Inclusive first-stage end within life and strictly before expiry.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.
        Knock-out uses the observation's stage rate over the holding period.
        Maturity uses the final stage rate. Cutoffs may fall outside trading or
        observation times. Stages can be empty and rates can increase.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

    @staticmethod
    def butterfly(
        *,
        first_coupon_rate: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        second_coupon_rate: _Real,
        third_coupon_rate: _Real,
        first_stage_end_time: datetime,
        second_stage_end_time: datetime,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        knock_in_observation_clock_time: time,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> SnowballOption:
        """Create a three-stage butterfly snowball.

        Parameters
        ----------
        first_coupon_rate : float
            Finite signed annual coupon rate through first_stage_end_time.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict downside threshold.
        knock_out_level : float
            Positive inclusive knock-out threshold.
        second_coupon_rate : float
            Finite signed annual coupon in the second stage.
        third_coupon_rate : float
            Finite signed annual coupon in the third stage and at maturity.
        first_stage_end_time : datetime.datetime
            Inclusive first-stage end within life and before second_stage_end_time.
        second_stage_end_time : datetime.datetime
            Inclusive second-stage end strictly before expiry.
        autocall_times : iterable of datetime.datetime
            Strictly increasing knock-out and coupon observation times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Events strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out; knocked_in means an outstanding knocked-in
            note; knocked_out means settled with no remaining value. The engine
            handles observations at valuation using current spot. Callers supply
            applicable state.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupons and losses.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        SnowballOption
            Validated owned contract.

        Raises
        ------
        InvalidInputError
            If contractual amounts, life times or observation terms are invalid.

        Notes
        -----
        Knock-in is observed on every trading day.
        Knock-out uses the observation's stage rate over the holding period.
        Maturity uses the final stage rate. Cutoffs may fall outside trading or
        observation times. Stages can be empty and rates can increase.

        The returned SnowballOption stores observation and maturity coupons
        separately. To edit its first annual observation coupon while preserving
        coupon spreads, use the returned note's quoting operation:

        .. code-block:: python

            edited = note.with_coupon(
                first_observation_coupon=0.15,
                quote_convention="shift_maturity_coupon",
            )

        This convention shifts the maturity coupon by the same amount. Use
        preserve_maturity_coupon to keep maturity fixed. Replacing only
        maturity_coupon_rate edits only the maturity coupon.
        """

class KnockOutObservation:
    """One Phoenix knock-out observation with a positive inclusive threshold.

    Parameters
    ----------
    time : datetime.datetime
        Exact timezone-free observation timestamp.
    knock_out_level : float
        Finite observation threshold; knock-out levels are positive and coupon
        barriers are nonnegative. A zero coupon barrier is unconditional.

    Raises
    ------
    InvalidInputError
        If the threshold is outside its domain.
    TypeError
        If the timestamp or number representation is invalid.
    """

    def __init__(self, time: datetime, knock_out_level: _Real) -> None: ...
    @property
    def time(self) -> datetime:
        """Return the exact observation timestamp."""

    @property
    def knock_out_level(self) -> float:
        """Return the validated observation threshold."""

    def replace(
        self,
        *,
        time: datetime | EllipsisType = ...,
        knock_out_level: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with the supplied fields applied.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        time : datetime.datetime, optional
            Observation timestamp, defaulting to the instance's timestamp.
        knock_out_level : float, optional
            Threshold, defaulting to the instance's threshold.

        Returns
        -------
        KnockOutObservation
            Independent validated observation.

        Raises
        ------
        InvalidInputError
            If the threshold is outside its domain.
        TypeError
            If the timestamp or number representation is invalid.
        """

class CouponObservation:
    """One Phoenix coupon observation with a nonnegative inclusive threshold.

    Parameters
    ----------
    time : datetime.datetime
        Exact timezone-free observation timestamp.
    coupon_barrier_level : float
        Finite observation threshold; knock-out levels are positive and coupon
        barriers are nonnegative. A zero coupon barrier is unconditional.

    Raises
    ------
    InvalidInputError
        If the threshold is outside its domain.
    TypeError
        If the timestamp or number representation is invalid.
    """

    def __init__(self, time: datetime, coupon_barrier_level: _Real) -> None: ...
    @property
    def time(self) -> datetime:
        """Return the exact observation timestamp."""

    @property
    def coupon_barrier_level(self) -> float:
        """Return the validated observation threshold."""

    def replace(
        self,
        *,
        time: datetime | EllipsisType = ...,
        coupon_barrier_level: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with the supplied fields applied.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        time : datetime.datetime, optional
            Observation timestamp, defaulting to the instance's timestamp.
        coupon_barrier_level : float, optional
            Threshold, defaulting to the instance's threshold.

        Returns
        -------
        CouponObservation
            Independent validated observation.

        Raises
        ------
        InvalidInputError
            If the threshold is outside its domain.
        TypeError
            If the timestamp or number representation is invalid.
        """

class PhoenixOption:
    """Autocallable with conditional period coupons and capped downside loss.

    Parameters
    ----------
    coupon_per_period : float
        Finite signed coupon proportion per qualifying observation, independent
        of period length.
    initial_spot : float
        Positive reference spot used to normalize downside losses.
    knock_in_level : float
        Positive strict downside threshold.
    upper_strike : float
        Positive upper terminal settlement strike.
    lower_strike : float
        Nonnegative lower terminal strike, at most the upper strike.
    knock_in_observation : KnockInObservation
        Observe knock-in on every trading day or only at expiry.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    knock_out_observations : iterable of KnockOutObservation
        Nonempty, strictly ordered knock-out observations within life.
    coupon_observations : iterable of CouponObservation
        Independent nonempty, strictly ordered coupon observations within life.
        The coupon and knock-out lists can contain up to 4,194,304 records
        combined.
    barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
        Events strictly before valuation. None is unknown; no_event means no
        prior knock-in or knock-out; knocked_in means an outstanding knocked-in
        note; knocked_out means settled with no remaining value. The engine
        handles observations at valuation using current spot. Callers supply
        applicable state.
    principal_redemption_ratio : float, optional
        Nonnegative normalized principal, independent of coupons and losses.
    rebate_rate : float, optional
        Finite nonnegative flat rebate per unit of original notional, default
        0.
    annual_rebate_rate : float, optional
        Finite nonnegative annualized rebate rate, default 0. Accrues from
        effective time to actual knock-out or expiry using Actual/365 Fixed,
        including intraday time and nontrading days. Both rebates are additive
        to coupons and principal gains or losses and pay once at termination.
        A note knocked out before valuation is settled and has zero value.
    calendar : TradingCalendar
        Required owned observation calendar. Records carry no calendar; pass
        schedule.calendar when constructing from a schedule. Controls
        contractual observations independently of PricingContext.

    Raises
    ------
    TypeError
        If a required value is missing or a supplied representation is invalid.
    InvalidInputError
        If amounts, strikes, life times or either observation list are invalid.

    Notes
    -----
    Periodic coupons pay once per qualifying observation, including at the
    effective timestamp, without time accrual. None is not a coupon value.
    Coupon and knock-out barriers are inclusive; knock-in is strict. Past
    coupons are settled. There is no coupon memory or maturity coupon.
    Knock-out and coupon schedules are independent; neither implies an
    observation in the other. Expiry adds no implicit coupon or knock-out
    observation.
    """

    def with_coupon(self, *, coupon_per_period: _Real) -> Self:
        """Return a note with the supplied periodic coupon rate.

        History and other terms are preserved.

        Parameters
        ----------
        coupon_per_period : float
            Finite signed payment per observation, as a proportion of initial
            notional.

        Returns
        -------
        PhoenixOption
            Note using the supplied periodic coupon rate.

        Raises
        ------
        InvalidInputError
            If the coupon is non-finite.
        TypeError
            If the supplied representation is invalid.
        """

    @property
    def knock_in_observation_schedule(self) -> ObservationSchedule:
        """Return an owned whole-life knock-in schedule, or None without knock-in.

        Daily monitoring includes the effective instant at the contractual clock on
        open dates. Expiry-only monitoring returns just expiry. Observations for
        knock-out and coupons are supplied by the product observation lists.
        Long scans release the GIL and poll Python signals.
        """

    def replace(
        self,
        *,
        coupon_per_period: _Real | EllipsisType = ...,
        initial_spot: _Real | EllipsisType = ...,
        knock_in_level: _Real | EllipsisType = ...,
        upper_strike: _Real | EllipsisType = ...,
        lower_strike: _Real | EllipsisType = ...,
        knock_in_observation: KnockInObservation | EllipsisType = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"]
        | None
        | EllipsisType = ...,
        principal_redemption_ratio: _Real | EllipsisType = ...,
        rebate_rate: _Real | EllipsisType = ...,
        annual_rebate_rate: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        knock_out_observations: Iterable[KnockOutObservation] | EllipsisType = ...,
        coupon_observations: Iterable[CouponObservation] | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        coupon_per_period : float, optional
            Finite signed periodic coupon rate.
        initial_spot, knock_in_level, upper_strike, lower_strike : float, optional
            Reference spot, strict downside barrier, and loss interval strikes.
        knock_in_observation : KnockInObservation, optional
            Daily or expiry-only knock-in monitoring rule.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Strictly prior event history; None clears it to unknown.
        principal_redemption_ratio : float, optional
            Finite nonnegative principal redemption per unit of original notional.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional.
            Defaults to the instance's value.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate. Defaults to the instance's
            value. Accrues from effective time to actual knock-out or expiry using
            Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        knock_out_observations : iterable of KnockOutObservation, optional
            Knock-out observations in time order.
        coupon_observations : iterable of CouponObservation, optional
            Independent coupon observations in time order.
        calendar : TradingCalendar, optional
            Owned contractual observation calendar, defaulting to the instance's
            calendar.

        Returns
        -------
        PhoenixOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid, including a None coupon.
        """

    def __init__(
        self,
        *,
        coupon_per_period: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        upper_strike: _Real,
        lower_strike: _Real,
        knock_in_observation: KnockInObservation,
        effective_time: datetime,
        expiry_time: datetime,
        knock_out_observations: Iterable[KnockOutObservation],
        coupon_observations: Iterable[CouponObservation],
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar,
    ) -> None: ...
    @property
    def knock_out_observations(self) -> tuple[KnockOutObservation, ...]:
        """Return owned copies of the knock-out observations."""

    @property
    def knock_out_times(self) -> tuple[datetime, ...]:
        """Return copied exact knock-out observation times."""

    @property
    def knock_out_levels(self) -> tuple[float, ...]:
        """Return copied knock-out thresholds in knock-out observation order."""

    @property
    def coupon_barrier_levels(self) -> tuple[float, ...]:
        """Return copied Phoenix coupon thresholds in observation order."""

    @property
    def coupon_per_period(self) -> float:
        """Return the finite signed coupon proportion per qualifying observation."""

    @property
    def initial_spot(self) -> float:
        """Return positive reference spot used to normalize downside losses."""

    @property
    def knock_in_level(self) -> float:
        """Return positive strict downside threshold."""

    @property
    def upper_strike(self) -> float:
        """Return positive upper terminal settlement strike."""

    @property
    def lower_strike(self) -> float:
        """Return nonnegative lower terminal strike, at most the upper strike."""

    @property
    def rebate_rate(self) -> float:
        """Return the flat rebate proportion paid once at knock-out or maturity."""

    @property
    def annual_rebate_rate(self) -> float:
        """Return the annualized rebate rate accrued from effective time to exit."""

    @property
    def principal_redemption_ratio(self) -> float:
        """Return nonnegative normalized principal, independent of coupons and losses."""

    @property
    def knock_in_observation(self) -> KnockInObservation:
        """Return an owned knock-in observation rule."""

    @property
    def barrier_state(self) -> Literal["no_event", "knocked_in", "knocked_out"] | None:
        """Return strictly prior autocallable history, or None if unknown."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's monitoring calendar."""

    @property
    def coupon_observations(self) -> tuple[CouponObservation, ...]:
        """Return owned copies of the coupon observations."""

    @property
    def coupon_times(self) -> tuple[datetime, ...]:
        """Return copied exact coupon observation times."""

    @staticmethod
    def standard(
        *,
        coupon_per_period: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        knock_out_level: _Real,
        coupon_barrier_level: _Real,
        knock_in_observation_clock_time: time,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        lockout_periods: SupportsIndex = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> PhoenixOption:
        """Create a Phoenix with a constant knock-out barrier and optional lockout.

        Parameters
        ----------
        coupon_per_period : float
            Finite signed coupon proportion per qualifying observation; not
            annualized.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict knock-in threshold.
        knock_out_level : float
            Positive inclusive threshold at the first eligible knock-out
            observation.
        coupon_barrier_level : float
            Nonnegative inclusive coupon threshold, including at knock-out.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        autocall_times : iterable of datetime.datetime
            Strictly increasing observation and payment times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        lockout_periods : int, optional
            Initial observations excluded from knock-out; defaults to zero and must
            leave at least one eligible observation. Coupon and knock-in
            observations apply during the lockout.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            State strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out, knocked_in means outstanding after
            knock-in, and knocked_out means settled. Current observations use
            current spot.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupon and loss
            components.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        PhoenixOption
            Daily knock-in with the initial spot as upper strike and zero as
            lower strike.

        Raises
        ------
        InvalidInputError
            If numeric terms, lockout, times or observations are invalid.
        TypeError
            If a supplied representation is invalid, including Boolean or
            fractional counts.
        OverflowError
            If a count is negative or outside the native unsigned integer range.

        Notes
        -----
        Coupons pay once per qualifying observation, including a qualifying
        knock-out, with no day accrual or memory. Knock-out and coupon barriers are
        inclusive; knock-in is strict. Observation times are payment times; no
        observation is implicitly added at expiry. Calendar compatibility is
        checked on construction; history consistency is checked during pricing.
        Past coupons are settled.
        """

    @staticmethod
    def step_down(
        *,
        coupon_per_period: _Real,
        initial_spot: _Real,
        knock_in_level: _Real,
        initial_knock_out_level: _Real,
        coupon_barrier_level: _Real,
        knock_out_level_decrement: _Real,
        knock_in_observation_clock_time: time,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        lockout_periods: SupportsIndex = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> PhoenixOption:
        """Create a Phoenix whose knock-out barrier steps down after lockout.

        Parameters
        ----------
        coupon_per_period : float
            Finite signed coupon proportion per qualifying observation; not
            annualized.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_in_level : float
            Positive strict knock-in threshold.
        initial_knock_out_level : float
            Positive inclusive threshold at the first eligible knock-out
            observation.
        coupon_barrier_level : float
            Nonnegative inclusive coupon threshold, including at knock-out.
        knock_out_level_decrement : float
            Finite nonnegative absolute decrement per eligible observation.
            The ladder starts after lockout.
        knock_in_observation_clock_time : datetime.time
            Daily knock-in observation clock on trading days.
        autocall_times : iterable of datetime.datetime
            Strictly increasing observation and payment times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        lockout_periods : int, optional
            Initial observations excluded from knock-out; defaults to zero and must
            leave at least one eligible observation. Coupon and knock-in
            observations apply during the lockout.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            State strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out, knocked_in means outstanding after
            knock-in, and knocked_out means settled. Current observations use
            current spot.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupon and loss
            components.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        PhoenixOption
            Daily knock-in with the initial spot as upper strike and zero as
            lower strike.

        Raises
        ------
        InvalidInputError
            If numeric terms, lockout, times or observations are invalid.
        TypeError
            If a supplied representation is invalid, including Boolean or
            fractional counts.
        OverflowError
            If a count is negative or outside the native unsigned integer range.

        Notes
        -----
        Coupons pay once per qualifying observation, including a qualifying
        knock-out, with no day accrual or memory. Knock-out and coupon barriers are
        inclusive; knock-in is strict. Observation times are payment times; no
        observation is implicitly added at expiry. Calendar compatibility is
        checked on construction; history consistency is checked during pricing.
        Past coupons are settled.
        """

    @staticmethod
    def fixed_coupon(
        *,
        coupon_per_period: _Real,
        initial_spot: _Real,
        expiry_knock_in_level: _Real,
        knock_out_level: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        lockout_periods: SupportsIndex = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> PhoenixOption:
        """Create a fixed coupon note with unconditional surviving coupons.

        Parameters
        ----------
        coupon_per_period : float
            Finite signed coupon proportion per qualifying observation; not
            annualized.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        expiry_knock_in_level : float
            Positive strict knock-in threshold.
        knock_out_level : float
            Positive inclusive threshold at the first eligible knock-out
            observation.
        autocall_times : iterable of datetime.datetime
            Strictly increasing observation and payment times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        lockout_periods : int, optional
            Initial observations excluded from knock-out; defaults to zero and must
            leave at least one eligible observation. Coupon and knock-in
            observations apply during the lockout.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            State strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out, knocked_in means outstanding after
            knock-in, and knocked_out means settled. Current observations use
            current spot.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupon and loss
            components.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        PhoenixOption
            Below the expiry knock-in level, an uncalled note bears the full
            decline from initial spot. Interim prices do not trigger knock-in.

        Raises
        ------
        InvalidInputError
            If numeric terms, lockout, times or observations are invalid.
        TypeError
            If a supplied representation is invalid, including Boolean or
            fractional counts.
        OverflowError
            If a count is negative or outside the native unsigned integer range.

        Notes
        -----
        Coupons pay once per qualifying observation, including a qualifying
        knock-out, with no day accrual or memory. Knock-out and coupon barriers are
        inclusive; knock-in is strict. Observation times are payment times; no
        observation is implicitly added at expiry. Calendar compatibility is
        checked on construction; history consistency is checked during pricing.
        Past coupons are settled.
        """

    @staticmethod
    def dynamic_coupon(
        *,
        coupon_per_period: _Real,
        initial_spot: _Real,
        knock_out_level: _Real,
        coupon_barrier_level: _Real,
        autocall_times: Iterable[datetime],
        effective_time: datetime,
        expiry_time: datetime,
        final_knock_out_level: _Real | None = None,
        lockout_periods: SupportsIndex = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> PhoenixOption:
        """Create a dynamic coupon note with independently assessed coupons.

        Parameters
        ----------
        coupon_per_period : float
            Finite signed coupon proportion per qualifying observation; not
            annualized.
        initial_spot : float
            Positive reference spot used to normalize downside losses.
        knock_out_level : float
            Positive inclusive threshold at the first eligible knock-out
            observation.
        coupon_barrier_level : float
            Nonnegative inclusive coupon threshold, including at knock-out.
        autocall_times : iterable of datetime.datetime
            Strictly increasing observation and payment times within life.
        effective_time : datetime.datetime
            Inclusive contract start.
        expiry_time : datetime.datetime
            Inclusive expiry time.
        final_knock_out_level : float or None, optional
            Positive knock-out threshold at expiry. Requires an observation
            at expiry when supplied. None uses the regular knock-out level.
        lockout_periods : int, optional
            Initial observations excluded from knock-out; defaults to zero and must
            leave at least one eligible observation. Coupon and knock-in
            observations apply during the lockout.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            State strictly before valuation. None is unknown; no_event means no
            prior knock-in or knock-out, knocked_in means outstanding after
            knock-in, and knocked_out means settled. Current observations use
            current spot.
        principal_redemption_ratio : float, optional
            Nonnegative normalized principal, independent of coupon and loss
            components.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional, default
            0.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate, default 0. Accrues from
            effective time to actual knock-out or expiry using Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        calendar : TradingCalendar, optional
            Explicit calendar override; omission or Ellipsis inherits an
            ObservationSchedule calendar, otherwise weekdays.

        Returns
        -------
        PhoenixOption
            An uncalled note bears the full decline from initial spot at expiry.
            The expiry-only knock-in level and upper strike equal initial spot.
            A final knock-out redeems principal even if no coupon is due.

        Raises
        ------
        InvalidInputError
            If numeric terms, lockout, times or observations are invalid.
        TypeError
            If a supplied representation is invalid, including Boolean or
            fractional counts.
        OverflowError
            If a count is negative or outside the native unsigned integer range.

        Notes
        -----
        Coupons pay once per qualifying observation, including a qualifying
        knock-out, with no day accrual or memory. Knock-out and coupon barriers are
        inclusive; knock-in is strict. Observation times are payment times; no
        observation is implicitly added at expiry. Calendar compatibility is
        checked on construction; history consistency is checked during pricing.
        Past coupons are settled.
        """

class BinarySnowballOption:
    """Snowball with knock-out coupons and no knock-in or downside loss.

    Parameters
    ----------
    maturity_coupon_rate : float
        Finite annual maturity coupon rate in decimal units.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    autocall_observations : iterable of SnowballObservation
        Nonempty, strictly ordered knock-out and coupon observations within
        life, with at most 4,194,304 records.
    barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
        Events strictly before valuation. None is unknown; no_event means no
        prior knock-in or knock-out; knocked_in means an outstanding knocked-in
        note; knocked_out means settled with no remaining value. The engine
        handles observations at valuation using current spot. Callers supply
        applicable state.
    principal_redemption_ratio : float, optional
        Nonnegative normalized principal, independent of coupons and losses.
    rebate_rate : float, optional
        Finite nonnegative flat rebate per unit of original notional, default
        0.
    annual_rebate_rate : float, optional
        Finite nonnegative annualized rebate rate, default 0. Accrues from
        effective time to actual knock-out or expiry using Actual/365 Fixed,
        including intraday time and nontrading days. Both rebates are additive
        to coupons and principal gains or losses and pay once at termination.
        A note knocked out before valuation is settled and has zero value.
    calendar : TradingCalendar
        Required owned observation calendar. Records carry no calendar; pass
        schedule.calendar when constructing from a schedule. Controls
        contractual observations independently of PricingContext.

    Raises
    ------
    InvalidInputError
        If coupons, principal, times or observations are invalid, or
        barrier_state is knocked_in; this contract has no knock-in barrier.
    """

    @property
    def knock_in_observation_schedule(self) -> None:
        """Return an owned whole-life knock-in schedule, or None without knock-in.

        Daily monitoring includes the effective instant at the contractual clock on
        open dates. Expiry-only monitoring returns just expiry. Observations for
        knock-out and coupons are supplied by the product observation lists.
        Long scans release the GIL and poll Python signals.
        """

    def replace(
        self,
        *,
        maturity_coupon_rate: _Real | EllipsisType = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"]
        | None
        | EllipsisType = ...,
        principal_redemption_ratio: _Real | EllipsisType = ...,
        rebate_rate: _Real | EllipsisType = ...,
        annual_rebate_rate: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        autocall_observations: Iterable[SnowballObservation] | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        maturity_coupon_rate : float, optional
            Finite annual maturity coupon rate in decimal units.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Strictly prior event history; None clears it to unknown.
        principal_redemption_ratio : float, optional
            Finite nonnegative principal redemption per unit of original notional.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional.
            Defaults to the instance's value.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate. Defaults to the instance's
            value. Accrues from effective time to actual knock-out or expiry using
            Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        autocall_observations : iterable of SnowballObservation, optional
            Product-specific knock-out and coupon observations, in time order.
        calendar : TradingCalendar, optional
            Owned contractual observation calendar, defaulting to the instance's
            calendar.

        Returns
        -------
        BinarySnowballOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    def with_coupon(
        self,
        first_observation_coupon: _Real,
        *,
        quote_convention: _pricing.CouponQuoteConvention,
    ) -> Self:
        """Return a note with the quoted first coupon and preserved coupon spreads.

        Parameters
        ----------
        first_observation_coupon : float
            Absolute annual first observation coupon, not an additive shift. All
            observation coupons shift equally to preserve their spreads.
        quote_convention : CouponQuoteConvention
            Whether to shift the maturity coupon or preserve it.

        Returns
        -------
        BinarySnowballOption
            New note of the same type, preserving history and other terms.

        Raises
        ------
        InvalidInputError
            If shifted coupons are non-finite or violate contractual constraints.
        """

    def __init__(
        self,
        *,
        maturity_coupon_rate: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        autocall_observations: Iterable[SnowballObservation],
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar,
    ) -> None: ...
    @property
    def autocall_observations(self) -> tuple[SnowballObservation, ...]:
        """Return owned copies of the contractual knock-out and coupon observations.

        Knock-in monitoring is available through knock_in_observation_schedule.
        """

    @property
    def autocall_times(self) -> tuple[datetime, ...]:
        """Return a copy of the contractual knock-out and coupon observation times.

        Excludes independently scheduled knock-in monitoring.
        """

    @property
    def knock_out_levels(self) -> tuple[float, ...]:
        """Return copied knock-out thresholds in observation order."""

    @property
    def knock_out_coupon_rates(self) -> tuple[float, ...]:
        """Return copied annual knock-out coupons in observation order."""

    @property
    def maturity_coupon_rate(self) -> float:
        """Return finite annual maturity coupon rate in decimal units."""

    @property
    def rebate_rate(self) -> float:
        """Return the flat rebate proportion paid once at knock-out or maturity."""

    @property
    def annual_rebate_rate(self) -> float:
        """Return the annualized rebate rate accrued from effective time to exit."""

    @property
    def principal_redemption_ratio(self) -> float:
        """Return nonnegative normalized principal, independent of coupons and losses."""

    @property
    def barrier_state(self) -> Literal["no_event", "knocked_in", "knocked_out"] | None:
        """Return strictly prior autocallable history, or None if unknown."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's monitoring calendar."""

class TernarySnowballOption:
    """Snowball with distinct intact and knocked-in maturity coupons.

    Parameters
    ----------
    maturity_coupon_rate : float
        Finite annual maturity coupon rate in decimal units.
    minimum_coupon_rate : float
        Knocked-in maturity coupon, at most the intact maturity coupon.
    knock_in_level : float
        Positive strict downside threshold.
    knock_in_observation : KnockInObservation
        Observe knock-in on every trading day or only at expiry.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    autocall_observations : iterable of SnowballObservation
        Nonempty, strictly ordered knock-out and coupon observations within
        life, with at most 4,194,304 records.
    barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
        Events strictly before valuation. None is unknown; no_event means no
        prior knock-in or knock-out; knocked_in means an outstanding knocked-in
        note; knocked_out means settled with no remaining value. The engine
        handles observations at valuation using current spot. Callers supply
        applicable state.
    principal_redemption_ratio : float, optional
        Nonnegative normalized principal, independent of coupons and losses.
    rebate_rate : float, optional
        Finite nonnegative flat rebate per unit of original notional, default
        0.
    annual_rebate_rate : float, optional
        Finite nonnegative annualized rebate rate, default 0. Accrues from
        effective time to actual knock-out or expiry using Actual/365 Fixed,
        including intraday time and nontrading days. Both rebates are additive
        to coupons and principal gains or losses and pay once at termination.
        A note knocked out before valuation is settled and has zero value.
    calendar : TradingCalendar
        Required owned observation calendar. Records carry no calendar; pass
        schedule.calendar when constructing from a schedule. Controls
        contractual observations independently of PricingContext.

    Raises
    ------
    InvalidInputError
        If coupons, principal, barriers, times or observations are invalid.
        minimum_coupon_rate must not exceed maturity_coupon_rate.
    """

    @property
    def knock_in_observation_schedule(self) -> ObservationSchedule:
        """Return an owned whole-life knock-in schedule, or None without knock-in.

        Daily monitoring includes the effective instant at the contractual clock on
        open dates. Expiry-only monitoring returns just expiry. Observations for
        knock-out and coupons are supplied by the product observation lists.
        Long scans release the GIL and poll Python signals.
        """

    def replace(
        self,
        *,
        maturity_coupon_rate: _Real | EllipsisType = ...,
        minimum_coupon_rate: _Real | EllipsisType = ...,
        knock_in_level: _Real | EllipsisType = ...,
        knock_in_observation: KnockInObservation | EllipsisType = ...,
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"]
        | None
        | EllipsisType = ...,
        principal_redemption_ratio: _Real | EllipsisType = ...,
        rebate_rate: _Real | EllipsisType = ...,
        annual_rebate_rate: _Real | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        autocall_observations: Iterable[SnowballObservation] | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        maturity_coupon_rate, minimum_coupon_rate, knock_in_level : float, optional
            Annual maturity and minimum coupons, and the strict downside barrier.
        knock_in_observation : KnockInObservation, optional
            Daily or expiry-only knock-in monitoring rule.
        barrier_state : {'no_event', 'knocked_in', 'knocked_out'} or None, optional
            Strictly prior event history; None clears it to unknown.
        principal_redemption_ratio : float, optional
            Finite nonnegative principal redemption per unit of original notional.
        rebate_rate : float, optional
            Finite nonnegative flat rebate per unit of original notional.
            Defaults to the instance's value.
        annual_rebate_rate : float, optional
            Finite nonnegative annualized rebate rate. Defaults to the instance's
            value. Accrues from effective time to actual knock-out or expiry using
            Actual/365 Fixed,
            including intraday time and nontrading days. Both rebates are additive
            to coupons and principal gains or losses and pay once at termination.
            A note knocked out before valuation is settled and has zero value.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        autocall_observations : iterable of SnowballObservation, optional
            Product-specific knock-out and coupon observations, in time order.
        calendar : TradingCalendar, optional
            Owned contractual observation calendar, defaulting to the instance's
            calendar.

        Returns
        -------
        TernarySnowballOption
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.
        """

    def with_coupon(
        self,
        first_observation_coupon: _Real,
        *,
        quote_convention: _pricing.CouponQuoteConvention,
    ) -> Self:
        """Return a note with the quoted first coupon and preserved coupon spreads.

        Parameters
        ----------
        first_observation_coupon : float
            Absolute annual first observation coupon, not an additive shift. All
            observation coupons shift equally to preserve their spreads.
        quote_convention : CouponQuoteConvention
            Whether to shift the maturity coupon or preserve it.

        Returns
        -------
        TernarySnowballOption
            New note of the same type, preserving history and other terms.

        Raises
        ------
        InvalidInputError
            If shifted coupons are non-finite or violate contractual constraints.
        """

    def __init__(
        self,
        *,
        maturity_coupon_rate: _Real,
        minimum_coupon_rate: _Real,
        knock_in_level: _Real,
        knock_in_observation: KnockInObservation,
        effective_time: datetime,
        expiry_time: datetime,
        autocall_observations: Iterable[SnowballObservation],
        barrier_state: Literal["no_event", "knocked_in", "knocked_out"] | None = None,
        principal_redemption_ratio: _Real = ...,
        rebate_rate: _Real = ...,
        annual_rebate_rate: _Real = ...,
        calendar: TradingCalendar,
    ) -> None: ...
    @property
    def autocall_observations(self) -> tuple[SnowballObservation, ...]:
        """Return owned copies of the contractual knock-out and coupon observations.

        Knock-in monitoring is available through knock_in_observation_schedule.
        """

    @property
    def autocall_times(self) -> tuple[datetime, ...]:
        """Return a copy of the contractual knock-out and coupon observation times.

        Excludes independently scheduled knock-in monitoring.
        """

    @property
    def knock_out_levels(self) -> tuple[float, ...]:
        """Return copied knock-out thresholds in observation order."""

    @property
    def knock_out_coupon_rates(self) -> tuple[float, ...]:
        """Return copied annual knock-out coupons in observation order."""

    @property
    def maturity_coupon_rate(self) -> float:
        """Return finite annual maturity coupon rate in decimal units."""

    @property
    def knock_in_level(self) -> float:
        """Return positive strict downside threshold."""

    @property
    def minimum_coupon_rate(self) -> float:
        """Return the annual knocked-in maturity coupon."""

    @property
    def rebate_rate(self) -> float:
        """Return the flat rebate proportion paid once at knock-out or maturity."""

    @property
    def annual_rebate_rate(self) -> float:
        """Return the annualized rebate rate accrued from effective time to exit."""

    @property
    def principal_redemption_ratio(self) -> float:
        """Return nonnegative normalized principal, independent of coupons and losses."""

    @property
    def knock_in_observation(self) -> KnockInObservation:
        """Return an owned knock-in observation rule."""

    @property
    def barrier_state(self) -> Literal["no_event", "knocked_in", "knocked_out"] | None:
        """Return strictly prior autocallable history, or None if unknown."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's monitoring calendar."""

class Accumulator:
    """Daily purchases or sales settled at scheduled knock-out or expiry.

    Parameters
    ----------
    strike : float
        Positive finite purchase or sale strike.
    knock_out_level : float
        Positive inclusive knock-out threshold.
    daily_quantity : float
        Nonnegative finite quantity bought or sold on each trading timestamp.
    acceleration_factor : float
        Nonnegative multiplier below strike for calls or above strike for puts.
    effective_time : datetime.datetime
        Inclusive contract start.
    expiry_time : datetime.datetime
        Inclusive expiry time.
    observation_clock_time : datetime.time
        Required daily observation time, without timezone information.
    accumulated_quantity : float or None, optional
        Outstanding quantity strictly before valuation. None means unknown;
        zero means no units. Explicit history is required after any prior
        accumulation or knock-out observation. Pricing rejects positive
        quantity before a strictly prior accumulation unless already settled.
    option_type : {'call', 'put'}, optional
        Call accumulates purchases (the default); put accumulates sales.
    knock_out_observation_schedule : ObservationSchedule or iterable, optional
        Accepts a schedule or iterable of datetime.datetime values.
        Strictly increasing, unique times within the inclusive contract life.
        None follows the daily accumulation schedule. An empty schedule
        disables early knock-out. Times need not include either contract
        endpoint.
    knock_out_settled : bool or None, optional
        Prior knock-out settlement history: None (default) is unknown, False
        means active, and True means settled. Required after a strictly prior
        knock-out observation. True requires a strictly prior knock-out; stored
        quantity is ignored and remaining value is zero.
    calendar : TradingCalendar, optional
        Explicit override. Omission or Ellipsis inherits a supplied
        ObservationSchedule calendar. Otherwise, construction defaults to
        weekdays and replacement defaults to the instance's calendar.

    Raises
    ------
    InvalidInputError
        If strike or knock-out level is invalid, quantities are negative or
        non-finite, expiry precedes effective_time, or explicit times are
        invalid. Trading-timestamp compatibility is checked against the
        calendar on construction.

    Notes
    -----
    Daily accumulations occur at observation_clock_time on trading dates.
    Explicit knock-out observations occur independently at their supplied
    times. On a knock-out observation timestamp, calls knock out at or above
    the barrier and puts at or below it. Knock-out precedes accumulation and
    adds no units. Other trading times accumulate even beyond the barrier. At
    strike, the base quantity applies. Expiry settles after its event, whether
    or not it is a knock-out timestamp. Calls pay quantity * (settlement spot -
    strike); puts pay its negative. Intraday history includes that day's
    earlier accumulation. Record settled contracts with knock_out_settled=True.
    Long schedule validations release the GIL and poll Python signals.
    """

    @property
    def accumulation_schedule(self) -> ObservationSchedule:
        """Return an owned schedule of daily accumulation opportunities.

        Includes the effective instant when it matches the contract clock and
        calendar; expiry adds no observation. Coincident knock-out can prevent
        accumulation. Long scans release the GIL and poll Python signals.
        """

    @property
    def knock_out_observation_schedule(self) -> ObservationSchedule | None:
        """Return the explicit knock-out schedule, or None for the daily rule.

        An empty schedule disables early knock-out. Use accumulation_schedule
        for the dates used by the daily rule.
        """

    @property
    def observation_clock_time(self) -> time:
        """Return the explicitly specified daily observation clock time."""

    def replace(
        self,
        *,
        option_type: Literal["call", "put"] | EllipsisType = ...,
        strike: _Real | EllipsisType = ...,
        knock_out_level: _Real | EllipsisType = ...,
        daily_quantity: _Real | EllipsisType = ...,
        acceleration_factor: _Real | EllipsisType = ...,
        accumulated_quantity: _Real | None | EllipsisType = ...,
        effective_time: datetime | EllipsisType = ...,
        expiry_time: datetime | EllipsisType = ...,
        observation_clock_time: time | EllipsisType = ...,
        knock_out_observation_schedule: ObservationSchedule
        | Iterable[datetime]
        | None
        | EllipsisType = ...,
        knock_out_settled: bool | None | EllipsisType = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> Self:
        """Return a validated replacement.

        Omitted fields and fields set to Ellipsis default to the instance's values.

        Parameters
        ----------
        option_type : {'call', 'put'}, optional
            Call or put payoff direction.
        strike, knock_out_level, daily_quantity : float, optional
            Strike, inclusive knock-out threshold, and daily purchase or sale
            quantity.
        acceleration_factor : float, optional
            Nonnegative quantity multiplier below strike for calls or above strike
            for puts.
        accumulated_quantity : float or None, optional
            Quantity strictly before valuation; None clears to unknown.
        effective_time, expiry_time : datetime.datetime, optional
            Inclusive contract start and expiry timestamps.
        observation_clock_time : datetime.time, optional
            Daily observation clock, without timezone information.
        knock_out_observation_schedule : ObservationSchedule or iterable, optional
            Accepts a schedule or iterable of datetime.datetime values.
            Explicit knock-out schedule. None restores the daily rule and an empty
            schedule disables early knock-out.
        knock_out_settled : bool or None, optional
            Records a settled knock-out strictly before valuation; None clears to
            unknown.
        calendar : TradingCalendar, optional
            Explicit override. Omission or Ellipsis inherits a supplied
            ObservationSchedule calendar. Otherwise, construction defaults to
            weekdays and replacement defaults to the instance's calendar.

        Returns
        -------
        Accumulator
            Validated copy of the same class.

        Raises
        ------
        KiyosiError
            If the resulting contract fails core validation.
        TypeError
            If a representation or field name is invalid.

        Notes
        -----
        Long schedule validations release the GIL and poll Python signals.
        """

    def __init__(
        self,
        *,
        strike: _Real,
        knock_out_level: _Real,
        daily_quantity: _Real,
        acceleration_factor: _Real,
        effective_time: datetime,
        expiry_time: datetime,
        observation_clock_time: time,
        accumulated_quantity: _Real | None = None,
        option_type: Literal["call", "put"] = ...,
        knock_out_observation_schedule: ObservationSchedule
        | Iterable[datetime]
        | None = None,
        knock_out_settled: bool | None = ...,
        calendar: TradingCalendar | EllipsisType = ...,
    ) -> None: ...
    @property
    def option_type(self) -> Literal["call", "put"]:
        """Return call for purchases or put for sales."""

    @property
    def strike(self) -> float:
        """Return the purchase or sale strike in underlying price units."""

    @property
    def knock_out_level(self) -> float:
        """Return positive inclusive knock-out threshold."""

    @property
    def daily_quantity(self) -> float:
        """Return the nonnegative base quantity per trading timestamp."""

    @property
    def acceleration_factor(self) -> float:
        """Return the quantity multiplier below strike for calls or above it for puts."""

    @property
    def accumulated_quantity(self) -> float | None:
        """Return caller-asserted outstanding quantity strictly before valuation."""

    @property
    def knock_out_settled(self) -> bool | None:
        """Return prior knock-out settlement history, or None if unknown."""

    @property
    def effective_time(self) -> datetime:
        """Return inclusive first contract timestamp."""

    @property
    def expiry_time(self) -> datetime:
        """Return inclusive expiry time."""

    def __eq__(self, other: object) -> bool: ...
    @property
    def calendar(self) -> TradingCalendar:
        """Return an owned copy of the contract's observation calendar."""

class QuadratureAccumulatorEngine(_PricingMethods[Accumulator]):
    """Flat-rate quadrature pricing.

    Parameters
    ----------
    asset_step_count : int, optional
        Base number of spatial intervals, at least 4; defaults to 512. Event
        boundaries may add intervals; Simpson panels round up to even.
    integration_standard_deviations : float, optional
        Positive finite integration extent in standard deviations; defaults to
        8.

    Raises
    ------
    InvalidInputError
        If asset_step_count is below 4 or integration_standard_deviations is
        nonpositive or non-finite.
        Gaussian grid pricing also raises this if the estimated grid or
        transition workspace exceeds 256 MiB, or rollback exceeds one
        billion node and cell visits.
        Simpson integration, when used, rejects more than 250 million panels
        across all sections.

    See Also
    --------
    Accumulator : Supported contract.
    """

    def __eq__(self, other: object) -> bool: ...
    def __init__(
        self,
        *,
        asset_step_count: SupportsIndex = ...,
        integration_standard_deviations: _Real = ...,
    ) -> None: ...
    def replace(
        self,
        *,
        asset_step_count: SupportsIndex | EllipsisType = ...,
        integration_standard_deviations: _Real | EllipsisType = ...,
    ) -> Self:
        """Return a validated copy with replacement fields.

        Omitted fields and fields set to ``Ellipsis`` use the instance's
        values. ``None`` clears nullable fields. The class documentation
        describes the accepted type and meaning of each field.

        Parameters
        ----------
        asset_step_count : object, optional
            Replacement field.
        integration_standard_deviations : object, optional
            Replacement field.

        Returns
        -------
        object
            Validated instance of the same class.

        Raises
        ------
        InvalidInputError
            If fields fail constructor validation.
        TypeError
            If a field name or representation is invalid.
        """

    @property
    def asset_step_count(self) -> int:
        """Return the configured number of spatial intervals."""

    @property
    def integration_standard_deviations(self) -> float:
        """Return the integration extent in standard deviations."""

class FiniteDifferenceSolution:
    """Fixed-time solution for repeated spot queries without rollback.

    Notes
    -----
    Created by a finite-difference engine's ``solve`` method. The contract,
    model, valuation time and supplied history are fixed. Current observations
    use each query's spot. Queries may cross current knock-in, knock-out,
    coupon and settlement conditions. Source objects can be released or
    replaced. Shared instances permit concurrent reads; long queries release
    the GIL and support cancellation without partial results. The object is
    immutable and cannot be constructed directly. Mesh and truncation accuracy
    require convergence checks; there is no automatic error estimate or
    refinement.
    """

    def __eq__(self, other: object) -> bool: ...
    def __new__(cls, _token: Never, /) -> Self: ...
    @property
    def spot_range(self) -> tuple[float, float]:
        """Return the owned closed spot query interval."""

    @property
    def valuation_time(self) -> datetime:
        """Return the fixed valuation time."""

    @property
    def supported(self) -> tuple[Greek, ...]:
        """Return potential Greek capabilities; query statuses describe availability."""

    def price(self, spot_price: _Real) -> float:
        """Evaluate the saved solution at one spot.

        Parameters
        ----------
        spot_price : float
            Finite positive spot inside the closed query interval.

        Returns
        -------
        float
            Price with current observations applied to this spot.

        Raises
        ------
        InvalidInputError
            If the spot is invalid or outside the interval.
        ComputationFailureError
            If numerical values or financial price checks fail.
        TypeError
            If the numeric representation is invalid, including a bool.
        """

    def price_many(self, spot_prices: Iterable[_Real]) -> tuple[float, ...]:
        """Evaluate saved prices in input order, preserving duplicates.

        Parameters
        ----------
        spot_prices : iterable of float
            Spots inside the closed interval. Empty input is valid.

        Returns
        -------
        tuple of float
            Owned prices, or an empty tuple for empty input.

        Raises
        ------
        InvalidInputError
            If the batch exceeds 262,144 spots or 100 million estimated
            observation visits, calendar visits, or integration evaluations.
        KiyosiError
            If any spot or price is invalid; no partial batch is returned.
        TypeError
            If the iterable or an element has an invalid representation.

        Notes
        -----
        Iterator exceptions propagate; consuming an iterator is not rolled back.
        Long core work releases the GIL and polls Python signals.
        """

    def price_with_greeks(
        self,
        spot_price: _Real,
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
    ) -> PricingResult:
        """Evaluate saved price and requested spot Greeks.

        Parameters
        ----------
        spot_price : float
            Finite positive spot inside the closed interval.
        greeks : str or iterable of str
            A Greek name, "all", or names; empty input requests price only.
        spot_shift : float, None or Ellipsis, optional
            Positive absolute spot shift, or the Rust-defined automatic default.
            Omission, None and Ellipsis select automatic shifts.

        Returns
        -------
        PricingResult
            Price and requested sensitivities with their availability statuses.

        Raises
        ------
        KiyosiError
            If spot, shift, or financial/numerical validation fails.
        TypeError, ValueError
            If representations or Greek names are invalid.

        Notes
        -----
        BSM supports delta/gamma/speed, local volatility delta/gamma, and Heston
        no Greeks. Other requests are unsupported. Financial discontinuities
        are undefined; required samples outside the interval have status
        "stencil_unavailable". No query extends the domain or repeats rollback.
        """

    def price_many_with_greeks(
        self,
        spot_prices: Iterable[_Real],
        greeks: Greek | Literal["all"] | Iterable[Greek],
        *,
        spot_shift: _Real | None | EllipsisType = ...,
    ) -> tuple[PricingResult, ...]:
        """Evaluate saved prices and requested Greeks in input order.

        Parameters
        ----------
        spot_prices : iterable of float
            Spots inside the closed interval; duplicates and empty input are valid.
        greeks : str or iterable of str
            Shared request, using price_with_greeks conventions.
        spot_shift : float, None or Ellipsis, optional
            Positive spot shift or the Rust-defined automatic default.

        Returns
        -------
        tuple of PricingResult
            Per-spot prices, sensitivities and statuses.

        Raises
        ------
        InvalidInputError
            If the batch exceeds 262,144 spots or 100 million estimated
            observation visits, calendar visits, or integration evaluations.
        KiyosiError
            If any input or query fails, without a partial batch.
        TypeError, ValueError
            If representations or Greek names are invalid.

        Notes
        -----
        Controls are validated even for an empty batch. Iterator exceptions
        propagate. Long core work releases the GIL and polls Python signals.
        """
