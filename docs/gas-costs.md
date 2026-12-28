# Gas and cost estimation guide

Plimsoll contracts run on Soroban. Every transaction pays Stellar fees made of
two parts: a small **inclusion fee** for the transaction itself, and a
**resource fee** for the CPU instructions, memory, ledger reads/writes, events
and rent the call consumes. Read-only calls that are simulated and never
submitted pay no fee, but they still have resource limits.

This page explains what drives the cost of the common Plimsoll calls, the
current ceilings enforced by the test suite, and how to measure the cost of
your own integration path before you deploy.

Resource prices are set by the network and can change with protocol upgrades.
Do not hardcode a fee in stroops. Measure the resources, then let simulation
or the Stellar SDK price them for the network you are targeting.

## What is measured

The coverage-ledger tests measure three hot calls with
`env.cost_estimate().budget()` and fail if a call grows past its ceiling. The
ceilings mirror [resource-budgets.json](../resource-budgets.json) and the
constants at the top of the resource-budget tests in
[contracts/coverage-ledger/src/test.rs](../contracts/coverage-ledger/src/test.rs).

| Call | Who runs it | CPU instruction ceiling | Memory ceiling |
| --- | --- | ---: | ---: |
| `is_covered` | Any consuming contract, at the moment it accepts exposure | 300,000 | 134,000 bytes |
| `post_supply` | Supply poster / indexer | 230,000 | 116,000 bytes |
| `post_reserve` | Auditor, transcriber or issuer reporter | 372,000 | 179,000 bytes |

These figures are ceilings, not exact prices. They include roughly 20%
headroom over the measured cost on the date in the budget file. The real cost
on a network depends on the transaction footprint, the size of the stored
entries, whether an entry is restored from archival, and the network's current
resource rates.

## What drives cost in each call

### `is_covered` (the consumer hot path)

`is_covered` is one cross-contract call into the coverage ledger. Inside it,
the ledger:

1. checks the pause flag;
2. reads the supply snapshot for the asset (and the supply source if the
   asset opted into native supply);
3. reads the stored reports at the tiers the caller accepts, up to
   `MAX_REPORTERS_PER_TIER = 4` per tier;
4. asks `reporter-registry.role_of` about the winning report's reporter, but
   only when that winner is an auditor or transcriber. An issuer-signed (or
   issuer-delegate) winner saves that cross-contract read.

A stale or missing supply snapshot exits early before reading reports, which
makes a stale asset cheaper than a covered one. Reading more than one tier in
`min_tier` selection increases reads, so asking for the weakest tier you truly
accept is the cheapest policy.

### `post_supply`

A write path used by the indexer every few minutes. It checks the poster's
registry role and live native XLM minimum balance, checks the asset is listed,
validates the ledger sequence, and writes the snapshot plus its posted-ledger
index. A first-time poster also pays for registry reads; the minimum-stake
check is a cross-contract call to the native XLM balance.

### `post_reserve`

The most expensive of the three because it does the most work: resolves the
signer's tier (issuer, delegate, auditor or transcriber), checks pause and
listing, validates the URI floor, amount plausibility against stored supply,
migrates any legacy v0.1 entry, and writes the per-reporter report plus the
tier index and recent-report index. Repeating a report at the same tier as an
existing reporter reuses its index slot and costs less than the first report
from a new reporter.

### Other operations

Calls such as `list_asset`, `get_report`, `get_reports`, `get_supply`,
`coverage`, `coverage_status`, `get_asset`, `pending_upgrade` and
`is_paused` are reads or one-time admin/list operations. They are bounded and
usually smaller than the three calls above, but they still read persistent
storage and may cross contracts. Measure any path you put on a hot path
instead of assuming it is free.

## Cost factors to watch

- **Number of cross-contract calls.** Each call adds instructions and
  footprint entries. `is_covered` makes one registry call for an
  auditor/transcriber winner and none for an issuer-signed winner.
- **Storage reads and writes.** Persistent entries cost more than instance
  entries. Reading a `Vec` of reporters costs more as it grows, up to the
  per-tier and per-asset caps.
- **Entry size and TTL extension.** Writes extend persistent and instance
  TTLs to about 90 days. Larger values and more extended entries increase
  rent. See [ttl.md](ttl.md) and [storage.md](storage.md).
- **Archived entries.** An entry archived after its TTL runs out is restored
  automatically by simulation and submitted with restoration rent. The first
  call after that costs more. Since reports and snapshots live 90 days, an
  old entry fails `max_age` anyway for normal policies.
- **Events and return values.** Events emit topics and data that cost
  bandwidth. `post_reserve` and `post_supply` emit one event per call;
  `list_asset` and admin calls emit their own.
- **Transaction size.** Your own contract's wasm and footprint count toward
  the transaction's resources, not just the Plimsoll calls.
