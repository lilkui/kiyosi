"""Record LSM pricing-path, exercise-grid and calibration-path refinements."""

import copy
import json
import statistics
import time

from calibrate_numerical import NUMERICAL_REFERENCE, load_american_evidence
from run import (
    HERE,
    accuracy,
    command,
    executable_fingerprints,
    load_calibration_inputs,
    match_build_evidence,
    native,
    prebuilt_rust_executable,
    read_build_evidence,
    seed_ensemble,
    validate_reference,
    write_calibration_report,
)


def main():
    started = time.monotonic()
    output = HERE / "references/american_monte_carlo.json"
    cases, references, snapshots = load_calibration_inputs(
        HERE, "american_monte_carlo", output
    )
    baseline_id, parallel_id = "mc-american-put", "mc-american-put-8-workers"
    if cases.keys() != {baseline_id, parallel_id} or not (
        {baseline_id} <= references.keys() <= cases.keys()
    ):
        raise ValueError("case IDs differ from the fixed American Monte Carlo calibration")
    numerical_reference = HERE / NUMERICAL_REFERENCE
    snapshots[numerical_reference] = numerical_reference.read_bytes()
    case = cases[baseline_id]
    parallel_case = cases[parallel_id]
    reference = references[case["id"]]
    american = load_american_evidence(
        HERE, case, contents=snapshots[numerical_reference]
    )
    reference["value"] = american["quantlib_first_order_time_extrapolation"]
    reference["provenance"]["inputs"] = case["inputs"]
    reference["provenance"]["source"] = NUMERICAL_REFERENCE
    reference["provenance"]["evidence"] = american
    validate_reference(case, reference)
    validate_reference(parallel_case, reference)
    quantlib = HERE / "build/quantlib_bench"
    evidence = read_build_evidence(quantlib)
    executables = {
        "kiyosi": prebuilt_rust_executable(evidence, quantlib_executable=quantlib),
        "quantlib": quantlib,
    }
    fingerprints = executable_fingerprints(executables)
    document = {
        "protocol": "methodology.md#american-least-squares-monte-carlo; limits and seeds declared before outputs",
        "build_evidence": match_build_evidence(evidence, fingerprints),
        "libraries": {
            backend: json.loads(command([str(binary), "--info"]))
            for backend, binary in executables.items()
        },
        "error_budget": case["error_budget"],
        "mc_validation": case["mc_validation"],
        "experiments": [],
        "development_timing": "Potentially contended by concurrent calibration; final suite measures quiet timing",
    }
    for backend, executable in executables.items():
        profiles = [
            ("baseline", case, {}),
            ("baseline", parallel_case, {}),
            ("pricing_paths", case, {"path_count": 131072, "step_count": 50}),
            ("coarser_exercise", case, {"path_count": 131072, "step_count": 25}),
            ("finer_exercise", case, {"path_count": 131072, "step_count": 100}),
        ]
        if backend == "quantlib":
            profiles.append(
                (
                    "calibration_paths",
                    case,
                    {
                        "path_count": 131072,
                        "step_count": 50,
                        "calibration_path_count": 65536,
                    },
                )
            )
        baseline = None
        for dimension, scenario, refinement in profiles:
            experiment = copy.deepcopy(scenario)
            experiment["profiles"][backend].update(refinement)
            ensemble = seed_ensemble(experiment, reference, executable, backend)
            timing = native(executable, experiment, backend, 1)
            row = {
                "case_id": experiment["id"],
                "backend": backend,
                "dimension": dimension,
                "profile": experiment["profiles"][backend],
                "seed_ensemble": ensemble,
                "timing_seed_accuracy": accuracy(
                    timing["price"], reference, experiment["error_budget"]
                ),
            }
            if dimension == "baseline":
                if not ensemble["passed"]:
                    raise RuntimeError(
                        f"selected {experiment['id']}/{backend} profile failed the seed ensemble"
                    )
                if not row["timing_seed_accuracy"]["passed"]:
                    raise RuntimeError(
                        f"selected {experiment['id']}/{backend} profile failed the timing seed"
                    )
            if dimension == "pricing_paths":
                baseline = ensemble
            if baseline is not None and dimension != "pricing_paths":
                deltas = [
                    fine["price"] - coarse["price"]
                    for fine, coarse in zip(
                        ensemble["samples"], baseline["samples"], strict=True
                    )
                ]
                row["difference_from_pricing_paths"] = {
                    "mean": statistics.mean(deltas),
                    "mean_standard_error": statistics.stdev(deltas)
                    / len(deltas) ** 0.5,
                    "maximum_absolute": max(map(abs, deltas)),
                }
            document["experiments"].append(row)
            print(
                experiment["id"],
                backend,
                dimension,
                "RMSE",
                ensemble["rmse"],
                "bias",
                ensemble["signed_bias"],
                "SD",
                ensemble["sample_stddev"],
                "max",
                ensemble["max_absolute_error"],
                "pass",
                ensemble["passed"],
                flush=True,
            )

    document["wall_seconds"] = time.monotonic() - started
    document["selected_profiles"] = case["profiles"]
    document["selection_rule"] = "Configured profiles pass both accuracy gates."
    reference["provenance"]["lsm_refinement"] = {
        "source": "references/american_monte_carlo.json#calibration",
    }

    write_calibration_report(
        output,
        {
            "schema_version": 1,
            "cases": [
                reference,
                {
                    "id": parallel_case["id"],
                    "value": reference["value"],
                    "uncertainty": reference["uncertainty"],
                    "provenance": {
                        "inputs": parallel_case["inputs"],
                        "method": reference["provenance"]["method"],
                        "source": f"references/american_monte_carlo.json (mc-american-put); {NUMERICAL_REFERENCE}",
                    },
                },
            ],
            "calibration": document,
        },
        snapshots,
        executables,
        fingerprints,
        operation="American Monte Carlo calibration",
    )


if __name__ == "__main__":
    main()
