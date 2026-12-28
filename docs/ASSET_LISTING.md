# Asset listing requirements and due diligence

Listing an asset on the coverage ledger is permissionless at the contract
level: anyone can call `list_asset(sac)` for a genuine Stellar Asset Contract.
This page separates what the contracts enforce from the due diligence a
deployment or integrator should do before relying on an asset.

See [SPEC.md](SPEC.md) for the exact function signatures and
[THREAT_MODEL.md](THREAT_MODEL.md) for who can change what after listing.

## 1. On-chain listing requirements

`list_asset` accepts an asset only when all of these hold:

| Requirement | Check | Error |
| --- | --- | --- |
| Genuine Stellar Asset Contract | The address's executable is the built-in asset contract (`Executable::StellarAsset`) | `NotAStellarAsset` |
| Parseable SAC name | The SAC's `name()` is `CODE:ISSUER`, with a non-empty code of at most 12 bytes and a 56-character issuer address | `NotAStellarAsset` |
| Not native XLM | `name()` must not be `"native"`; native XLM has no issuer and no reserves | `NotAStellarAsset` |
| Not already listed | No existing `Asset(sac)` record | `AlreadyListed` |

On success, the ledger stores an `AssetRecord` with `sac`, `code`, `issuer` and
`listed_at`, appends the address to the `Assets` index, and emits
`asset_listed {sac} code, issuer`. The code and issuer are read from the SAC
itself, so a look-alike token cannot be listed under another issuer's name.

Listing does not create a supply snapshot or a reserve report. Until a
registered supply poster and a qualifying reporter post for the asset, it
stays `Uncovered`.

### Removing or replacing a listing

- `batch_delist(assets)` is admin-gated. For each listed asset it removes the
  asset record, supply, native-supply opt-in, alias, report and reporter-index
  entries, and emits `asset_delisted {sac}`. Unlisted addresses are skipped.
- `alias_asset(old, new)` is admin-gated and points an old SAC at a successor
  SAC. Both must be listed and `old != new` (otherwise `SelfAlias`). Coverage
  queries follow one alias hop; the successor's own alias is not followed.
- `enable_native_supply(sac, token)` is admin-gated and lets `coverage` read
  `total_supply()` from a SEP-41 token instead of the posted snapshot. The
  token is not verified by `list_asset`; the admin is responsible for choosing
  the right contract.

## 2. Due diligence before listing or relying on an asset

The contracts cannot judge an issuer or the quality of a reserve report. A
deployment operator or integrator should complete this checklist and record
the evidence off-chain.

### Identity and contract checks

- Confirm the SAC address against the issuer's own published list and against
  Stellar network explorers. Do not copy an address from a chat message.
- Confirm `name()` returns the expected `CODE:ISSUER` and that the issuer
  account is the one the project claims.
- Confirm the issuer account's signers and thresholds. A single low-threshold
  key that signs reserve reports is a concentration risk.
- Check the asset's flags and controls: authorization required, revocable,
  clawback enabled, and any freeze or deauthorization powers. These affect
  holders even when the asset is fully backed.
- Check whether the asset has an existing history of supply changes, burns,
  migrations, or reissues.

### Reserve evidence checks

- Identify who will post reserves and at what tier. Prefer an independent,
  registered auditor over the issuer, and the issuer over a transcriber.
- Review the reserve document at `doc_uri`, confirm it matches `doc_hash`, and
  check the `as_of` date and the reserve composition it describes.
- Confirm the reserve report is fresh relative to the policy the consumer uses
  (`max_age`) and that a supply poster is active. See
  [RESERVE_QUALITY.md](RESERVE_QUALITY.md) for the classification criteria.
- Check that the supply breakdown hash can be recomputed from public ledger
  data, or at least that the poster publishes its method and inputs.
- Check the reporters' registry records: role, name, metadata, expiry,
  reputation score, and any dispute history.

### Issuer and operational checks

- Review the issuer's legal entity, jurisdiction, and any public disclosures.
- Check the issuer's track record: previous depegs, frozen accounts, forced
  burns, or reserve shortfalls.
- For a regulated asset, confirm the issuer's claim of regulation is verifiable
  independently of the Plimsoll listing.
- Decide whether a single issuer-signed report is acceptable, or require an
  auditor-signed report before gating deposits on the asset.

## 3. Process

A practical listing and review process:

1. **Request or discovery.** Someone proposes an asset SAC. Collect the
   issuer's website, the SAC address, and the asset code.
2. **Contract verification.** Run the identity and contract checks above.
   Verify the SAC address is the canonical one for that code and issuer.
3. **Reporter setup.** If the asset is not yet covered, onboard a supply
   poster (`register_reporter` or `set_reporter`), and a reporter
   (`set_reporter` for an auditor or transcriber). Confirm the reporter's
   `doc_uri` and metadata conventions.
4. **List.** Call `list_asset(sac)`. Record the transaction and the ledger's
   listed asset record.
5. **First figures.** Post a supply snapshot with a breakdown hash and a
   reserve report. Check `coverage_status` returns `Covered` under the policy
   the consumer will use.
6. **Ongoing review.** Re-check expiry dates, reporter roles, disputes, and
   report freshness on a regular schedule. Any alert on `coverage_dropped` or
   a stale status is a trigger to review the asset again.
7. **Incident handling.** If the asset is under-backed or out of date, stop
   new exposure or withdraw the listing (`batch_delist`). For a migrated
   asset, use `alias_asset` to point the old SAC at the successor.

## 4. Decision criteria

Approve an asset for a coverage-gated use only when:

- the SAC address and issuer are confirmed independently;
- a supply poster and a reporter with the required tier are active;
- the latest reserve report passes the consumer's `min_bps`, `max_age` and
  `min_tier` policy, and the reserve document supports the figure;
- the issuer's control powers and legal status are understood and accepted;
- the asset has no open dispute that rejects its current report.

Record the approver, date, policy parameters, and evidence references
off-chain. The contract records what was posted, not why the listing was
approved.

## 5. Red flags

- A SAC address shared informally or in a direct message.
- A token that is not a genuine Stellar Asset Contract, or whose `name()` is
  not `CODE:ISSUER`.
- A reserve document that cannot be fetched, or whose hash does not match.
- A reporter whose role was recently changed, revoked, or expired.
- Reserve reports that stop being refreshed while deposits remain open.
- An issuer that can freeze or claw back balances without a disclosed policy.
- Coverage that relies only on a transcriber when the consumer's policy asks
  for an auditor or the issuer.
