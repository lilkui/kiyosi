r"""Generate SSE weekday closures from XSHG history and holiday rules.

Examples
--------
Regenerate the table with the optional lunar-calendar dependency::

    uv run --no-project --with lunar-python==1.4.9 python \
        tools/generate_sse_calendar.py --write
"""

import argparse
import ast
import datetime as dt
import re
import urllib.request
from pathlib import Path

if __package__:
    from ._atomic_write import write_text_atomically as replace_table
else:
    from _atomic_write import write_text_atomically as replace_table

LAST_YEAR = 2099
ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "crates/kiyosi/src/time/sse_holidays.rs"
SOURCE = (
    "https://raw.githubusercontent.com/gerrymanoim/exchange_calendars/HEAD/"
    "exchange_calendars/exchange_calendar_xshg.py"
)


def dates(start, count):
    return {start + dt.timedelta(days=offset) for offset in range(count)}


def long_weekend(holiday):
    """Approximate the usual three-day break, or a lone Wednesday closure.

    Parameters
    ----------
    holiday : datetime.date
        Nominal holiday date.

    Returns
    -------
    set of datetime.date
        Three-day holiday block, or only the holiday for a Wednesday.
    """
    weekday = holiday.weekday()
    if weekday == 2:
        return {holiday}
    start = holiday - dt.timedelta(
        days=2 if weekday in (0, 1) else 1 if weekday == 6 else 0
    )
    return dates(start, 3)


def labor_break(year):
    may_day = dt.date(year, 5, 1)
    starts = (may_day + dt.timedelta(days=offset) for offset in range(-3, 1))
    return max(
        (dates(start, 5) for start in starts),
        key=lambda block: (sum(day.weekday() >= 5 for day in block), min(block)),
    )


def forecast(year):
    try:
        from lunar_python import Lunar, Solar
    except ImportError as error:
        raise RuntimeError(
            "install lunar-python==1.4.9 to regenerate the SSE table"
        ) from error

    spring = dt.date.fromisoformat(Lunar.fromYmd(year, 1, 1).getSolar().toYmd())
    dragon = dt.date.fromisoformat(Lunar.fromYmd(year, 5, 5).getSolar().toYmd())
    mid_autumn = dt.date.fromisoformat(Lunar.fromYmd(year, 8, 15).getSolar().toYmd())
    qingming = dt.date.fromisoformat(
        Solar.fromYmd(year, 4, 4).getLunar().getJieQiTable()["清明"].toYmd()
    )

    # shortcut: forecasts omit ad-hoc closures; regenerate as XSHG records more years.
    closed = dates(spring - dt.timedelta(days=1), 8)
    closed.update(dates(dt.date(year, 10, 1), 7))
    if dt.date(year, 10, 1) <= mid_autumn <= dt.date(year, 10, 7):
        closed.add(dt.date(year, 10, 8))
    closed.update(labor_break(year))
    for holiday in (dt.date(year, 1, 1), qingming, dragon, mid_autumn):
        closed.update(long_weekend(holiday))
    return closed


def recorded_holidays():
    with urllib.request.urlopen(SOURCE, timeout=30) as response:
        source = response.read().decode("utf-8")
    match = re.search(
        r"precomputed_shanghai_holidays\s*=\s*pd\.to_datetime\(\s*(\[.*?\])\s*\)",
        source,
        re.DOTALL,
    )
    if match is None:
        raise ValueError("XSHG holiday list not found in upstream source")
    recorded = [dt.date.fromisoformat(value) for value in ast.literal_eval(match[1])]
    if not recorded or recorded != sorted(set(recorded)) or recorded[0].year != 1991:
        raise ValueError(
            "XSHG holiday list is empty, unsorted, or changed its starting year"
        )
    years = {day.year for day in recorded}
    for year in range(recorded[0].year, recorded[-1].year):
        if year not in years:
            raise ValueError(f"XSHG holiday list is missing {year}")
    last_year = recorded[-1].year
    first_check = last_year
    if TARGET.exists():
        table = TARGET.read_text(encoding="utf-8")
        boundary = re.search(r"// Recorded through (\d{4})\.", table)
        if boundary is None:
            raise ValueError("SSE table is missing its recorded history boundary")
        first_check = min(last_year, int(boundary[1]) + 1)
        history = {
            day for day in re.findall(r"\b\d{8}\b", table) if day[:4] <= boundary[1]
        }
        removed = history.difference(day.strftime("%Y%m%d") for day in recorded)
        if removed:
            raise ValueError(f"XSHG holiday list omits recorded closure {min(removed)}")
    # Require weekday closures in winter and spring before replacing a full forecast.
    closures = set(recorded)
    for year in range(first_check, last_year + 1):
        october = dates(dt.date(year, 10, 1), 7)
        months = {
            day.month for day in recorded if day.year == year and day.weekday() < 5
        }
        if (
            months.isdisjoint({1, 2})
            or months.isdisjoint({4, 5, 6})
            or any(day.weekday() < 5 and day not in closures for day in october)
        ):
            raise ValueError(f"XSHG holiday list is incomplete for {year}")
    return recorded


def holidays(recorded):
    closed = {day for day in recorded if day.year <= LAST_YEAR}
    first_forecast_year = recorded[-1].year + 1
    for year in range(first_forecast_year, LAST_YEAR + 1):
        closed.update(day for day in forecast(year) if day.year >= first_forecast_year)
    return [int(day.strftime("%Y%m%d")) for day in sorted(closed) if day.weekday() < 5]


def render(values, recorded_through):
    lines = [
        "// Generated by tools/generate_sse_calendar.py from recorded and forecast closures.",
        f"// Recorded through {recorded_through}.",
        "&[",
    ]
    for offset in range(0, len(values), 12):
        lines.append("    " + ", ".join(map(str, values[offset : offset + 12])) + ",")
    return "\n".join((*lines, "]", ""))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    arguments = parser.parse_args()
    recorded = recorded_holidays()
    generated = render(holidays(recorded), recorded[-1].year)
    if arguments.check:
        if TARGET.read_text(encoding="utf-8") != generated:
            raise SystemExit("SSE holiday table differs from XSHG history and forecast")
        print("SSE holiday table matches XSHG history and forecast")
    elif arguments.write:
        replace_table(TARGET, generated)
    else:
        print(generated)
