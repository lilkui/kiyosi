"""Generate independent analytic MC references with precision refinement."""

from decimal import localcontext

from generate_barrier_references import reference
from generate_european_references import price, validated_price
from run import HERE, check_file_snapshots, load_entries, read_if_present, write_report


def main():
    manifest = HERE / "cases/monte_carlo.json"
    destination = HERE / "references/monte_carlo.json"
    snapshots = {
        manifest: manifest.read_bytes(),
        destination: read_if_present(destination),
    }
    cases = load_entries(manifest, contents=snapshots[manifest])
    rows = []
    for case in cases.values():
        values = []
        for digits in (90, 110):
            with localcontext() as context:
                context.prec = digits
                if case["family"] == "mc_european_bsm":
                    values.append(price(case["inputs"], digits))
                else:
                    values.append(reference({**case, "family": "single_barrier_bsm"}))
        uncertainty = 1e-12
        rows.append(
            {
                "id": case["id"],
                "value": validated_price(case["id"], *values, uncertainty),
                "uncertainty": uncertainty,
                "provenance": {
                    "inputs": case["inputs"],
                    "method": "Independent Decimal BSM closed form / absorbing Brownian image-density integral",
                    "source": "generate_mc_references.py; generate_european_references.py; generate_barrier_references.py; methodology.md#barriers-and-touches",
                    "evidence": {
                        "decimal_precisions": [90, 110],
                        "decimal_values": list(map(str, values)),
                        "precision_delta": str(abs(values[1] - values[0])),
                    },
                },
            }
        )
    write_report(
        destination,
        {"schema_version": 1, "cases": rows},
        before_publish=lambda: check_file_snapshots(snapshots, "Monte Carlo reference"),
    )


if __name__ == "__main__":
    main()
