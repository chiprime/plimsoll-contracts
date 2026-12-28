# Reporter onboarding: from key generation to first report

This guide takes a new reporter from an empty Stellar CLI keystore to a
reserve report that `coverage` and `is_covered` count on chain. It covers the
four reporting roles, key generation, registration, preparing a source
document, posting the first report, and verifying it.

The admin procedures in [RUNBOOK.md](RUNBOOK.md#9-onboard-a-reporter) describe
the same operations from the admin's side. [SPEC.md](SPEC.md) is the source of
truth for every function and error, and [ERRORS.md](ERRORS.md) maps each error
number to a remedy.

## 1. Know which role you need

Every reserve report gets its tier from the address that signs it. A supply
snapshot can only be posted by a Supply poster.

| Role number | Registry role | What it may post | Report tier |
| ---: | --- | --- | ---: |
| 1 | `Auditor` | Reserve reports backed by its own audit work | 3 `AuditorSigned` |
| 2 | `Transcriber` | Reserve reports copied from a published document | 1 `Transcribed` |
| 3 | `SupplyPoster` | Circulating supply snapshots only | — |
| — | Asset issuer account | Reserve reports for its own asset | 2 `IssuerSigned` |

- **Auditors and transcribers** need an admin to call
  `reporter-registry.set_reporter`.
- **Supply posters** can register themselves with `register_reporter` once
  they meet the native XLM minimum stake requirement, or an admin can grant
  role 3 with `set_reporter`. The ledger still checks the poster's live XLM
  balance on every `post_supply`.
- **An issuer account** needs no registry role. Its reports count as
  `IssuerSigned` as soon as the asset is listed. An issuer may appoint one
  delegate per asset with `coverage-ledger.set_issuer_delegate`; the delegate
  then posts at tier 2.

## 2. Generate and protect the reporter key

Install Stellar CLI 28 or later (CI pins 28.1.0; see
[compatibility.md](compatibility.md)).

```bash
# Testnet only: --fund uses friendbot. On mainnet fund the account separately.
stellar keys generate reporter-auditor --network testnet --fund

stellar keys ls
export REPORTER_IDENTITY=reporter-auditor
export REPORTER=$(stellar keys address "$REPORTER_IDENTITY")
echo "reporter: $REPORTER"
```

Expected: the key is saved in the CLI keystore and `REPORTER` prints a `G...`
address. Keep the secret key on the reporting machine or a hardware signer.
Never commit a key or an identity file to this repository. Share only the
`G...` address with the admin.

For production, use a dedicated account controlled by your organisation. The
registry records the address, and revoking it takes effect immediately.

## 3. Point at a deployment

Run these from a checkout of this repository so `deployments/<network>.json`
is available. The testnet contracts are listed in
[deployments/testnet.json](../deployments/testnet.json).

```bash
export NETWORK=testnet
export DEP=deployments/$NETWORK.json
export REGISTRY=$(jq -r .contracts.reporterRegistry "$DEP")
export LEDGER=$(jq -r .contracts.coverageLedger "$DEP")
export ADMIN_IDENTITY=plimsoll-admin

# The asset's Stellar Asset Contract (SAC) address.
export SAC=$(jq -r .assets.PUSD.sac "$DEP")
```

For any other classic asset, derive its SAC address:

```bash
stellar contract id asset --asset CODE:ISSUER --network "$NETWORK"
```

The asset must be listed in the coverage ledger before anyone can post for
it. Listing is permissionless (`list_asset(sac)`), so anyone can list a
genuine SAC. Check with `get_asset`.

## 4. Get registered

### Auditors and transcribers

An admin grants the role. With a multisig admin, run this call through
[RUNBOOK.md section 8](RUNBOOK.md#8-run-an-admin-call-as-the-multisig).

```bash
# Role 1 = Auditor (tier 3). Use --role 2 for a Transcriber (tier 1).
stellar contract invoke --id "$REGISTRY" --source "$ADMIN_IDENTITY" --network "$NETWORK" -- \
  set_reporter --reporter "$REPORTER" --role 1 --name "Example Auditor"
```

Expected output includes:

```text
Event: ReporterSet (reporter_set), reporter: "<REPORTER>", role: 1, name: "Example Auditor"
```

### Supply posters

First confirm the configured minimum native XLM balance and fund the account
to at least that amount:

```bash
stellar contract invoke --id "$REGISTRY" --network "$NETWORK" --send=no -- min_stake_stroops
```

Then register from the poster's own account:

```bash
stellar contract invoke --id "$REGISTRY" --source "$REPORTER_IDENTITY" --network "$NETWORK" -- \
  register_reporter --reporter "$REPORTER" --name "Example Indexer"

stellar contract invoke --id "$REGISTRY" --network "$NETWORK" --send=no -- \
  has_minimum_stake --reporter "$REPORTER"
```

Expected: a `ReporterSet` event with role `3`, then `true` from
`has_minimum_stake`. The registry does not lock the poster's XLM; the ledger
reads the account's current balance on each `post_supply`.

### Issuers

No registration is needed. List the asset if it is not listed, then sign
`post_reserve` with the asset's issuer account (the account parsed from the
SAC's `CODE:ISSUER` name). To let another account post at tier 2 on the
issuer's behalf:

```bash
stellar contract invoke --id "$LEDGER" --source "$ISSUER_IDENTITY" --network "$NETWORK" -- \
  set_issuer_delegate --sac "$SAC" --delegate "$DELEGATE"
```

### Verify the role

```bash
stellar contract invoke --id "$REGISTRY" --network "$NETWORK" --send=no -- \
  role_of --reporter "$REPORTER"
stellar contract invoke --id "$REGISTRY" --network "$NETWORK" --send=no -- \
  get_reporter --reporter "$REPORTER"
```

Expected: `1`, `2` or `3`, then the reporter record with your name and
`added_at`. A reporter can also set optional public metadata with
`update_reporter_metadata` (name, website URI, contact hash), signed by the
reporter.

## 5. Prepare the first reserve report

Reserve reports are signed statements about the asset's reserves at a date.
The contract stores a hash of the source document so anyone can verify it.

1. **Write the source document.** It states the reserve figure, the asset,
   and the date it describes (`as_of`). Publish it at a stable URL or
   content-addressed URI that will keep serving the same bytes.
2. **Hash the exact bytes.** `doc_hash` is the SHA-256 of the document, as 64
   hex characters. If the document changes, the hash changes and the old
   report no longer matches it.
3. **Set `as_of`.** It is a Unix timestamp in seconds: the date the statement
   speaks for, not when you post it. It must not be later than the ledger
   close time. The ledger clock trails wall-clock time by a few seconds, so
   when restating "now", subtract at least 120 seconds to avoid
   `FutureTimestamp`. It must also be strictly later than the previous
   `as_of` from the same reporter at the same tier.
4. **Convert the amount to smallest units.** Classic Stellar assets have 7
   decimals: `1,020,000 PUSD` is `10200000000000`. A figure typed in whole
   units is rejected with `ImplausibleAmount`.
5. **Choose `doc_uri`.** A non-empty URI of at most 256 bytes, and at least
   the ledger's configured minimum (`min_doc_uri_len`, default 10 bytes).
   Length is in bytes. `ipfs://...` or a stable HTTPS URL works.

```bash
# Example: hash the source document.
export DOC=docs/demo/pusd-reserves.md
export DOC_HASH=$(sha256sum < "$DOC" | cut -c1-64)

# date the statement 120 seconds ago so the ledger clock has passed it
export AS_OF=$(( $(date -u +%s) - 120 ))
export RESERVES=10200000000000   # 1,020,000 PUSD in stroops
export DOC_URI="https://raw.githubusercontent.com/plimsoll-protocol/plimsoll-contracts/main/$DOC"
```

The demo document in [docs/demo/pusd-reserves.md](demo/pusd-reserves.md) is a
real example of a standing statement and its hash.

## 6. Post the first report

```bash
stellar contract invoke --id "$LEDGER" --source "$REPORTER_IDENTITY" --network "$NETWORK" -- \
  post_reserve \
  --reporter "$REPORTER" \
  --sac "$SAC" \
  --amount "$RESERVES" \
  --as_of "$AS_OF" \
  --doc_hash "$DOC_HASH" \
  --doc_uri "$DOC_URI"
```

Expected:

```text
✅ Transaction submitted successfully!
Event: ReservePosted (reserve_posted), sac: "<SAC>", tier: 3, amount: "10200000000000", as_of: <AS_OF>, reporter: "<REPORTER>", doc_hash: "<DOC_HASH>", doc_uri: "<DOC_URI>"
```

The returned tier is decided by the signer and the registry, not passed as an
argument. A reporter with the wrong role gets `NotReporter`. A supply poster
cannot post reserves.

### First supply snapshot (supply posters only)

Supply is normally posted by the indexer every few minutes. To post manually:

1. Compute circulating supply from public ledger data at ledger sequence `L`:
   trustlines, claimable balances, liquidity pools and contract balances.
   `amount` is in smallest units and must not be negative.
2. Publish the canonical JSON breakdown. Its SHA-256 is `breakdown_hash`.
3. Use `L` from `stellar ledger latest --network "$NETWORK"`. `L` must not be
   in the future, must be strictly greater than the previous snapshot's
   `ledger`, and must be at most 720 ledgers (about one hour) behind the
   current ledger.

```bash
stellar contract invoke --id "$LEDGER" --source "$REPORTER_IDENTITY" --network "$NETWORK" -- \
  post_supply \
  --poster "$REPORTER" \
  --sac "$SAC" \
  --amount "$SUPPLY_STROOPS" \
  --ledger "$L" \
  --breakdown_hash "$BREAKDOWN_HASH"
```

Expected: a `SupplyPosted (supply_posted)` event. The snapshot's `timestamp`
is the ledger close time when it was posted, not the `ledger` sequence.

## 7. Verify that your report counts

```bash
# The latest counting report at your tier
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- \
  get_report --sac "$SAC" --tier 3

# All counting reports for the asset
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- \
  get_reports --sac "$SAC"

# The ratio Plimsoll now reports (requires a supply snapshot too)
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- \
  coverage --sac "$SAC" --min_tier 1
```

Expected: your report appears with the right `reporter`, `tier`, `amount`,
`as_of` and `doc_hash`. `coverage` returns `null` until a supply snapshot
exists, then returns `bps`, `supply`, `reserves`, `tier`, `supply_timestamp`
and `report_as_of`.

If you are replacing an older report, remember that `is_covered` judges the
freshest qualifying report among all reporters at `min_tier` or stronger; see
[INTEGRATING.md](INTEGRATING.md#min_tier-who-must-have-signed).

## 8. Keep reporting

A report expires for a consumer according to that consumer's `max_age`. For
example, the testnet PUSD demo vault uses 7 days (`max_age = 604800`). If the
report is not restated, deposits are refused for a well-backed asset. Restate
before the shortest window used by your consumers runs out.

Restating follows the same flow with a later `as_of` and, if the source
document changed, a new `doc_hash`. The demo tooling shows the cadence:

```bash
./scripts/refresh-demo-reserves.sh due    # what needs restating
./scripts/refresh-demo-reserves.sh post   # restate (needs reporter keys)
./scripts/refresh-demo-reserves.sh verify # check the demo's answers and hashes
```

## 9. Common errors and what they mean

Full causes and remedies are in [ERRORS.md](ERRORS.md).

| Error | Usually means | Fix |
| --- | --- | --- |
| `NotReporter` | Signer has no Auditor or Transcriber role and is not the issuer or delegate | Ask an admin to grant the role, or sign with the issuer account |
| `NotSupplyPoster` | Signer is not registered with role 3 | Register with `register_reporter` or ask an admin for role 3 |
| `AssetNotListed` | `sac` has not been listed | Call `list_asset(sac)`; listing is permissionless |
| `InvalidAmount` | Negative amount or amount overflows | Use a non-negative amount in smallest units |
| `ImplausibleAmount` | Figure is outside 1 to 1,000,000 bps of stored supply, usually a unit slip | Multiply whole units by `10_000_000` and check against `get_supply` |
| `InvalidUri` / `UriTooShort` | `doc_uri` is empty, over 256 bytes, or below the configured minimum | Use a stable URI of 10 to 256 bytes (default minimum) |
| `FutureTimestamp` | `as_of` is later than the ledger close time | Use the statement date, or subtract a short lag from wall-clock time |
| `StaleReport` | `as_of` is not later than your previous report at this tier | Use a later `as_of`; check `get_reports` for the stored one |
| `FutureLedger` / `LedgerTooOld` | Supply `ledger` is ahead of the chain or more than 720 ledgers old | Recompute at a recent ledger sequence |
| `StaleLedger` | Supply `ledger` is not later than the previous snapshot | Recompute at a later ledger |
| `TooManyReporters` | The tier already has 4 counting reporters and you are new | Ask an admin to revoke one or post at another tier |
| `TooManyReportersPerAsset` | The asset already has its cap of distinct reporters | Ask an admin to revoke one or raise `set_max_reporters` |
| `InsufficientStake` | Supply poster's live XLM balance is below `min_stake_stroops` | Fund the account and retry |
| `Paused` | Admin paused the ledger during an incident | Wait for `unpause` before posting |
| `InvalidName` | Name is empty or over 64 characters | Use 1 to 64 characters |

Revocation stops your figures from counting in `coverage`, `is_covered`,
`get_report` and `get_reports` in the same transaction. Reports stay in
storage and history; ask an admin to restore the role if it was a mistake.
