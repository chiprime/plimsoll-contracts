#!/usr/bin/env python3
"""Render a benchmark JSON report as a Markdown table for the CI summary.

    python3 scripts/summarize_benchmarks.py target/benchmarks.json
"""

from __future__ import annotations

import json
import pathlib
import sys


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    path = pathlib.Path(sys.argv[1])
    if not path.is_file():
        print(f"error: {path} not found", file=sys.stderr)
        return 1

    data = json.loads(path.read_text(encoding="utf-8"))
    rows = data.get("benchmarks", [])
    lines = [
        "## Coverage benchmark suite",
        "",
        "| Benchmark | Iterations | ns/op | ops/sec |",
        "| --- | ---: | ---: | ---: |",
    ]
    for row in rows:
        lines.append(
            f"| `{row['name']}` | {row['iterations']} | "
            f"{row['ns_per_op']:.1f} | {row['ops_per_sec']:.0f} |"
        )
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
