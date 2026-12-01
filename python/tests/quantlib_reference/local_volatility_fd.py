"""QuantLib finite-difference oracle for the fixed local-volatility skew."""

import QuantLib as ql


def reference(
    kind,
    direction,
    time,
    space,
    spot=100,
    dividend=0.02,
    mesher_vol=0.5,
    *,
    rate_factors=None,
    include_surface=False,
):
    """Price the fixed local-volatility surface with QuantLib.

    Parameters
    ----------
    kind : str
        Contract family recognized by the reference.
    direction : {'call', 'put'}
        Payoff direction.
    time, space : int
        Time and spatial step counts.
    spot : float, optional
        Valuation spot.
    dividend : float, optional
        Annual continuously compounded dividend yield.
    mesher_vol : float, optional
        Black volatility used only to size the independent mesh.
    rate_factors : tuple, optional
        Risk-free and dividend discount factor pairs at day 180 and expiry.

    include_surface : bool, optional
        Append the QuantLib local-volatility surface to the result.

    Returns
    -------
    tuple
        Independent price, delta and gamma, followed by the surface if
        requested.
    """
    start, end = ql.Date(1, 1, 2025), ql.Date(1, 1, 2026)
    ql.Settings.instance().evaluationDate = start
    dc = ql.Actual365Fixed()
    matrix = ql.Matrix(2, 2)
    matrix[0][0], matrix[1][0] = 0.3, 0.15
    matrix[0][1], matrix[1][1] = 0.35, 0.2
    local = ql.FixedLocalVolSurface(start, [0.0, 1.0], [80.0, 120.0], matrix, dc)
    if rate_factors is None:
        risk_curve = ql.FlatForward(start, 0.05, dc)
        dividend_curve = ql.FlatForward(start, dividend, dc)
    else:
        risk, dividends = rate_factors
        dates = [start, start + 180, end]
        risk_curve = ql.DiscountCurve(dates, [1, *risk], dc)
        dividend_curve = ql.DiscountCurve(dates, [1, *dividends], dc)
    process = ql.GeneralizedBlackScholesProcess(
        ql.QuoteHandle(ql.SimpleQuote(spot)),
        ql.YieldTermStructureHandle(dividend_curve),
        ql.YieldTermStructureHandle(risk_curve),
        ql.BlackVolTermStructureHandle(
            ql.BlackConstantVol(start, ql.NullCalendar(), mesher_vol, dc)
        ),
        ql.LocalVolTermStructureHandle(local),
    )
    option_type = ql.Option.Call if direction == "call" else ql.Option.Put
    payoff = (
        ql.CashOrNothingPayoff(option_type, 100, 10)
        if kind in ("cash", "binary")
        else ql.AssetOrNothingPayoff(option_type, 100)
        if kind in ("asset", "asset_barrier")
        else ql.PlainVanillaPayoff(option_type, 100)
    )
    if kind in ("binary", "asset_barrier"):
        contract = ql.BarrierOption(
            ql.Barrier.UpOut if direction == "call" else ql.Barrier.DownOut,
            120 if direction == "call" else 80,
            0,
            payoff,
            ql.EuropeanExercise(end),
        )
        factory = ql.FdBlackScholesBarrierEngine
    else:
        contract = ql.VanillaOption(
            payoff,
            ql.AmericanExercise(start, end)
            if kind == "american"
            else ql.EuropeanExercise(end),
        )
        factory = ql.FdBlackScholesVanillaEngine
    contract.setPricingEngine(
        factory(process, time, space, 2, ql.FdmSchemeDesc.CrankNicolson(), True)
    )
    result = (contract.NPV(), contract.delta(), contract.gamma())
    return (*result, local) if include_surface else result
