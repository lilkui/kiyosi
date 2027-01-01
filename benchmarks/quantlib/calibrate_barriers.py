"""Record installed-native accuracy and exposed series refinement (no timing)."""

from run import (
    HERE,
    accuracy,
    calibration_adapters,
    load_calibration_inputs,
    native,
    validate_references,
    write_calibration_report,
)


def main():
    output = HERE / "calibration/barriers.json"
    cases, references, snapshots = load_calibration_inputs(HERE, "barriers", output)
    validate_references(cases, references)
    executables, fingerprints, versions, _ = calibration_adapters(HERE)
    rows = []
    for case in cases.values():
        reference = references[case["id"]]
        evidence = {}
        for backend, executable in executables.items():
            refinements = []
            selected = case["profiles"][backend]
            profiles = [selected]
            if backend == "quantlib" and case["family"] == "double_barrier_bsm":
                counts = dict.fromkeys((3, 5, 10, 20, selected["series"]))
                profiles = [selected | {"series": count} for count in counts]
            for profile in profiles:
                probe = case | {"profiles": {backend: profile}}
                price = native(executable, probe, backend, 1)["price"]
                check = accuracy(price, reference, case["error_budget"])
                if not check["passed"]:
                    raise RuntimeError(
                        f"{case['id']}/{backend}: accuracy failed: {check}"
                    )
                refinements.append(
                    {
                        "profile": profile,
                        "price": price,
                        "absolute_error": check["absolute_error"],
                    }
                )
            evidence[backend] = refinements
        rows.append(
            {
                "id": case["id"],
                "error_budget": case["error_budget"],
                "backends": evidence,
            }
        )

    write_calibration_report(
        output,
        {
            "schema_version": 1,
            "versions": versions,
            "cases": rows,
            "protocol": "Native public price requests after construction; QuantLib forced recalculate+NPV; 3 warmups, iterations=1; full 15-pair timing verified separately through test_barriers.py.",
        },
        snapshots,
        executables,
        fingerprints,
        operation="barrier calibration",
    )


if __name__ == "__main__":
    main()
