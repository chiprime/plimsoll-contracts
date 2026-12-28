#!/usr/bin/env python3
"""Fail when two storage keys in a contract would share the same stored value.

A `#[contracttype]` key enum encodes each variant by its name plus its fields.
Two variants with the same name, or two variants with the same explicit
discriminant under a repr buffer, serialise to the same Soroban `Val` and would
read and overwrite each other's storage. The same is true for two different key
enums in one contract that both define a variant with the same name.

This script parses every `#[contracttype]` enum used as a storage key in
`contracts/*/src/*.rs` (excluding tests) and checks, per contract:

- no duplicate variant name inside one key enum;
- no duplicate explicit discriminant value inside one key enum;
- no variant name shared by two different key enums in the same contract.

It reads source only; it never builds, imports or runs repository code.

    python3 scripts/check_storage_key_collisions.py [--root .]

Exit status: 0 = no collisions, 1 = a collision, 2 = usage error.
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

CONTRACTTYPE = re.compile(r"#\s*\[\s*contracttype(?:\s*\([^]]*\))?\s*\]")
ENUM_NAME = re.compile(r"\benum\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{")
# A storage call with a literal key, e.g. .persistent().get(&DataKey::Asset(..)).
STORAGE_KEY = re.compile(
    r"\.\s*storage\s*\(\s*\)\s*\.\s*(?:instance|persistent)\s*\(\s*\)\s*\.\s*"
    r"[A-Za-z_][A-Za-z0-9_]*\s*(?:::<[^(]*>)?\s*\(\s*&?\s*"
    r"([A-Z][A-Za-z0-9_]*)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)"
)


def strip_comments(text: str) -> str:
    """Remove // and /* */ comments while keeping string literals intact."""
    out: list[str] = []
    i = 0
    in_string = False
    while i < len(text):
        ch = text[i]
        if in_string:
            out.append(ch)
            if ch == "\\" and i + 1 < len(text):
                i += 1
                out.append(text[i])
            elif ch == '"':
                in_string = False
            i += 1
            continue
        if ch == '"':
            in_string = True
            out.append(ch)
            i += 1
            continue
        if text.startswith("//", i):
            end = text.find("\n", i)
            if end == -1:
                break
            i = end
            continue
        if text.startswith("/*", i):
            end = text.find("*/", i + 2)
            i = len(text) if end == -1 else end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def split_top_level(body: str) -> list[str]:
    """Split an enum body on commas that are not inside (), [], {} or <>."""
    parts: list[str] = []
    depth = 0
    start = 0
    for i, ch in enumerate(body):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(body[start:i])
            start = i + 1
    tail = body[start:]
    if tail.strip():
        parts.append(tail)
    return parts


