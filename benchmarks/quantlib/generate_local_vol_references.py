"""Offline QuantLib 1.44 local-volatility references and independent refinements."""

import argparse
import copy
import os
import shlex
from pathlib import Path

import run

HERE = Path(__file__).resolve().parent


def read_if_present(path):
    try:
        return path.read_bytes()
    except FileNotFoundError:
        return None


def main():
    """Refine time, space, and automatic-mesher domain choices separately."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--case",
        action="append",
        help="regenerate selected IDs, preserving other evidence",
    )
    args = parser.parse_args()
    executable = HERE / "build/local_vol_reference"
    with run.lock_reference_probe(executable, "local-volatility", on_busy=parser.error):
        manifest = HERE / "cases/fd_local_vol.json"
        destination = HERE / "references/fd_local_vol.json"
        manifest_contents = manifest.read_bytes()
        previous = read_if_present(destination)
        cases = run.load_entries(manifest, contents=manifest_contents)
        if args.case and set(args.case) - cases.keys():
            parser.error("unknown reference case")
        rows = {}
        if args.case and previous is not None:
            rows = run.load_entries(destination, contents=previous)
        rows.update(generate(cases, args.case, executable))

        def check_inputs():
            for path, original in (
                (manifest, manifest_contents),
                (destination, previous),
            ):
                if read_if_present(path) != original:
                    raise RuntimeError(
                        f"local-volatility reference input changed: {path}"
                    )

        run.write_report(
            destination,
            {
                "schema_version": 1,
                "cases": [rows[key] for key in cases if key in rows],
            },
            before_publish=check_inputs,
        )


def generate(cases, selected, executable):
    config = shlex.split(os.environ.get("QUANTLIB_CONFIG", "quantlib-config"))
    version = run.command([*config, "--version"])
    if version != "1.44":
        raise RuntimeError(f"QuantLib 1.44 required; quantlib-config reports {version}")
    compile_command = [
        "c++",
        "-std=c++17",
        "-O3",
        "-DNDEBUG",
        *shlex.split(run.command([*config, "--cflags"])),
        str(HERE / "calibration/local_vol_reference.cpp"),
        "-o",
        str(executable),
        *shlex.split(run.command([*config, "--libs"])),
    ]
    run.command(compile_command)
    rows = {}
    for case in cases.values():
        if selected and case["id"] not in selected:
            continue
        # Discontinuous asset payouts need finer reference space grids.
        asset_digital = case["id"] == "fd-local-vol-asset-digital-put"
        asset_binary = case["id"] == "fd-local-vol-terminal-up-in-asset"
        space = 25600 if asset_digital or asset_binary else 3200
        time = 800 if asset_digital or asset_binary else 3200
        values = {}
        for name, changes in {
            "time_coarse": {"time": time, "space": space},
            "time_middle": {"time": 2 * time, "space": space},
            "time_fine": {"time": 4 * time, "space": space},
            "space_refined": {"time": 4 * time, "space": 2 * space},
            "mesher_040": {"time": 4 * time, "space": 2 * space, "mesher_vol": 0.4},
            "mesher_060": {"time": 4 * time, "space": 2 * space, "mesher_vol": 0.6},
        }.items():
            probe = copy.deepcopy(case)
            probe["profiles"]["quantlib"].update(changes)
            if asset_binary:
                # Fully implicit reference avoids underdamped terminal-jump modes.
                probe["profiles"]["quantlib"].update(scheme="implicit_euler", damping=0)
            values[name] = {
                "price": run.native(executable, probe, "quantlib", 1)["price"],
                "profile": probe["profiles"]["quantlib"],
            }
            print(case["id"], name, values[name]["price"], flush=True)
        p = {key: value["price"] for key, value in values.items()}
        extrap_coarse = 2 * p["time_middle"] - p["time_coarse"]
        extrap_fine = 2 * p["time_fine"] - p["time_middle"]
        shifts = {
            "time_extrapolation": abs(extrap_fine - extrap_coarse),
            "space": abs(p["space_refined"] - p["time_fine"]),
            "domain": max(
                abs(p[key] - p["space_refined"]) for key in ("mesher_040", "mesher_060")
            ),
        }
        uncertainty = 2 * sum(shifts.values()) + 1e-10
        limit = case["error_budget"] * 0.1
        if not uncertainty <= limit:
            raise ValueError(
                f"{case['id']}: reference uncertainty {uncertainty} exceeds {limit}: {shifts}"
            )
        row = {
            "id": case["id"],
            "value": extrap_fine + p["space_refined"] - p["time_fine"],
            "uncertainty": uncertainty,
            "provenance": {
                "inputs": case["inputs"],
                "method": "QuantLib 1.44 external supplied local volatility; first-order time extrapolation plus independently refined space correction",
                "source": "generate_local_vol_references.py; calibration/local_vol_reference.cpp",
                "quantlib_version": "1.44",
                "compile_command": compile_command,
                "uncertainty_method": "twice sum of consecutive time-extrapolate, spatial refinement and mesh-domain sensitivity differences; empirical discretization estimate",
                "domain": "public native automatic mesh; vary mesher-only Black volatility .4/.5/.6 independently of local model",
                "evidence": values,
                "observed_shifts": shifts,
            },
        }
        rows[case["id"]] = row
    return rows


if __name__ == "__main__":
    main()
