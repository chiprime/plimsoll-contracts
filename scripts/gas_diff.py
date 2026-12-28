#!/usr/bin/env python3
"""Measure coverage-ledger CPU and memory costs and compare a pull request
with its base branch.

The resource-budget tests in contracts/coverage-ledger/src/test.rs print one
line per hot call:

    budget is_covered: 249639 CPU / 101234 bytes

    # Measure the current tree:
    python3 scripts/gas_diff.py measure head.json

    # Measure the base branch, then generate the report:
    python3 scripts/gas_diff.py report base.json head.json report.md

`report` exits non-zero when a call uses more CPU instructions or memory bytes
than the base branch by more than MAX_REGRESSION_PCT (10%). It writes a
Markdown table for the pull-request comment to report.md either way.
"""

import json
import pathlib
import re
import subprocess
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
MAX_REGRESSION_PCT = 10.0
TEST_FILTER = "resource_budget"
CARGO_TEST = [
    "cargo",
    "test",
    "-p",
    "coverage-ledger",
    "--lib",
    TEST_FILTER,
    "--",
    "--nocapture",
]
LINE = re.compile(r"^budget (?P<label>[A-Za-z0-9_]+): (?P<cpu>\d+) CPU / (?P<mem>\d+) bytes$")


def measure(out_path: str) -> int:
    proc = subprocess.run(
        CARGO_TEST,
        cwd=REPO,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    sys.stdout.write(proc.stdout)
    if proc.returncode != 0:
        print("error: resource-budget tests failed", file=sys.stderr)
        return proc.returncode

    costs: dict[str, dict[str, int]] = {}
    for raw in proc.stdout.splitlines():
        match = LINE.match(raw.strip())
        if match is None:
            continue
        label = match.group("label")
        costs[label] = {
            "cpu_instructions": int(match.group("cpu")),
            "memory_bytes": int(match.group("mem")),
        }

    if not costs:
        print(
            "error: no 'budget <label>: ... CPU / ... bytes' lines found in test output",
            file=sys.stderr,
        )
        return 1

    payload = {
        "_comment": "Measured by scripts/gas_diff.py from the resource-budget tests.",
        "functions": dict(sorted(costs.items())),
    }
    pathlib.Path(out_path).write_text(
        json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return 0


def load_functions(path: str) -> dict[str, dict[str, int]]:
    data = json.loads(pathlib.Path(path).read_text(encoding="utf-8"))
    return data.get("functions", data)


def metric_cell(base: int | None, head: int | None, regressions: list[str], label: str, metric: str) -> str:
    if base is None:
        return f"new ({head:,})" if head is not None else "-"
    if head is None:
        return f"removed ({base:,})"
    delta = head - base
    pct = (delta / base * 100.0) if base else 0.0
    sign = "+" if delta >= 0 else ""
    cell = f"{head:,} ({sign}{pct:.1f}%)"
    if pct > MAX_REGRESSION_PCT:
        regressions.append(
            f"{label} {metric} grew by {pct:.1f}% ({base:,} -> {head:,}), "
            f"over the {MAX_REGRESSION_PCT:.0f}% limit"
        )
    return cell


def report(base_path: str, head_path: str, out_path: str) -> int:
    base = load_functions(base_path)
    head = load_functions(head_path)

    names = sorted(set(base) | set(head))
    lines = [
        "<!-- gas-regression-report -->",
        "### Resource regression (coverage-ledger)",
        "",
        "| Call | CPU base | CPU PR | Memory base | Memory PR |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    regressions: list[str] = []
    for name in names:
        b = base.get(name, {})
        h = head.get(name, {})
        base_cpu = b.get("cpu_instructions")
        head_cpu = h.get("cpu_instructions")
        base_mem = b.get("memory_bytes")
        head_mem = h.get("memory_bytes")
        cpu_cell = metric_cell(
            base_cpu, head_cpu, regressions, name, "CPU instructions"
        )
        mem_cell = metric_cell(
            base_mem, head_mem, regressions, name, "memory bytes"
        )
        base_cpu_cell = f"{base_cpu:,}" if base_cpu is not None else "-"
        base_mem_cell = f"{base_mem:,}" if base_mem is not None else "-"
        lines.append(
            f"| `{name}` | {base_cpu_cell} | {cpu_cell} | {base_mem_cell} | {mem_cell} |"
        )

    lines.append("")
    if regressions:
        lines.append(
            f"**Fails: resource use grew by more than {MAX_REGRESSION_PCT:.0f}%.**"
        )
        for problem in regressions:
            lines.append(f"- {problem}")
    else:
        lines.append(
            f"All calls are within {MAX_REGRESSION_PCT:.0f}% of the base branch."
        )

    pathlib.Path(out_path).write_text("\n".join(lines) + "\n", encoding="utf-8")

    for problem in regressions:
        print(f"::error::{problem}", file=sys.stderr)
    return 1 if regressions else 0


def main() -> int:
    if len(sys.argv) >= 2 and sys.argv[1] == "measure" and len(sys.argv) == 3:
        return measure(sys.argv[2])
    if len(sys.argv) >= 2 and sys.argv[1] == "report" and len(sys.argv) == 5:
        return report(sys.argv[2], sys.argv[3], sys.argv[4])
    print(__doc__, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