def parse_enum(text: str, start: int) -> tuple[str, str] | None:
    match = ENUM_NAME.search(text, start)
    if match is None:
        return None
    name = match.group(1)
    opening = match.end() - 1
    depth = 0
    for index in range(opening, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return name, text[opening + 1 : index]
    return None


def normalize_payload(payload: str) -> str:
    """A compact, type-only description of a variant's payload."""
    payload = re.sub(r"\s+", " ", payload.strip())
    if payload.startswith("(") and payload.endswith(")"):
        # Tuple variant: keep the field types, drop nothing else.
        return payload
    if payload.startswith("{") and payload.endswith("}"):
        fields = []
        for part in split_top_level(payload[1:-1]):
            field = part.split(":", 1)
            if len(field) == 2:
                fields.append(field[1].strip())
        return "{" + ", ".join(fields) + "}"
    return payload


def parse_variants(body: str) -> list[dict]:
    variants: list[dict] = []
    for raw in split_top_level(body):
        item = raw.strip()
        if not item:
            continue
        # Drop attributes/attributes on fields for the leading variant line.
        item = re.sub(r"^(?:#\s*\[[^\]]*\]\s*)+", "", item).strip()
        match = re.match(r"^([A-Za-z_][A-Za-z0-9_]*)\s*(.*)$", item, re.DOTALL)
        if match is None:
            continue
        name, rest = match.group(1), match.group(2).strip()
        discriminant = None
        if rest.startswith("="):
            expr = rest[1:].split("(", 1)[0].strip()
            expr = re.match(r"^([0-9a-fA-FxX_]+)", expr)
            if expr is not None:
                try:
                    discriminant = int(expr.group(1).replace("_", ""), 0)
                except ValueError:
                    discriminant = None
            rest = ""
        variants.append(
            {
                "name": name,
                "payload": normalize_payload(rest),
                "explicit": discriminant,
            }
        )
    return variants


def key_enums(path: pathlib.Path) -> dict[str, list[dict]]:
    text = strip_comments(path.read_text(encoding="utf-8"))
    referenced = {m.group(1) for m in STORAGE_KEY.finditer(text)}
    found: dict[str, list[dict]] = {}
    for marker in CONTRACTTYPE.finditer(text):
        parsed = parse_enum(text, marker.end())
        if parsed is None:
            continue
        name, body = parsed
        is_key_enum = name == "DataKey" or name.endswith("DataKey") or name in referenced
        if not is_key_enum:
            continue
        found[name] = parse_variants(body)
    return found


def check_contract(contract: str, enums: dict[str, list[dict]]) -> list[str]:
    problems: list[str] = []
    seen_across_enums: dict[str, tuple[str, str]] = {}

    for enum_name, variants in sorted(enums.items()):
        names: dict[str, int] = {}
        discriminants: dict[int, str] = {}

        for variant in variants:
            name = variant["name"]
            names[name] = names.get(name, 0) + 1
            if name in seen_across_enums:
                other_enum, other_payload = seen_across_enums[name]
                if other_enum != enum_name:
                    problems.append(
                        f"{contract}: variant `{name}` appears in both "
                        f"`{other_enum}` and `{enum_name}`; both encode the same "
                        f"storage key."
                    )
            else:
                seen_across_enums[name] = (enum_name, variant["payload"])

            value = variant["explicit"]
            if value is not None:
                if value in discriminants:
                    problems.append(
                        f"{contract}: `{enum_name}` variants "
                        f"`{discriminants[value]}` and `{name}` both have "
                        f"discriminant {value}."
                    )
                else:
                    discriminants[value] = name

        for name, count in sorted(names.items()):
            if count > 1:
                problems.append(
                    f"{contract}: `{enum_name}` defines variant `{name}` "
                    f"{count} times; the keys collide."
                )
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        default=str(pathlib.Path(__file__).resolve().parent.parent),
        help="Repository root containing contracts/ (default: script's repo).",
    )
    args = parser.parse_args()
    root = pathlib.Path(args.root)
    contracts_dir = root / "contracts"
    if not contracts_dir.is_dir():
        print(f"error: {contracts_dir} not found", file=sys.stderr)
        return 2

    problems: list[str] = []
    checked_contracts = 0
    checked_variants = 0

    for contract_dir in sorted(p for p in contracts_dir.iterdir() if p.is_dir()):
        src = contract_dir / "src"
        if not src.is_dir():
            continue
        enums: dict[str, list[dict]] = {}
        for path in sorted(src.glob("*.rs")):
            if path.name == "test.rs" or path.name.endswith("_test.rs"):
                continue
            for name, variants in key_enums(path).items():
                enums.setdefault(name, []).extend(variants)
        if not enums:
            continue
        checked_contracts += 1
        for variants in enums.values():
            checked_variants += len(variants)
        contract_problems = check_contract(contract_dir.name, enums)
        problems.extend(contract_problems)
        if not contract_problems:
            print(
                f"ok   {contract_dir.name}: {len(enums)} key enum(s), "
                f"{sum(len(v) for v in enums.values())} variant(s)"
            )

    if checked_contracts == 0:
        print(
            "error: no #[contracttype] storage key enums found under contracts/",
            file=sys.stderr,
        )
        return 1

    for problem in problems:
        print(f"::error::{problem}", file=sys.stderr)
    print(
        f"checked {checked_variants} storage key variants across "
        f"{checked_contracts} contract module(s)"
    )
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