- **Network conditions.** Resource rates and base fees are protocol/network
  parameters. Simulate against the target network before estimating a user
  fee.

## Measure the cost

### 1. Measure in a native test

Use the same pattern as the budget tests in
[contracts/coverage-ledger/src/test.rs](../contracts/coverage-ledger/src/test.rs):
read the budget before and after the call and subtract.

```rust
let cpu_before = env.cost_estimate().budget().cpu_instruction_cost();
let mem_before = env.cost_estimate().budget().memory_bytes_cost();

let status = ledger.is_covered(&sac, &10_000, &86_400, &Tier::IssuerSigned);

let cpu = env
    .cost_estimate()
    .budget()
    .cpu_instruction_cost()
    .saturating_sub(cpu_before);
let mem = env
    .cost_estimate()
    .budget()
    .memory_bytes_cost()
    .saturating_sub(mem_before);
```

Set up the fixture with the state your call will meet (listed asset, posted
supply, reports at the tier you accept, and a reporter that is active or
revoked as the case may be). Run the budget tests and read the printed lines:

```bash
cargo test -p coverage-ledger stays_within_its_resource_budget -- --nocapture
```

Expected output includes lines such as:

```text
budget is_covered: <CPU> CPU / <bytes> bytes
budget post_supply: <CPU> CPU / <bytes> bytes
budget post_reserve: <CPU> CPU / <bytes> bytes
```

`env.cost_estimate()` models the host's unit costs natively. It is good for
catching regressions and comparing paths, but it is not a ledger fee quote.

### 2. Check the repo ceilings

If your change makes a hot call grow past its ceiling, the test fails and
names the call. Raise the ceiling deliberately in the commit that needs the
room, in both `resource-budgets.json` and the matching constant in the test,
and say why in the commit. Never raise a ceiling just to make a red run green.
The same rule applies to wasm size budgets in
[size-budgets.json](../size-budgets.json); see [wasm-size.md](wasm-size.md).

### 3. Simulate on the target network

Before sending a transaction, simulate the exact call against the network's
Soroban RPC. The `simulateTransaction` response reports the CPU instructions
(`cpuInsns`), memory (`memBytes`), ledger footprint and `minResourceFee` for
that transaction. Your Stellar SDK or the CLI uses that response to build the
submitted transaction with the required resource fee.

With the Stellar CLI, `stellar contract invoke --send=no` performs a
simulated call and returns the result without submitting a transaction. To
build and inspect a transaction before signing, `stellar tx simulate` (used
by the multisig procedure in [RUNBOOK.md](RUNBOOK.md#8-run-an-admin-call-as-the-multisig))
adds the footprint and resource fee to an existing transaction envelope.

Point your client at the same RPC and network passphrase as
[deployments/testnet.json](../deployments/testnet.json) (or your target
deployment file). Re-simulate after any change to the call's arguments,
storage state or the network protocol; a stale footprint or resource fee is
rejected or leaves the account short of fee balance.

### 4. Budget for user-facing calls

For a call that runs inside your own transaction (for example your `deposit`
calling `is_covered`), the total resource usage is your contract's work plus
the Plimsoll call plus the token transfer if any. Add your own operation's
cost, then add a margin for ledger storage growth and archival restoration.
For a front-end read, prefer a simulated `coverage_status` or `coverage` call:
it returns the figures and does not consume the user's fee balance.

## Practical rules for integrators

- Gate with one `is_covered` call at the point of accepting exposure. Avoid
  calling `is_covered` and then `coverage` in the same transaction unless the
  error path needs both; `coverage_status` is the single-call way to get a
  verdict and a reason.
- Ask for the weakest `min_tier` your policy accepts. A higher tier can mean
  more stored reports to consider and a registry read for an
  auditor/transcriber winner.
- Keep exit paths free of coverage calls: withdrawals and repayments should
  not pay for `is_covered` or be blocked by it.
- Reuse stored addresses and configuration; do not re-read them from another
  contract on every call when constructor/config storage already holds them.
- Watch [resource-budgets.json](../resource-budgets.json) when upgrading your
  pinned Plimsoll dependency, and re-run your own cost test after an upgrade.
  The [upgrade guide](upgrade-migration.md) lists the release checks.

## Reference

- [resource-budgets.json](../resource-budgets.json) — CPU and memory ceilings.
- [contracts/coverage-ledger/src/test.rs](../contracts/coverage-ledger/src/test.rs)
  — `assert_within_budget` and the three budget tests.
- [INTEGRATING.md](INTEGRATING.md) — what `is_covered` returns and why the
  answer changes.
- [ttl.md](ttl.md) and [storage.md](storage.md) — TTL and archival costs.
- [compatibility.md](compatibility.md) — toolchain versions that keep wasm
  hashes and fees reproducible.
