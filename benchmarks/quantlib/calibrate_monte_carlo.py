"""Record predetermined MC path/time refinements without selecting seeds."""

import time

from run import (
    HERE,
    accuracy,
    executable_fingerprints,
    load_calibration_inputs,
    match_build_evidence,
    native,
    native_libraries,
    prebuilt_rust_executable,
    print_seed_ensemble,
    read_build_evidence,
    seed_ensemble,
    validate_references,
    write_calibration_report,
)


def analytic_checks(cases, references, executables):
    """Check independent references with both native analytic counterparts."""
    validate_references(cases, references)
    rows = []
    for case in cases.values():
        reference = references[case["id"]]
        analytic = {
            **case,
            "family": "european_bsm"
            if case["family"] == "mc_european_bsm"
            else "single_barrier_bsm",
            "profiles": {backend: {} for backend in executables},
        }
        for backend, executable in executables.items():
            batch = native(executable, analytic, backend, 1)
            check = accuracy(batch["price"], reference, 1e-9)
            if not check["passed"]:
                raise ValueError(
                    f"analytic reference cross-check failed: {case['id']}/{backend}"
                )
            rows.append({"id": case["id"], "backend": backend, **check})
    return rows


def main():
    started = time.monotonic()
    destination = HERE / "calibration/monte_carlo.json"
    cases, references, snapshots = load_calibration_inputs(
        HERE, "monte_carlo", destination
    )
    quantlib = HERE / "build/quantlib_bench"
    evidence = read_build_evidence(quantlib)
    executables = {
        "kiyosi": prebuilt_rust_executable(evidence, quantlib_executable=quantlib),
        "quantlib": quantlib,
    }
    fingerprints = executable_fingerprints(executables)
    build_evidence = match_build_evidence(evidence, fingerprints)
    libraries = native_libraries(executables)
    checks = analytic_checks(cases, references, executables)
    rows = []
    selected_profiles = {}
    for case in cases.values():
        selected = {}
        for backend, executable in executables.items():
            quantlib_barrier = (
                backend == "quantlib" and case["family"] == "mc_barrier_bsm"
            )
            one_step = {"step_count": 1} if quantlib_barrier else {}
            profiles = [
                {"path_count": paths, **one_step} for paths in (65536, 131072, 262144)
            ]
            if quantlib_barrier:
                profiles.extend(
                    {"path_count": 262144, "step_count": steps} for steps in (2, 4, 8)
                )
            for refinement in profiles:
                profile = case["profiles"][backend] | refinement
                experiment = case | {"profiles": {backend: profile}}
                ensemble = seed_ensemble(
                    experiment,
                    references[case["id"]],
                    executable,
                    backend,
                    warmup=libraries[backend].get("skip_warmup") is not True,
                )
                timing_batch = native(executable, experiment, backend, 1)
                repeat = native(executable, experiment, backend, 1)
                row = {
                    "id": case["id"],
                    "backend": backend,
                    "profile": profile,
                    "seed_ensemble": ensemble,
                    "timing_seed_accuracy": accuracy(
                        timing_batch["price"],
                        references[case["id"]],
                        case["error_budget"],
                    ),
                    "repeatable": timing_batch["price"] == repeat["price"],
                }
                rows.append(row)
                if (
                    refinement.get("step_count", 1) == 1
                    and ensemble["passed"]
                    and row["timing_seed_accuracy"]["passed"]
                    and row["repeatable"]
                ):
                    # Baseline trials are ordered by ascending path count.
                    selected.setdefault(backend, row["profile"])
                print_seed_ensemble(case["id"], backend, refinement, ensemble)
            if backend not in selected:
                raise RuntimeError(
                    f"no passing Monte Carlo profile: {case['id']}/{backend}"
                )
        selected_profiles[case["id"]] = selected

    document = {
        "schema_version": 1,
        "build_evidence": build_evidence,
        "libraries": libraries,
        "validation_seed_policy": "Each case declares its validation seeds and separate timing seed in mc_validation before profile selection.",
        "mc_validation": {key: case["mc_validation"] for key, case in cases.items()},
        "prior_collision_evidence": "monte_carlo_seed_collision.json",
        "protocol": "methodology.md#monte-carlo; budget and seeds declared before profile selection",
        "references": references,
        "analytic_cross_checks": checks,
        "experiments": rows,
        "wall_seconds": time.monotonic() - started,
        "selected_profiles": selected_profiles,
        "selection_rule": "Select the smallest tested path count that passes the ensemble, timing-seed and repeatability checks. Barrier pricing uses one interval.",
    }

    write_calibration_report(
        destination,
        document,
        snapshots,
        executables,
        fingerprints,
        operation="Monte Carlo calibration",
    )


if __name__ == "__main__":
    main()
