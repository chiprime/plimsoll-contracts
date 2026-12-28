# Contract upgrade and migration guide

This guide is for two audiences:

- **Operators** who propose, review, execute or cancel an upgrade of
  `reporter-registry` or `coverage-ledger`.
- **Integrators** (DeFi contracts, SDKs, indexers and front ends) who need to
  know what an upgrade changes, how much notice they get, and how to migrate
  without a redeployment.

The exact step-by-step commands are in
[RUNBOOK.md](RUNBOOK.md#4-time-locked-upgrade). This page explains the model,
the compatibility guarantees and the migration steps around it.

## What an upgrade keeps, and what it can change

| Item | Guarantee across an upgrade |
| --- | --- |
| Contract ids | Unchanged. The wasm is replaced in place under the same contract address. |
| Stored state | Preserved. Contract storage keys and values remain unless the new code migrates them (see [Upgrading a v0.1 deployment](#upgrading-a-v01-deployment)). |
| Function names and signatures | Can change in a breaking way. Check the new release's `*.spec.json` before migrating. |
| Error codes | Append-only. Existing error numbers never change or get reused. See [ERRORS.md](ERRORS.md#numbers-are-never-reused-or-renumbered). |
| Event layouts | Existing event topics and fields stay stable; new fields or events are additive. See [EVENTS.md](EVENTS.md). |
| Toolchain | The wasm hash changes with source, `soroban-sdk`, Rust or Stellar CLI version. See [compatibility.md](compatibility.md). |

`covered-vault` has **no upgrade entry point**. It is a reference consumer, so
a changed vault must be deployed as a new contract (a new contract id). The
anchor a DeFi integration stores is the coverage-ledger id and each asset's
SAC address; those do not change on a ledger upgrade.

## How a time-locked upgrade works

Both upgradeable contracts use a two-step time lock:

1. **Propose.** The admin calls `propose_upgrade(wasm_hash)`. The contract
   stores `PendingUpgrade { wasm_hash, executable_at_ledger }`, where
   `executable_at_ledger` is the current ledger plus
   `UPGRADE_DELAY_LEDGERS = 17_280` (about 24 hours at 5-second ledgers), and
   emits `UpgradeProposed`.
2. **Execute.** After that ledger closes, the admin calls `execute_upgrade()`.
   It installs the wasm, clears the pending proposal and emits
   `UpgradeExecuted`. Calling it early fails with `UpgradeDelayNotElapsed`.

A new proposal replaces any pending one and restarts the delay.
`cancel_upgrade()` clears the proposal before execution and emits
`UpgradeCancelled`. A failed execution (for example, a wasm the network cannot
install) rolls back, so the proposal stays pending. Every step requires the
admin's authorisation.

The delay is measured in ledgers, not seconds, so it does not drift with
ledger close-time variation. The 24-hour window is the time integrators have
to review the proposed code and pause or exit if needed.

| Action | Function | Event | Errors (ledger / registry) |
| --- | --- | --- | --- |
| Propose | `propose_upgrade(wasm_hash)` | `upgrade_proposed { wasm_hash, executable_at_ledger }` | — |
| Inspect | `pending_upgrade()` | — | — |
| Execute | `execute_upgrade()` | `upgrade_executed { wasm_hash }` | `UpgradeNotProposed` (#14 / #3), `UpgradeDelayNotElapsed` (#15 / #4) |
| Cancel | `cancel_upgrade()` | `upgrade_cancelled { wasm_hash }` | `UpgradeNotProposed` (#14 / #3) |

### Upgrade order

Upgrade `reporter-registry` **before** `coverage-ledger`. The ledger calls
`reporter-registry.max_reporters` when a reporter posts for an asset for the
first time. A ledger running ahead of an old registry would fail those calls
with a host error for the missing function. The registry first is safe: it
keeps `role_of` and answers the default cap until an admin changes it.

## Operator procedure

Follow [RUNBOOK.md section 2](RUNBOOK.md#2-build-hash-and-upload-the-wasm) to
build, hash, upload and verify the wasm, then
[section 4](RUNBOOK.md#4-time-locked-upgrade) for the proposal and execution.
In short, with session variables from the runbook:

```bash
export NETWORK=testnet
export DEP=deployments/$NETWORK.json
export LEDGER=$(jq -r .contracts.coverageLedger "$DEP")
export REGISTRY=$(jq -r .contracts.reporterRegistry "$DEP")

# 1. Build from the exact tag/commit with pinned tools and upload.
export HASH=$(stellar contract upload \
  --wasm target/wasm32v1-none/release/coverage_ledger.wasm \
  --source "$ADMIN_IDENTITY" --network "$NETWORK")

# 2. Announce the proposal, then propose.
stellar contract invoke --id "$LEDGER" --source "$ADMIN_IDENTITY" --network "$NETWORK" -- \
  propose_upgrade --wasm_hash "$HASH"

# 3. Check what is scheduled and when it may run.
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- pending_upgrade

# 4. After executable_at_ledger has closed, execute.
stellar contract invoke --id "$LEDGER" --source "$ADMIN_IDENTITY" --network "$NETWORK" -- \
  execute_upgrade
```

With a multisig admin, run the admin calls through
[RUNBOOK.md section 8](RUNBOOK.md#8-run-an-admin-call-as-the-multisig).

### Operator checklist

Before proposing:

- [ ] Build from a clean checkout of the intended commit or release tag with
      the pinned Stellar CLI and Rust toolchain.
- [ ] Rehearse on a throwaway deployment (RUNBOOK section 1).
- [ ] Compare `stellar contract info hash --id` and `liveWasm` in
      `deployments/<network>.json` against the current build.
- [ ] Read the new release's `*.spec.json` and the signature diff against
      [SPEC.md](SPEC.md). Note any breaking changes for integrators.
- [ ] Record a state sample (`admin`, `get_reports`, `get_supply`) for the
      before/after check.
- [ ] Publish the contract, proposed wasm hash, release tag and
      `executable_at_ledger`, so integrators can fetch and review the exact
      bytes.
- [ ] Upload with the exact release wasm and verify with
      `stellar contract fetch` + `cmp` (or `sha256sum -c SHA256SUMS`).

After executing:

- [ ] Confirm `stellar contract info hash --id` equals `$HASH` and
      `pending_upgrade` is `null`.
- [ ] Re-run the state sample and confirm existing state is intact.
- [ ] Run `./scripts/verify-deployment.sh <network>`.
- [ ] Run `./scripts/refresh-demo-reserves.sh verify` on testnet.
- [ ] Record `$HASH` under `liveWasm.<contract>` in the deployments file and
      commit that change on its own.
- [ ] Tell integrators the upgrade executed and which release is live.

## Upgrading a v0.1 deployment

The live testnet contracts deployed from v0.1 predate the time lock and still
expose the old immediate `upgrade(wasm_hash)`. That entry point is used once
per contract to install the time-locked code; from then on, use
`propose_upgrade` / `execute_upgrade`. The full procedure is in
[RUNBOOK.md section 3](RUNBOOK.md#3-first-upgrade-of-a-pre-time-lock-deployment).

The ledger migrates its report storage lazily, with no migration call:

- **Reads** treat a legacy `Report(sac, tier)` entry as one more report at
  that tier, from the reporter recorded in it, under the same counting rules.
- **First write at a tier**: the first `post_reserve` at that tier moves the
  legacy entry to the per-reporter layout `ReportBy(sac, tier, reporter)`,
  adds its reporter to the tier index, and removes the legacy key before
  applying staleness and cap checks. Nothing is counted twice.

Rollback in the other direction is not symmetric: reports already migrated to
the per-reporter layout are invisible to v0.1 code, so after rolling back to
v0.1 each reporter must post again. Rollback uses the same propose/execute
flow with the previous wasm hash, so it also waits out the 24-hour delay.

## Integrator migration guide

An upgrade does not require redeploying your contract if the function you call
does not change. Do these checks before you rely on the new version.

### 1. Detect the proposal

Watch for the `upgrade_proposed` event from the contract, or poll
`pending_upgrade()`:

```bash
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- pending_upgrade
```

Expected when a proposal exists:
`{"wasm_hash":"<64 hex>","executable_at_ledger":<N>}`. You have roughly
`(N - current ledger) * 5` seconds.

### 2. Fetch and verify the proposed bytes

```bash
stellar contract fetch --wasm-hash "<PROPOSED_HASH>" --network "$NETWORK" -o proposed.wasm
stellar contract info hash --wasm proposed.wasm
```

Expected: the printed hash equals `<PROPOSED_HASH>`. For a tagged release,
also check the wasm against `SHA256SUMS` and take the interface spec
(`*.spec.json`) from that release.

### 3. Compare the interface and behaviour

- Diff function names and argument/return types in the new spec JSON against
  the version you built your client from.
- Check [EVENTS.md](EVENTS.md) and [ERRORS.md](ERRORS.md) for added events,
  added error codes or changed semantics. Existing numbers and topics do not
  move.
- Re-run your integration tests against the new wasm. For a contract that
  calls `is_covered`, see [INTEGRATING.md](INTEGRATING.md) and the
  [coverage-gate example](../examples/coverage-gate).
- If you generate bindings from the spec JSON, regenerate them and rebuild.

### 4. Decide whether to pause new exposure

If the change adds a function or field you do not use, you can usually keep
running. If it changes a function you call, or fixes a bug that affects your
asset, pause new exposure before `executable_at_ledger` closes and keep exit
paths (withdrawals, repayments) open. The ledger itself also has
`pause()` / `unpause()` for incidents; see [pause.md](pause.md).

### 5. Verify after execution

```bash
stellar contract info hash --id "$LEDGER" --network "$NETWORK"
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- version
stellar contract invoke --id "$LEDGER" --network "$NETWORK" --send=no -- \
  is_covered --sac "$SAC" --min_bps 10000 --max_age 604800 --min_tier 2
```

Expected: the new hash, the new `version()` value, and a coverage status for
your asset. Resume your integration after the check passes.

### If an upgrade must be cancelled or rolled back

- **Before execution:** the admin calls `cancel_upgrade()`. A pending
  proposal can also be replaced by a newer proposal, which restarts the
  clock. Verify with `pending_upgrade`.
- **After execution:** there is no instant rollback. The admin proposes the
  previous wasm hash and waits the same 24-hour delay before executing it.
  Plan for that window and for the v0.1 report migration caveat above.

The full cancel and rollback procedure is in
[RUNBOOK.md section 5](RUNBOOK.md#5-cancel-or-roll-back-an-upgrade).
