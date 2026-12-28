# Reserve quality classification criteria

Plimsoll does not rate an asset's investment quality. It records how strong
the evidence for a reserve figure is, how fresh that evidence is, and whether
the reported reserves cover the circulating supply. This page defines the
criteria the contracts enforce and the classification an integrator can derive
from them.

The contract interface itself is in [SPEC.md](SPEC.md). Every error named below
is explained in [ERRORS.md](ERRORS.md).

## What is classified

A reserve report is a statement by one address that an asset holds `amount`
reserves as of `as_of`, backed by a document identified by `doc_hash` and
`doc_uri`. Its quality has four parts:

1. **Signer tier**: who made the statement.
2. **Coverage**: reported reserves as a ratio of circulating supply, in basis
   points (`10_000` = 100%).
3. **Freshness**: the age of the older of the supply snapshot and the reserve
   report.
4. **Status**: whether the ledger is paused or the report has been disputed.

The contracts compute these values. They do not compute a single "quality
score", and there is no on-chain quality enum beyond `CoverageStatus` and
`Tier`.

## 1. Signer tier

`Tier` is ordered, higher is stronger:

| Tier | Value | Signer | Evidence |
| --- | ---: | --- | --- |
| `AuditorSigned` | 3 | An address registered with `Role::Auditor` | Independent attestation by a registered auditor |
| `IssuerSigned` | 2 | The asset's issuer account, or its current issuer delegate | Statement by the party that issues the asset |
| `Transcribed` | 1 | An address registered with `Role::Transcriber` | Copy of a figure from a published document |

`post_reserve` assigns the tier from the signer, not from an argument. An
issuer-signed report does not depend on the reporter registry; an auditor or
transcriber report counts only while the registry still gives that reporter
the matching role. `revoke`, a role change, or clearing an issuer delegate
takes the reporter's figures out of `coverage`, `is_covered` and `get_reports`
at once. Re-instating the role or delegate brings them back.

## 2. Report acceptance criteria

A reserve report is accepted by `post_reserve` only if all of these hold:

| Criterion | Rule | Error |
| --- | --- | --- |
| Asset listed | `sac` must be in the ledger | `AssetNotListed` |
| Authorised signer | Issuer, current issuer delegate, registered auditor, or registered transcriber | `NotReporter` |
| Ledger not paused | `is_paused()` must be false | `Paused` |
| Amount sign | `amount >= 0`; zero is valid | `InvalidAmount` |
| Plausibility | Against a stored supply greater than zero, a non-zero amount must give coverage in `MIN_PLAUSIBLE_BPS = 1` to `MAX_PLAUSIBLE_BPS = 1_000_000` (0.01% to 10,000%). Zero reserves and a zero or missing supply skip this check. | `ImplausibleAmount` |
| Freshness order | `as_of` must be strictly greater than that reporter's stored `as_of` at that tier, and not in the future | `StaleReport`, `FutureTimestamp` |
| Document reference | `doc_uri` must be 1 to 256 bytes, and at least `min_doc_uri_len` bytes | `InvalidUri`, `UriTooShort` |
| Reporter cap | At most 4 reporters per tier per asset, and at most the registry's per-asset cap | `TooManyReporters`, `TooManyReportersPerAsset` |

The default `min_doc_uri_len` is `10`. An admin can change it with
`set_min_doc_uri_len`; `0` disables the floor, but an empty URI is still
`InvalidUri`. The document hash is the caller's commitment to the source
document: the contract stores it but cannot check that the document at
`doc_uri` hashes to it.

A report that fails any check is rejected and the transaction rolls back.

## 3. Freshness and coverage status

`is_covered(sac, min_bps, max_age, min_tier)` and
`coverage_status(sac, min_bps, max_age, min_tier)` classify an asset into one
of four states:

| Status | Meaning |
| --- | --- |
| `Covered(CoveredInfo { bps })` | A qualifying report exists, both figures are at most `max_age` seconds old, and `bps >= min_bps`. |
| `Stale(StaleInfo { last_bps, age_ledgers })` | Figures exist and meet the ratio and tier, but the older of supply and report is older than `max_age` seconds. It can be accepted during the admin's TTL grace window. |
| `Uncovered` | No supply snapshot, no qualifying report, or `bps < min_bps`. |
| `Paused` | The ledger is paused; no new figures are accepted. |

Age is `max(now - supply_timestamp, now - report_as_of)`. `min_bps` is
inclusive: a ratio exactly equal to `min_bps` passes. When supply is zero or
negative, coverage is `u32::MAX`, because nothing is owed.

`set_ttl_grace` adds a window, in ledgers of 5 seconds each, in which figures
that are past `max_age` still answer `Stale` instead of `Uncovered`. A caller
that treats only `Covered` as acceptable ignores the grace window; a caller
that accepts `Stale` can use it to avoid a hard stop while reserves are being
restated. Zero disables the window.

## 4. Disputes

A registered watcher can challenge a report on the registry with
`dispute_report`. Disputes are tracked per report id and are rejected when the
quorum (default `1`) of distinct watchers is met within the 24-hour holding
period. A rejected report stops counting in the ledger. See
[SPEC.md](SPEC.md#reporter-registry) for `dispute_quorum` and the dispute
functions.

## Derived classification for integrators

The tables above allow a front end or a gated contract to describe reserve
quality in plain terms. One useful mapping, consistent with the contract
rules:

| Class | Criteria | Suggested use |
| --- | --- | --- |
| **Strong** | `Covered`, `AuditorSigned`, age within `max_age` | Settlement, collateral, new exposure with the tightest limits |
| **Standard** | `Covered`, `IssuerSigned`, age within `max_age` | General lending and display where the issuer is trusted |
| **Weak** | `Covered`, `Transcribed`, age within `max_age` | Informational display, or lending only with extra limits |
| **Grace** | `Stale`, any tier | Existing positions only, while the report is being refreshed |
| **None** | `Uncovered` or `Paused` | Refuse new exposure |

This classification is guidance for callers, not an on-chain type. A caller
enforces the part it cares about by choosing `min_bps`, `max_age` and
`min_tier` and by checking for `CoverageStatus::Covered` only.

Suggested starting parameters:

- **Strict (payments, settlement):** `min_bps = 10_000`, `max_age = 86_400`,
  `min_tier = Tier::AuditorSigned`.
- **Balanced (lending):** `min_bps = 10_000`, `max_age = 3 * 86_400`,
  `min_tier = Tier::IssuerSigned`.
- **Display only:** `min_bps = 10_000`, `max_age = 30 * 86_400`,
  `min_tier = Tier::Transcribed`.

These values are examples of caller policy. The protocol does not set them for
you.

## Limits of the classification

- **No verification of the source document.** The contract stores `doc_hash`
  and `doc_uri`; it does not fetch or verify the document.
- **No check of reserve composition or custody.** A report is a single
  aggregate figure. Whether the reserves are cash, securities, receivables, or
  a related-party balance is outside the contracts.
- **Off-chain supply computation.** The supply side is posted by a registered
  supply poster with a breakdown hash. Its quality is only as good as the
  poster's computation and the public ledger data it used.
- **History is in events.** The ledger stores the latest figures only. Past
  classifications must be reconstructed from the event stream described in
  [EVENTS.md](EVENTS.md).
