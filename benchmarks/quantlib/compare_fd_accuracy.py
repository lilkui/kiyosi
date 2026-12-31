"""Compare FD pricing accuracy and latency across grid policies and builds."""

import argparse
import copy
import datetime
import json
import os
from pathlib import Path
from types import SimpleNamespace

import run

HERE = Path(__file__).resolve().parent


def main(argv=None):
    """Record paired samples and check case accuracy and latency limits."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline-executable", type=Path, required=True)
    parser.add_argument("--updated-executable", type=Path)
    default_report = HERE / "calibration/fd_accuracy.json"
    parser.add_argument("--report", type=Path, default=default_report)
    args = parser.parse_args(argv)
    baseline, updated = (
        args.baseline_executable.resolve(),
        (args.updated_executable or run.prebuilt_rust_executable()).resolve(),
    )
    run.protect_output_path(
        parser,
        "report",
        args.report,
        tracked_output=default_report,
        cases=HERE / "cases",
        references=HERE / "references",
        baseline_executable=baseline,
        updated_executable=updated,
    )
    report_path = args.report.resolve()
    manifests = [
        (HERE / "cases" / f"{family}.json", HERE / "references" / f"{family}.json")
        for family in ("fd_bsm", "fd_local_vol")
    ]
    snapshots = {report_path: run.read_if_present(report_path)}
    snapshots.update((path, path.read_bytes()) for pair in manifests for path in pair)
    executables = {"baseline": baseline, "updated": updated}
    fingerprints = run.executable_fingerprints(executables)
    info = {
        executable: json.loads(run.command([str(executable), "--info"]))
        for executable in dict.fromkeys((baseline, updated))
    }
    for role, executable in executables.items():
        run.validate_native_registry(role, info[executable], "kiyosi")
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    evidence = {
        "schema_version": 1,
        "utc": datetime.datetime.now(datetime.UTC).isoformat(),
        "source_revision": run.command(["git", "rev-parse", "HEAD"]),
        "executables": fingerprints,
        "cpu_affinity": [cpu],
        "machine": run.optional_command(["lscpu"]),
        "protocol": "Cargo release, thin LTO; one thread; 3 warmups per process; 15 alternating pairs, adaptive >=20 ms batches; inclusive IQR; both executables are Kiyosi",
        "latency_tolerance": 0.05,
        "cases": [],
    }
    passed = True
    for case_path, reference_path in manifests:
        cases = run.load_entries(case_path, contents=snapshots[case_path])
        references = run.load_entries(
            reference_path, contents=snapshots[reference_path]
        )
        for case in cases.values():
            if case["inputs"]["product"] not in ("vanilla", "barrier") or (
                case["inputs"].get("exercise") == "american"
            ):
                continue
            selected = case["profiles"]["kiyosi"]
            explicit = {**selected, "upper": 400}
            row = {"id": case["id"], "comparisons": {}}
            for name, before, after, executable in [
                ("call_policy", explicit, selected, baseline),
                ("core_explicit", explicit, explicit, updated),
                ("core_selected", selected, selected, updated),
            ]:
                if explicit == selected and name != "core_explicit":
                    continue
                probe = copy.deepcopy(case)
                # Both runner slots use Kiyosi executables for these comparisons.
                probe["profiles"] = {"kiyosi": before, "quantlib": after}
                measurement = run.measure(
                    probe,
                    references[case["id"]],
                    {"kiyosi": baseline, "quantlib": executable},
                    SimpleNamespace(price_only=False, target_ms=20),
                    {"kiyosi": info[baseline], "quantlib": info[executable]},
                )
                if measurement["status"] != "passed":
                    row["comparisons"][name] = {"failure": measurement}
                    passed = False
                    continue
                old, new = (measurement["backends"][key] for key in run.BACKENDS)
                ratio = new["timing"]["median_ns"] / old["timing"]["median_ns"]
                improved = (
                    new["accuracy"]["absolute_error"]
                    < old["accuracy"]["absolute_error"]
                )
                row["comparisons"][name] = {
                    "profiles": {"before": before, "after": after},
                    "reference": references[case["id"]],
                    "error_budget": case["error_budget"],
                    "before": old,
                    "after": new,
                    "latency_ratio": ratio,
                    "latency_passed": ratio <= 1.05,
                    "accuracy_improved": improved,
                    "sample_order": [
                        ["before", "after"] if i % 2 == 0 else ["after", "before"]
                        for i in range(15)
                    ],
                }
                requires_improvement = name in ("call_policy", "core_explicit")
                passed &= ratio <= 1.05 and (not requires_improvement or improved)
            evidence["cases"].append(row)
            print(case["id"], flush=True)
    passed &= len(evidence["cases"]) == 4
    evidence["passed"] = passed
    run.write_calibration_report(
        report_path,
        evidence,
        snapshots,
        executables,
        fingerprints,
        operation="FD comparison",
    )
    if not passed:
        raise SystemExit(
            "FD accuracy/latency target failed; inspect saved paired samples"
        )


if __name__ == "__main__":
    main()
