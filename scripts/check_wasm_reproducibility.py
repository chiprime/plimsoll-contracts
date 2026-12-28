#!/usr/bin/env python3
"""Verify that two independent builds produce byte-identical contract wasm.

The release wasm hash is published under `liveWasm` in deployments/*.json and
in every release's SHA256SUMS, and anyone rebuilding from source must get the
same bytes. This compares two builds made in separate target directories (so
neither can reuse the other's compiled artifacts) and fails on any difference.

    CARGO_TARGET_DIR=target/repro-pass-1 stellar contract build --locked
    CARGO_TARGET_DIR=target/repro-pass-2 stellar contract build --locked
    python3 scripts/check_wasm_reproducibility.py target/repro-pass-1 target/repro-pass-2

Each argument may be a Cargo target directory, its `wasm32v1-none/release`
directory, or any directory containing the built `.wasm` files. Prints a
SHA-256 table and exits non-zero on a mismatch, a missing wasm, or extra wasm.
"""

from __future__ import annotations

import hashlib
import pathlib
import sys


def find_wasm(root: pathlib.Path) -> dict[str, pathlib.Path]:
    """Map wasm file name -> path, looking in the release layout first."""
    candidates = [
        root / "wasm32v1-none" / "release",
        root,
    ]
    for candidate in candidates:
        if candidate.is_dir():
            found = {p.name: p for p in sorted(candidate.glob("*.wasm"))}
            if found:
                return found
    return {}


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2

    first_root = pathlib.Path(sys.argv[1])
    second_root = pathlib.Path(sys.argv[2])
    first = find_wasm(first_root)
    second = find_wasm(second_root)

    if not first:
        print(f"error: no .wasm files found under {first_root}", file=sys.stderr)
        return 1
    if not second:
        print(f"error: no .wasm files found under {second_root}", file=sys.stderr)
        return 1

    names = sorted(set(first) | set(second))
    problems: list[str] = []

    print(f"{'CONTRACT':<24}{'SHA-256':<66}{'MATCH':>6}")
    print(f"{'-' * 24:<24}{'-' * 65:<66}{'-' * 6:>6}")

    for name in names:
        if name not in first:
            print(f"{name:<24}{'-':<66}{'MISSING':>6}")
            problems.append(f"{name} was built in {second_root} but not {first_root}.")
            continue
        if name not in second:
            print(f"{name:<24}{'-':<66}{'MISSING':>6}")
            problems.append(f"{name} was built in {first_root} but not {second_root}.")
            continue
        hash_a = sha256(first[name])
        hash_b = sha256(second[name])
        if hash_a == hash_b:
            print(f"{name:<24}{hash_a:<66}{'ok':>6}")
        else:
            print(f"{name:<24}{hash_a:<66}{'FAIL':>6}")
            print(
                f"{'':<24}{hash_b:<66}{'':>6}",
                file=sys.stderr,
            )
            problems.append(
                f"{name} is not reproducible: pass 1 {hash_a}, pass 2 {hash_b}."
            )

    for problem in problems:
        print(f"::error::{problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
