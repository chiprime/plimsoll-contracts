#!/usr/bin/env python3
"""Fail if a public contract function has no entry in docs/SPEC.md.

docs/SPEC.md is the source of truth for the contract interface. Every
`pub fn` in `contracts/*/src/lib.rs` and `crates/types/src/lib.rs` must be
documented there, so a new entry point cannot ship without a specification
a reviewer (or an SDK author) can read.

A function counts as documented when its name appears in docs/SPEC.md inside
backticks followed by an opening parenthesis, for example:

    | `is_covered(sac: Address, ...)` | ... |

An associated function may be written with its type, as it reads more clearly
in prose, so a `Type::` path between the backtick and the name also counts:

    - `Category::for_role(role: Role) -> Category` maps a role to ...

Overloads share a name, so one entry covers every overload. Test helpers and
private functions are not `pub fn` in the contract sources and are ignored.

Run locally with:

    python3 scripts/check_spec_functions.py

Exit status: 0 when every public function is documented, 1 otherwise.
"""

import pathlib
import re
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
SPEC = REPO / "docs" / "SPEC.md"

# Same source files as .github/scripts/check-spec-sync.sh: the three contracts
# plus the shared types crate, which holds the cross-contract client traits.
SOURCE_GLOBS = ("contracts/*/src/lib.rs", "crates/types/src/lib.rs")

PUB_FN = re.compile(r"(?m)^\s*pub\s+fn\s+(?P<name>[A-Za-z_]\w*)\s*[(<]")


def documented(name: str, spec: str) -> bool:
    """True when `name` is mentioned as a call in SPEC.md."""
    pattern = r"`\s*(?:[A-Za-z_]\w*::)*" + re.escape(name) + r"\s*\("
    return re.search(pattern, spec) is not None


def main() -> int:
    if not SPEC.is_file():
        print("check-spec-functions: docs/SPEC.md not found", file=sys.stderr)
        return 1

    spec = SPEC.read_text(encoding="utf-8")
    missing: list[tuple[str, str]] = []
    checked = 0

    for pattern in SOURCE_GLOBS:
        for path in sorted(REPO.glob(pattern)):
            rel = path.relative_to(REPO).as_posix()
            source = path.read_text(encoding="utf-8")
            names = sorted({m.group("name") for m in PUB_FN.finditer(source)})
            checked += len(names)
            for name in names:
                if not documented(name, spec):
                    missing.append((rel, name))

    if missing:
        print(
            "check-spec-functions: public functions missing a docs/SPEC.md entry:",
            file=sys.stderr,
        )
        for rel, name in missing:
            print(f"  {rel}: {name}", file=sys.stderr)
        return 1

    print(f"check-spec-functions: all {checked} public functions are in docs/SPEC.md.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
