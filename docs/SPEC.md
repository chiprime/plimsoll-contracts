# Plimsoll contract specification (v0.1)

This document is the source of truth for the contract layer. Code that
disagrees with it is a bug in one or the other; fix whichever is wrong and
update both in the same pull request.

What every error code means and what a caller should do about it is in
[ERRORS.md](ERRORS.md). Error numbers are never reused or renumbered.

## What the contracts do

Plimsoll answers one question about a Stellar-issued asset: *how much of what
is circulating is backed, according to whom, and how recently?*

- The **liability side** (circulating supply) is computed off-chain from public
  ledger data by a supply poster and recorded on-chain with a hash of the
  per-bucket breakdown, so anyone can recompute and compare.
- The **reserve side** is a signed report. Who signed it decides its tier:
  the asset's own issuer account, a registered auditor, or a registered
  transcriber who copied a figure from a published report.
- Any contract can ask `is_covered(asset, min_bps, max_age, min_tier)` and get
  a yes or no, then refuse the asset when the answer is no.
- An asset carries an optional category tag, and an admin can register one
  hook contract that the ledger notifies after every coverage write.

## Contracts and dependency order

```
plimsoll-types   (library crate: shared types, cross-contract client traits)
      │
      ├── reporter-registry   (no contract dependencies)
      │
      ├── coverage-ledger     ──calls──▶ reporter-registry.role_of, max_reporters
      │                       ──calls──▶ <SAC>.name
      │
      └── covered-vault       ──calls──▶ coverage-ledger.is_covered
                              ──calls──▶ <SAC>.transfer
```

Build and deploy order: `reporter-registry` → `coverage-ledger` →
`covered-vault`. The vault is a reference consumer, not part of the protocol;
it exists to show the integration in about 100 lines.

## Shared types (`crates/types`)

| Type | Kind | Fields / variants |
| --- | --- | --- |
| `Role` | `u32` enum | `Auditor = 1`, `Transcriber = 2`, `SupplyPoster = 3`, `Watcher = 4` |
| `Tier` | `u32` enum | `Transcribed = 1`, `IssuerSigned = 2`, `AuditorSigned = 3` (ordered: higher is stronger) |
| `ReporterInfo` | struct | `role: Role`, `name: String`, `added_at: u64` |
| `ReporterMetadata` | struct | `name: Option<Symbol>`, `website_uri: Option<String>`, `contact_hash: Option<Bytes>` |
| `ReporterEntry` | struct | `reporter: Address`, `role: Role`, `name: String` |
| `AssetRecord` | struct | `sac: Address`, `code: String`, `issuer: Address`, `listed_at: u64` |
| `SupplySnapshot` | struct | `amount: i128`, `ledger: u32`, `timestamp: u64`, `breakdown_hash: BytesN<32>`, `poster: Address` |
| `ReserveReport` | struct | `amount: i128`, `as_of: u64`, `posted_at: u64`, `tier: Tier`, `reporter: Address`, `doc_hash: BytesN<32>`, `doc_uri: String`, `protocol_version: u32` |
| `Coverage` | struct | `bps: u32`, `supply: i128`, `reserves: i128`, `tier: Tier`, `supply_ledger: u32`, `supply_timestamp: u64`, `report_as_of: u64` |
| `ReserveEntry` | struct | `sac: Address`, `amount: i128`, `as_of: u64`, `doc_hash: BytesN<32>`, `doc_uri: String` |
| `PendingUpgrade` | struct | `wasm_hash: BytesN<32>`, `executable_at_ledger: u32` |
| `CoveredInfo` | struct | `bps: u32` |
| `StaleInfo` | struct | `last_bps: u32`, `age_ledgers: u32` |
| `CoverageStatus` | enum | `Covered(CoveredInfo)`, `Stale(StaleInfo)`, `Uncovered`, `Paused` |
| `Category` | `u32` enum | `General = 1`, `Auditor = 2`, `Transcriber = 3`, `SupplyPoster = 4`: the tag category of a reporter |
| `CoverageCertification` | struct | `sac: Address`, `min_bps: u32`, `max_age: u64`, `min_tier: Tier`, `bps: u32`, `certified_at: u64`, `expires_at: u64`, `digest: BytesN<32>` |

`ReserveReport.protocol_version` is `PROTOCOL_VERSION` (currently `1`) at the
moment the report was stored. It is raised when the rules a report is accepted
under, or the meaning of its fields, change, so it is independent of a
contract's `version()`. `0` means the report was stored before the field
existed. The contract sets it; a reporter cannot choose it. It is not in
`reserve_posted`, whose layout is unchanged.

`ReserveReport.protocol_version` is `PROTOCOL_VERSION` (currently `1`) at the
moment the report was stored. It is raised when the rules a report is accepted
under, or the meaning of its fields, change, so it is independent of a
contract's `version()`. `0` means the report was stored before the field
existed. The contract sets it; a reporter cannot choose it. It is not in
`reserve_posted`, whose layout is unchanged.

Amounts are in the asset's smallest unit (Stellar classic assets: 7 decimals,
so `1_0000000` is one unit). No floats anywhere. Coverage is basis points:
`bps = reserves * 10_000 / supply`, rounded down. Non-positive reserves report
`0` bps. Positive results saturate at `u32::MAX`, including when
`reserves * 10_000` would overflow `i128`. When supply is zero or negative,
`bps = u32::MAX` (nothing is owed, so nothing is uncovered).

Shared helpers and constants in `plimsoll-types`:

- `grace_seconds(grace_ledgers: u32) -> u64` converts a TTL grace window in
  ledgers to seconds (`grace_ledgers * SECONDS_PER_LEDGER`, saturating).
  `DEFAULT_GRACE_LEDGERS = DAY_IN_LEDGERS` is the suggested default window.
  During the grace window, figures past `max_age` read as stale rather than
  uncovered; `coverage_status` reports that as `Stale`, while `is_covered`
  stays a plain `bool`.
- `Category::for_role(role: Role) -> Category` maps a role to its default
  category tag (`Auditor`, `Transcriber`, `SupplyPoster`, otherwise
  `General`). `MAX_REPORTER_TAGS = 5` is the shared cap on the self-assigned
  `Symbol` tags a reporter may hold.
- `CoverageCertification` records that an asset met a coverage policy at
  `certified_at` and stays valid through `expires_at`. Its `digest` binds the
  figures the ratio came from. `is_valid(now)` is true while
  `now <= expires_at` and `bps >= min_bps`.

## Time-locked upgrades

`reporter-registry` and `coverage-ledger` replace the old immediate `upgrade`
with a two-step process. A compromised or careless admin key can still propose
code, but cannot install it until `UPGRADE_DELAY_LEDGERS` ledgers have passed.
That window lets watchers notice and alert, and lets consumers pause or exit
before the logic they depend on changes.

| Constant | Value | Meaning |
| --- | --- | --- |
| `UPGRADE_DELAY_LEDGERS` | `17_280` (one day at 5-second ledgers) | Minimum ledgers between proposal and execution. |

The delay is measured in ledgers rather than seconds so it does not depend on
ledger close-time drift. One day is deliberately short enough to ship a fix
during an incident, but long enough for an always-on watcher to raise an alarm.

**Storage (each contract)**

| Key | Storage | Value |
| --- | --- | --- |
| `PendingUpgrade` | instance | `PendingUpgrade` |

**Functions (each contract)**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `propose_upgrade(wasm_hash: BytesN<32>)` | admin | `()` | — | `upgrade_proposed {wasm_hash} executable_at_ledger` |
| `execute_upgrade()` | admin | `()` | `UpgradeNotProposed`, `UpgradeDelayNotElapsed` | `upgrade_executed {wasm_hash}` |
| `cancel_upgrade()` | admin | `()` | `UpgradeNotProposed` | `upgrade_cancelled {wasm_hash}` |
| `pending_upgrade()` | — | `Option<PendingUpgrade>` | — | — |

Rules:

- `propose_upgrade` stores the hash and
  `executable_at_ledger = current ledger + UPGRADE_DELAY_LEDGERS`. It replaces
  any existing proposal, so a new proposal restarts the clock.
- `execute_upgrade` fails with `UpgradeNotProposed` when nothing is pending and
  with `UpgradeDelayNotElapsed` before `executable_at_ledger`. On success it
  clears the proposal, publishes `upgrade_executed`, and installs the wasm. If
  installation fails the transaction rolls back and the proposal remains.
- `cancel_upgrade` clears the proposal and publishes `upgrade_cancelled`.
  Calling it with no proposal fails with `UpgradeNotProposed`.
- The admin authorises every step. `pending_upgrade` is a public view so a
  watcher or front end can show what is scheduled and when it may execute.
- The old immediate `upgrade(wasm_hash)` is removed from both contracts.

## Storage and TTL

All three contracts use the same TTL policy, defined in `plimsoll-types`:

| Constant | Value | Meaning |
| --- | --- | --- |
| `DAY_IN_LEDGERS` | 17 280 | One day at 5-second close time. |
| `PERSISTENT_THRESHOLD` | 30 days (518 400 ledgers) | Extend a persistent entry when its remaining TTL drops below this. |
| `PERSISTENT_EXTEND_TO` | 90 days (1 555 200 ledgers) | Extend persistent entries up to this TTL. |
| `INSTANCE_THRESHOLD` | 30 days (518 400 ledgers) | Extend instance storage when its remaining TTL drops below this. |
| `INSTANCE_EXTEND_TO` | 90 days (1 555 200 ledgers) | Extend instance storage up to this TTL. |

### Which operations extend which entries

**reporter-registry**

| Entry | Extended by |
| --- | --- |
| `Admin`, `MaxReporters` (instance) | `__constructor`, `transfer_admin`, `upgrade`, `set_reporter`, `batch_register`, `revoke`, `top_up_stake`, `reduce_stake`, `set_max_reporters` |
| `Reporter(Address)` (persistent) | `set_reporter` / `batch_register` (write), `get_reporter` / `role_of` (read) |
| `Admin` (instance) | `__constructor`, `transfer_admin`, `upgrade`, `set_reporter`, `register_reporter`, `confirm_registration`, `cleanup_expired_registration`, `revoke` |
| `Reporter(Address)` (persistent) | `set_reporter` / `confirm_registration` (write), `get_reporter` / `role_of` (read) |
| `PendingReporter(Address)` (persistent) | `register_reporter` (write), `get_pending_reporter` (read), `confirm_registration` / `cleanup_expired_registration` / `revoke` (remove) |
| `Admin` (instance) | `__constructor`, `transfer_admin`, `upgrade`, `set_reporter`, `revoke`, `top_up_stake`, `reduce_stake` |
| `Reporter(Address)` (persistent) | `set_reporter` (write), `get_reporter` / `role_of` (read) |
| `Admin` (instance) | `__constructor`, `transfer_admin`, `upgrade`, `set_reporter`, `register_reporter`, `confirm_registration`, `cleanup_expired_registration`, `revoke` |
| `Reporter(Address)` (persistent) | `set_reporter` / `confirm_registration` (write), `get_reporter` / `role_of` (read) |
| `PendingReporter(Address)` (persistent) | `register_reporter` (write), `get_pending_reporter` (read), `confirm_registration` / `cleanup_expired_registration` / `revoke` (remove) |
| `Metadata(Address)` (persistent) | `update_reporter_metadata` (write), `get_reporter_metadata` (read) |
| `MetadataHash(Address)` (persistent) | `set_reporter_metadata_hash` (write), `get_reporter_metadata_hash` / `verify_reporter_metadata` (read) |
| `DisplayName(Address)` (persistent) | `set_reporter_name` (write), `get_reporter_name` (read) |
| `Stake(Address)` (persistent) | `top_up_stake`, `reduce_stake` (write), `stake_of` (read) |
| `Banned(Address)` (persistent) | `ban_reporter` (write), `is_banned` (read) |

**coverage-ledger**

| Entry | Extended by |
| --- | --- |
| `Admin`, `Registry`, `Paused` (instance) | `__constructor`, `transfer_admin`, `list_asset`, `post_supply`, `post_reserve`, `pause`, `unpause`, `propose_upgrade`, `execute_upgrade`, `cancel_upgrade` |
| `Asset(Address)` (persistent) | `list_asset` (write), `get_asset`, `last_updated` (existence read) |
| `MinDocUriLen` (instance) | `set_min_doc_uri_len` (write); `post_reserve` reads it, and `min_doc_uri_len` reads it without extending the instance TTL |
| `Asset(Address)` (persistent) | `list_asset` (write), `get_asset` (read) |
| `Supply(Address)` (persistent) | `post_supply` (write), `get_supply`, `coverage`, `is_covered`, `is_covered_at`, `coverage_status` (read) |
| `SupplyPostedLedger(Address)` (persistent) | `post_supply` (write), `is_covered_at`, `historical_coverage_bps` (read) |
| `NativeSupply(Address)` (persistent) | `enable_native_supply` (write), `native_supply_token`, `coverage`, `is_covered`, `coverage_status` (read) |
| `Report(Address, Tier)` (persistent) | `post_reserve` (write), `get_report`, `get_reports`, `get_all_reports`, `last_updated`, `get_all_latest_reports`, `coverage`, `is_covered`, `is_covered_at`, `coverage_status` (read) |
| `ReportPostedLedger(Address, Tier, Address)` (persistent) | `post_reserve` (write), `is_covered_at`, `historical_coverage_bps` (read) |
| `Assets` (persistent) | `list_asset` (write), `asset_reporter_pairs`, `get_all_latest_reports` (read) |
| `Report(Address, Tier)` (persistent) | `post_reserve` (write), `get_report`, `get_reports`, `coverage`, `is_covered`, `is_covered_at`, `coverage_status` (read) |
| `ReportPostedLedger(Address, Tier, Address)` (persistent) | `post_reserve` (write), `is_covered_at` (read) |

`get_coverage_snapshot` is the one historical query that extends nothing: it
reads `Supply`, `SupplyPostedLedger`, `Reporters`, `ReportBy` and
`ReportPostedLedger` without touching their TTLs (see
[storage.md](storage.md)).
| `Assets` (persistent) | `list_asset` (write), `asset_reporter_pairs` (read) |
| `AssetTag(Address)` (persistent) | `set_asset_tag` (write), `get_asset_tag` (read) |
| `CoverageHook` (persistent) | `set_coverage_hook` (write), `coverage_hook`, `post_supply`, `post_reserve`, `retract_reserve` (read) |

**covered-vault**

| Entry | Extended by |
| --- | --- |
| `Config`, `Admin`, `PendingAdmin` (instance) | `__constructor`, `deposit`, `withdraw`, `propose_admin`, `accept_admin` |
| `FeeBps`, `FeeRecipient` (instance) | `set_fee` (write), `deposit`, `fee_bps`, `fee_recipient` (read) |
| `Balance(Address)` (persistent) | `deposit` (write), `withdraw` (write), `balance` (read) |
| `Config`, `Admin`, `WithdrawalDelay` (instance) | `__constructor`, `deposit`, `request_withdraw`, `execute_withdraw`, `set_withdrawal_delay` |
| `Balance(Address)` (persistent) | `deposit`, `execute_withdraw` (write), `balance`, `request_withdraw` (read) |
| `PendingWithdrawal(Address)` (persistent) | `request_withdraw` (write), `execute_withdraw` (read and remove) |

### Archival behaviour

When an entry's TTL runs out the Soroban host **archives** it. Since Protocol
23 (CAP-0066) a transaction restores the archived persistent entries in its
footprint automatically: `simulateTransaction` marks them for restoration and
the submitter pays the rent for bringing them back. So the contracts never
observe an archived entry:

- **Reads and writes behave as if the entry were live.** No function returns
  `None`, or `false` for `is_covered`, because something it reads was
  archived; it answers from the restored value. A restored entry comes back
  with the network's minimum persistent TTL, and the next write or read that
  extends it brings it back to `PERSISTENT_EXTEND_TO`.
- **A transaction built without the restoration** (an old footprint, or a
  client that skips simulation) fails before the contract runs, as it would
  for any wrong footprint. That is a host error, not a contract error code.
- **`is_covered` after archival.** Reports and supply snapshots are written
  with a TTL of `PERSISTENT_EXTEND_TO` (about 90 days) and reads only extend
  it, so an entry can only be archived once at least that long has passed
  since it was posted. A restored report's `as_of`, or a restored snapshot's
  `timestamp`, is therefore at least 90 days old, and `is_covered` answers
  `false` for any `max_age` shorter than that, on age alone.

The test `archived_report_is_restored_and_judged_by_its_age` in
`examples/coverage-gate` pins this behaviour.

### Re-add after revoke

`reporter-registry.set_reporter` after a `revoke` creates a fresh
`ReporterInfo` with a new `added_at = current ledger timestamp`. The previous
`added_at` is not preserved. This is distinct from changing an existing
reporter's role/name, which keeps the original `added_at`.

## reporter-registry

Decides who may speak. Holds no money.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `Admin` | instance | `Address` |
| `StakeAsset` | instance | `Address` (native XLM SAC) |
| `MinStakeStroops` | instance | `i128` |
| `MaxReporters` | instance | `u32` (default `20`) |
| `DisputeQuorum` | instance | `u32` (absent means `1`) |
| `EndorsementThreshold` | instance | `u32`: endorsements a pending applicant needs (absent means none required) |
| `InactivityThreshold` | instance | `u64` seconds of silence before suspension (absent disables it) |
| `InactivityWarning` | instance | `u64` seconds of silence before a warning (absent disables it) |
| `ScoreDecayLedgers` | instance | `u32`: ledgers of silence that cost one reputation point (absent means `DEFAULT_SCORE_DECAY_LEDGERS = 0`, decay off) |
| `Ledger` | instance | `Address`: the one coverage-ledger trusted to report outcomes (absent means none) |
| `WhitelistMode` | instance | `bool` (absent means `false`) |
| `PendingUpgrade` | instance | `PendingUpgrade` |
| `Reporter(Address)` | persistent, TTL extended on write and read | `ReporterInfo` |
| `ReporterIndex` | persistent, TTL extended on write and read | `Vec<Address>`: every registered reporter, in the order they were first indexed |

| `PendingReporter(Address)` | persistent, TTL extended on write and read | `PendingReporter` |
| `PendingReporter(Address)` | persistent, TTL extended on write and read | `PendingReporter` |
| `Metadata(Address)` | persistent, TTL extended on write and read | `ReporterMetadata` |
| `MetadataHash(Address)` | persistent, TTL extended on write and read | `BytesN<32>`: SHA-256 of the metadata document the reporter pins on IPFS |
| `Dispute(BytesN<32>)` | persistent, TTL extended on write and read | `DisputeRecord` |
| `DisplayName(Address)` | persistent, TTL extended on write and read | `Symbol` |
| `Stake(Address)` | persistent, TTL extended on write and read | `i128` |
| `PendingUpgrade` | instance | `PendingUpgrade` |

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `__constructor(admin: Address)` | — | — | — | — |
| `admin()` | — | `Address` | — | — |
| `set_reporter(reporter: Address, role: Role, name: String)` | admin | `()` | `InvalidName` (len 0 or > 64), `NotWhitelisted` (new reporter while whitelist mode is on), `ReporterBanned` | `reporter_set {reporter} role, name` |
| `set_stake_requirement(stake_asset: Address, min_stake_stroops: i128)` | admin | `()` | `InvalidStakeAmount` | `stake_requirement_set {stake_asset} min_stake_stroops` |
| `has_minimum_stake(reporter: Address)` | — | `bool` | — | — |
| `min_stake_stroops()` | — | `i128` | — | — |
| `batch_register(reporters: Vec<ReporterEntry>)` | admin | `()` | `InvalidName`, `EmptyBatch` | one `reporter_set {reporter} role, name` per entry |
| `propose_registration(reporter: Address, role: Role, name: String, confirm_window_ledgers: u32)` | admin | `()` | `InvalidName` (len 0 or > 64), `InvalidConfirmWindow` (0) | `reporter_registration_proposed {reporter} role, name, expires_at_ledger` |
| `confirm_registration(reporter: Address)` | reporter | `()` | `PendingRegistrationNotFound`, `RegistrationExpired` | `reporter_registration_confirmed {reporter} role, name` |
| `cleanup_expired_registration(reporter: Address)` | — | `bool` | — | `reporter_registration_expired {reporter}` (when expired) |
| `get_pending_reporter(reporter: Address)` | — | `Option<PendingReporter>` | — | — |
| `set_whitelist_mode(enabled: bool)` | admin | `()` | — | `whitelist_mode_set enabled` |
| `whitelist_reporter(reporter: Address)` | admin | `()` | — | `reporter_whitelisted {reporter}` |
| `unwhitelist_reporter(reporter: Address)` | admin | `()` | `NotWhitelisted` | `reporter_unwhitelisted {reporter}` |
| `whitelist_mode()` | — | `bool` | — | — |
| `is_whitelisted(reporter: Address)` | — | `bool` | — | — |
| `delegate_stake(delegator: Address, reporter: Address, amount: i128)` | delegator | `i128` (new total stake) | `ReporterNotFound`, `InvalidStakeAmount` | `stake_changed {reporter} old_stake, new_stake`, `delegation_changed {reporter, delegator} new_amount` |
| `withdraw_delegated_stake(delegator: Address, reporter: Address, amount: i128)` | delegator | `i128` (new total stake) | `InvalidStakeAmount`, `InsufficientStake` | `stake_changed {reporter} old_stake, new_stake`, `delegation_changed {reporter, delegator} new_amount` |
| `stake_of(reporter: Address)` | — | `i128` | — | — |
| `delegated_stake_of(reporter: Address, delegator: Address)` | — | `i128` | — | — |
| `revoke(reporter: Address)` | admin | `()` | `ReporterNotFound` | `reporter_revoked {reporter}` |
| `batch_register(reporters: Vec<ReporterEntry>)` | admin | `()` | `InvalidName`, `EmptyBatch` | one `reporter_set {reporter} role, name` per entry |
| `revoke(reporter: Address)` | admin | `()` | `ReporterNotFound` | `stake_changed {reporter} old_stake, new_stake` (if stake > 0), `reporter_revoked {reporter}` |
| `transfer_identity(from: Address, to: Address)` | `from` + `to` | `()` | `ReporterNotFound`, `SelfTransfer`, `TransferToAlreadyRegisteredReporter` | `reporter_identity_transferred {from, to} stake` |
| `ban_reporter(reporter: Address)` | admin | `()` | — | `stake_changed` / `reporter_revoked` (when registered), `reporter_banned {reporter}` |
| `is_banned(reporter: Address)` | — | `bool` | — | — |
| `top_up_stake(reporter: Address, amount: i128)` | admin | `i128` (new stake) | `ReporterNotFound`, `InvalidStakeAmount` | `stake_changed {reporter} old_stake, new_stake` |
| `reduce_stake(reporter: Address, amount: i128)` | admin | `i128` (new stake) | `ReporterNotFound`, `InvalidStakeAmount`, `InsufficientStake` | `stake_changed {reporter} old_stake, new_stake` |
| `stake_of(reporter: Address)` | — | `i128` | — | — |
| `receipt_balance(reporter: Address)` | — | `i128` | — | — |
| `receipt_supply()` | — | `i128` | — | — |
| `update_reporter_metadata(reporter: Address, name: Option<Symbol>, website_uri: Option<String>, contact_hash: Option<Bytes>)` | reporter | `()` | `ReporterNotFound`, `InvalidMetadata` (URI empty or > 256 bytes; contact hash > 64 bytes) | `reporter_metadata_updated {reporter} name, website_uri, contact_hash` |
| `get_reporter_metadata(reporter: Address)` | — | `Option<ReporterMetadata>` | — | — |
| `set_reporter_metadata_hash(reporter: Address, metadata_hash: Option<BytesN<32>>)` | reporter | `()` | `ReporterNotFound` | `reporter_metadata_hash_set {reporter} metadata_hash` |
| `get_reporter_metadata_hash(reporter: Address)` | — | `Option<BytesN<32>>` | — | — |
| `verify_reporter_metadata(reporter: Address, metadata: Bytes)` | — | `bool` | — | — |
| `set_reporter_name(reporter: Address, name: Symbol)` | reporter | `()` | `ReporterNotFound` | — |
| `get_reporter_name(reporter: Address)` | — | `Option<Symbol>` | — | — |
| `role_of(reporter: Address)` | — | `Option<Role>` | — | — |
| `get_reporter(reporter: Address)` | — | `Option<ReporterInfo>` | — | — |
| `reporter_count()` | — | `u32` | — | — |
| `reporters(start: u32, limit: u32)` | — | `Vec<Address>` | — | — |
| `max_reporters()` | — | `u32` | — | — |
| `set_max_reporters(max: u32)` | admin | `()` | `InvalidMaxReporters` (zero) | `max_reporters_set {max}` |
| `set_reporter_name(reporter: Address, name: Symbol)` | reporter | `()` | `ReporterNotFound` | — |
| `get_reporter_name(reporter: Address)` | — | `Option<Symbol>` | — | — |
| `set_dispute_quorum(quorum: u32)` | admin | `()` | `InvalidQuorum` (`quorum == 0`) | `dispute_quorum_set quorum` |
| `dispute_quorum()` | — | `u32` | — | — |
| `dispute_report(watcher: Address, report_id: BytesN<32>)` | watcher | `DisputeStatus` | `DuplicateDispute`, `DisputeAlreadyRejected`, `HoldingPeriodElapsed` | `report_disputed {report_id} watcher, dispute_count`, plus `report_rejected {report_id} dispute_count` when quorum is met |
| `get_dispute(report_id: BytesN<32>)` | — | `Option<DisputeRecord>` | — | — |
| `max_reporters()` | — | `u32` | — | — |
| `set_max_reporters(max: u32)` | admin | `()` | `InvalidMaxReporters` (zero) | `max_reporters_set {max}` |
| `set_reporter_name(reporter: Address, name: Symbol)` | reporter | `()` | `ReporterNotFound` | — |
| `get_reporter_name(reporter: Address)` | — | `Option<Symbol>` | — | — |
| `reporter_count()` | — | `u32` (reporters with a live registration) | — | — |
| `batch_deregister(addresses: Vec<Address>)` | admin | `()` | — | one `reporter_revoked {reporter}` per address that was registered |
| `update_reporter_uri(reporter: Address, new_uri: String)` | reporter | `()` | `ReporterNotFound`, `InvalidUri` | `reporter_metadata_updated {reporter}` |
| `update_reporter_tags(reporter: Address, tags: Vec<Symbol>)` | reporter | `()` | `ReporterNotFound`, `TooManyTags` (over `MAX_TAGS`) | `reporter_tags_updated {reporter} tags` |
| `get_reporter_tags(reporter: Address)` | — | `Vec<Symbol>` (empty when none) | — | — |
| `get_reporters_by_category(tag: Symbol)` | — | `Vec<Address>` | — | — |
| `assign_role(assignee: Address, tier: RegistryRole)` | admin | `()` | — | `role_assigned {assignee} tier` |
| `revoke_role(assignee: Address)` | admin | `()` | — | `role_revoked {assignee}` |
| `access_tier(address: Address)` | — | `Option<RegistryRole>` (explicit tier first, else `Reporter` for a registered reporter, else `None`) | — | — |
| `set_ledger(ledger: Address)` | admin | `()` | — | `ledger_set {ledger}` |
| `ledger()` | — | `Option<Address>` | — | — |
| `record_report_outcome(ledger: Address, reporter: Address, accepted: bool)` | the trusted ledger contract | `()` | `NotLedger`, `ReporterNotFound` | `reporter_score_changed {reporter} score` |
| `get_reporter_score(reporter: Address)` | — | `i32` (the stored score less one point per whole decay window of silence; `0` when no outcome was ever recorded) | — | — |
| `stored_reporter_score(reporter: Address)` | — | `i32` (the score before decay) | — | — |
| `last_report_ledger(reporter: Address)` | — | `Option<u32>` (ledger of the last accepted report) | — | — |
| `set_score_decay_ledgers(decay_ledgers: u32)` | admin | `()` | — | `score_decay_updated decay_ledgers` |
| `score_decay_ledgers()` | — | `u32` (`0` when decay is off) | — | — |
| `transfer_admin(new_admin: Address)` | admin and new_admin | `()` | — | `admin_transferred {new_admin}` |
| `propose_upgrade(wasm_hash: BytesN<32>)` | admin | `()` | — | `upgrade_proposed {wasm_hash} executable_at_ledger` |
| `execute_upgrade()` | admin | `()` | `UpgradeNotProposed`, `UpgradeDelayNotElapsed` | `upgrade_executed {wasm_hash}` |
| `cancel_upgrade()` | admin | `()` | `UpgradeNotProposed` | `upgrade_cancelled {wasm_hash}` |
| `pending_upgrade()` | — | `Option<PendingUpgrade>` | — | — |
| `propose_admin(proposer: Address, candidate: Address)` | proposer (active reporter) | `()` | `NotReporter`, `InvalidCandidate`, `AdminProposalExists` | `admin_proposed {proposer, candidate} created_at_ledger` |
| `vote_admin(voter: Address)` | voter (active reporter) | `()` | `NotReporter`, `NoAdminProposal`, `AlreadyVoted` | `admin_vote_cast {voter, candidate} votes`, and `admin_admitted {candidate} votes` when quorum is reached |
| `pending_admin_proposal()` | — | `Option<AdminProposal>` | — | — |
| `has_voted_for_admin(voter: Address)` | — | `bool` | — | — |
| `admin_vote_quorum()` | — | `u32` | — | — |
| `set_admin_vote_quorum(quorum: u32)` | admin | `()` | `InvalidQuorum` (zero) | `admin_vote_quorum_set quorum` |
| `version()` | — | `u32` | — | — |

Rules:

- `propose_admin` opens a governance vote to admit `candidate`. Only an active
  reporter may propose, only one proposal may be open at a time, and the
  current admin cannot be proposed. The proposal stores the proposer, candidate,
  the list of voters and the ledger at which it was created.
- `vote_admin` records one vote per active reporter. When the number of votes
  reaches `admin_vote_quorum`, `candidate` becomes the registry admin, the open
  proposal is removed, and `admin_admitted` is published after `admin_vote_cast`.
  The default quorum is 1. The quorum can be changed by the admin at any time;
  it applies to votes cast after the change.

- `set_reporter` appends the reporter to `ReporterIndex` if it is not already
  there. Changing an existing reporter's role or name leaves its position
  unchanged.
- `revoke` removes the reporter from `ReporterIndex`; the reporters after it
  move up one place, so the order stays first-indexed order.
- `reporter_count()` counts the addresses in `ReporterIndex` whose
  `Reporter(Address)` entry is still present.
- `reporters(start, limit)` returns up to `min(limit, 100)` addresses from
  `ReporterIndex` starting at position `start`, and an empty list when `start`
  is past the end.
- Soroban cannot enumerate storage keys, so a deployment upgraded from a
  version without `ReporterIndex` starts with an empty index. Reporters
  registered before the upgrade join it when the admin calls `set_reporter`
  for them again with their current role and name.
- `version()` returns the contract's `VERSION` constant, raised on every
  behavioural change. The wasm also carries `description` and `repository`
  entries in its contract metadata.

Rules:

- `set_stake_requirement` configures the native XLM Stellar Asset Contract and
  a non-negative minimum balance in stroops. The admin supplies the network's
  native XLM SAC address.
- `register_reporter` lets an address register itself only as a `SupplyPoster`.
  It requires the reporter's auth, rejects an address already in the registry,
  and checks that its current XLM balance meets `MinStakeStroops`.
- `has_minimum_stake` compares the reporter's current XLM balance with the
  configured minimum. `coverage-ledger.post_supply` checks it on every post,
  so a reporter that later falls below the requirement cannot submit a
  snapshot. This is a balance requirement, not a transfer or custody of XLM.
Errors (`RegistryError`): `ReporterNotFound = 1`, `InvalidName = 2`,
`UpgradeNotProposed = 3`, `UpgradeDelayNotElapsed = 4`,
`InvalidMetadata = 5`, `InvalidStakeAmount = 6`,
`InsufficientStake = 7`, `ReporterAlreadyRegistered = 8`,
`InvalidQuorum = 9`, `DuplicateDispute = 10`,
`DisputeAlreadyRejected = 11`, `HoldingPeriodElapsed = 12`,
`InvalidConfirmWindow = 13`, `PendingRegistrationNotFound = 14`,
`RegistrationExpired = 15`, `InvalidMaxReporters = 16`,
`EmptyBatch = 17`, `TooManyTags = 18`,
`UntrustedLedger = 19`, `NotReporter = 20`, `NoAdminProposal = 21`,
`AlreadyVoted = 22`, `AdminProposalExists = 23`, `InvalidCandidate = 24`.

Two-factor reporter activation splits onboarding into `propose_registration`
(admin creates a `PendingReporter` entry expiring at `current_ledger +
confirm_window_ledgers`) and `confirm_registration` (the reporter themselves
accepts before expiry, moving the entry to `Reporter(Address)`). While pending,
`role_of` and `get_reporter` return `None`, so pending entries cannot be used
for `post_reserve` or `post_supply`. Expired pending entries are cleaned up by
`cleanup_expired_registration`, which removes the entry and emits
`reporter_registration_expired`.

Reporter metadata is optional and lives under its own `Metadata(Address)` key,
not in `ReporterInfo`. A reporter registered before metadata existed therefore
keeps its stored entry, and `get_reporter` keeps its old shape. `revoke`
removes both entries (and clears any tracked `Stake(Address)` entry, emitting
`stake_changed` to `0` when the previous stake was positive). `update_reporter_metadata` replaces the whole metadata
record: a `None` field clears that field, and the reporter must be registered.
`set_reporter` does not touch metadata or stake.

A reporter may pin a longer metadata document on IPFS and commit to it with
`set_reporter_metadata_hash`; `None` clears the commitment, and `revoke`
removes it. `verify_reporter_metadata` returns whether
`sha256(metadata)` equals the commitment, and `false` when there is none.
Contracts cannot fetch from IPFS, so the caller fetches the document and passes
its exact bytes; a document too large for a transaction can be checked
off-chain against `get_reporter_metadata_hash`. A match proves the bytes are
what the reporter committed to, not that the claims are true or that the
document is still pinned.

The commitment is the digest of the document, not a CID. The two correspond
only for a document stored as a single raw block (CIDv1, `raw` codec,
sha2-256), where the CID's multihash digest is this hash. A CIDv0 (`Qm...`), or
a document split into chunks, hashes a DAG node instead and will not match.

A reporter's on-chain display name is optional and lives under its own
`ReporterDisplayName(Address)` key, so entries stored before it existed are
unaffected and `get_reporter` keeps its shape. Only the registered reporter
can set it, with `set_reporter_name`; calling it again replaces the name.
The 32-character maximum is enforced by the `Symbol` type itself (a longer
symbol cannot be constructed or passed in). `get_reporter_name` returns
`None` until a name is set, and `revoke` removes the name with the other
entries. `set_reporter` does not touch it.

The `ReporterIndex` list is what makes `reporter_count` possible without an
enumeration primitive: `set_reporter` appends an address the first time it is
registered (a later role or name change is not a second reporter), and
`revoke` removes it. The index entry is deleted with the last reporter, so an
empty registry leaves no index behind. `reporter_count` counts the indexed
addresses whose `Reporter(Address)` entry is still present, so the answer
follows the registrations rather than the index. TTL expiry does not remove a
reporter: an archived persistent entry is restored when a transaction touches
it (see [storage.md](storage.md)), so `revoke` is the only way a registration
stops counting.

Tracked stake lives under `Stake(Address)` and defaults to `0` when absent.
`top_up_stake` and `reduce_stake` require positive `amount` (`> 0`), and
`reduce_stake` removes the key when the balance reaches `0`. Both emit
`stake_changed {reporter} old_stake, new_stake` after the state change.

### Deposit receipts (issue #356)

A reporter holds one deposit receipt per unit of tracked stake, so a reader can
check a stake, and the total across all reporters, from the registry alone.

- **Mint and burn.** Receipts have no entry point of their own. Every stake
  change settles the reporter's receipts to the new stake: `top_up_stake`
  mints, `reduce_stake` burns, and `revoke` and `batch_deregister` burn all of
  them. The receipt event follows `stake_changed` in the same transaction.
- **No double mint or burn.** The amount is the difference between the new
  stake and the receipts already held, not the caller's `amount`, so the same
  stake cannot be receipted twice, and a reporter listed twice in one
  `batch_deregister` is burned once.
- **Totals.** `receipt_supply()` is always the sum of every
  `receipt_balance`. A top-up that would push it past `i128` fails with
  `InvalidStakeAmount`.
- **Not transferable, not redeemable.** The registry holds no money and tracked
  stake is a figure the admin records. A receipt proves that record; it is not
  a SEP-41 token and gives no claim on funds. There is no transfer or approve.
- **Stake from before receipts.** A registry upgraded with stake already
  recorded reads `receipt_balance = 0` for it. The reporter's next stake change
  mints the full new stake, even when that change is a reduction; a revoke
  emits no `receipt_burned`, because nothing was minted.

Rules:

- **Batch registration.** `batch_register` is `set_reporter` for a list: the
  same name rule per entry, the same upsert (an existing reporter keeps its
  `added_at` and changes role and name), and one `reporter_set` event per
  entry. Every entry is validated before the first is written, and a failed
  call reverts the transaction, so the batch is all or nothing. An empty list
  is refused with `EmptyBatch` rather than silently doing nothing. Duplicate
  addresses in one batch apply in order; the last entry wins. Metadata and
  stake are untouched, exactly as with `set_reporter`.
- **The per-asset reporter cap.** `max_reporters()` is the registry-level cap
  on how many reporters one asset may hold, default
  `DEFAULT_MAX_REPORTERS_PER_ASSET = 20`, set with `set_max_reporters` and read
  by the coverage ledger when a reporter posts for an asset for the first
  time. The registry does not know which assets a reporter will speak for, so
  it stores the setting and does not enforce it: `set_reporter` and
  `batch_register` cannot bypass it, because the ledger applies it at post
  time. See [the coverage-ledger rules](#rules-1).

Rules:

- **Whitelist mode.** While whitelist mode is on, `set_reporter` rejects a
  new reporter whose address is not whitelisted with `NotWhitelisted`.
  Changing the role or name of an already registered reporter still works, so
  turning the mode on does not freeze existing reporters. Whitelist entries
  are kept apart from registrations: approving an address does not register
  it, and unwhitelisting an address does not revoke it; it only blocks that
  address from being registered again.
- **Delegated stake.** `delegate_stake` lets any address lock tracked stake
  on a registered reporter's behalf. The delegator authorises the call and
  the amount is added both to `Stake(reporter)` and to
  `Delegation(reporter, delegator)`. `withdraw_delegated_stake` returns only
  what that delegator locked for that reporter, and fails with
  `InsufficientStake` when the amount exceeds it. Both functions require a
  positive `amount` and fail with `InvalidStakeAmount` if the addition would
  overflow `i128`. `revoke` leaves stake and delegation entries in place, so
  a delegator can withdraw even after the reporter is revoked. Stake is
  tracked accounting; the registry holds no money.

Errors (`RegistryError`): `ReporterNotFound = 1`, `InvalidName = 2`,
`UpgradeNotProposed = 3`, `UpgradeDelayNotElapsed = 4`, `NotWhitelisted = 5`,
`InvalidStakeAmount = 6`, `InsufficientStake = 7`.
Causes and remedies: [ERRORS.md](ERRORS.md#registryerror).

### Reporter expiry and grace period (issues #92 and #140)

An admin may set a Unix-timestamp expiry on any registered reporter with
`set_expiry`, granting a time-limited (trial) approval, and a per-reporter
grace window in ledgers with `set_reporter_grace_ledgers`. The grace window is
stored under its own persistent key, so the `ReporterInfo` encoding of every
existing reporter is unchanged; a missing key means zero ledgers. Each ledger
counts as five seconds, matching `SECONDS_PER_LEDGER`.

`reporter_status` returns `Active` before the expiry, `GracePeriod` from the
expiry timestamp (inclusive) until `expires_at + grace_ledgers * 5`
(exclusive), and `Inactive` thereafter. A reporter with no expiry entry is
`Active`; an unknown, revoked or inactivity-suspended one is `Inactive`. With
no grace window set the expiry still locks the reporter out the moment it
passes, so the behaviour of a deployment that never calls
`set_reporter_grace_ledgers` is unchanged. The comparison is always against the
**ledger timestamp** (`u64`, Unix seconds), never against the ledger sequence
number (`u32`).

`is_reporter_active` is that status reduced to a yes or no: it returns `true`
for `Active` and `GracePeriod` and `false` for `Inactive`. The coverage ledger
reads it, so a reporter inside its grace window may still post while anyone
watching can see from `reporter_status` that the registration has lapsed and
needs renewing.

While a reporter is inactive, `role_of` returns `None`, so the reporter cannot
post supply snapshots or reserve reports and its reserve figures stop counting
in `coverage`, exactly as if it had been revoked. The underlying `Reporter`
entry is retained, so renewal via `set_expiry` restores the role without
re-registration, and `get_reporter` keeps returning the record.

| Key | Storage | Value |
| --- | --- | --- |
| `Expiry(Address)` | persistent, TTL extended on write | `u64` (Unix timestamp) |
| `ReporterGraceLedgers(Address)` | persistent, TTL extended on write and read | `u32` (absent means `0`) |

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_expiry(reporter: Address, expires_at: u64)` | admin | `()` | `ReporterNotFound` | `reporter_expiry_set {reporter} expires_at` |
| `set_reporter_grace_ledgers(reporter: Address, grace_ledgers: u32)` | admin | `()` | `ReporterNotFound` | `reporter_grace_ledgers_set {reporter} grace_ledgers` |
| `reporter_status(reporter: Address)` | — | `ReporterStatus` | — | — |
| `reporter_grace_ledgers(reporter: Address)` | — | `u32` | — | — |
| `is_reporter_active(reporter: Address)` | — | `bool` | — | — |

### Reporter score decay (issue #250)

A reputation score that only ever moves on a report lets a reporter bank a
high score and then go quiet without losing it. `set_score_decay_ledgers`
(admin) sets how many ledgers of silence cost one point; zero, the default,
disables decay so an existing deployment reads exactly the scores it read
before.

Decay is computed on read, never written: `get_reporter_score` subtracts one
point for every whole window that has passed since `LastReportLedger`, which
only an **accepted** outcome sets. A rejected or retracted report is not a
sign of life and does not restart the clock. `stored_reporter_score` shows the
undecayed figure, and `last_report_ledger` the instant decay is measured from,
so a decayed score can always be explained.

Changing the window changes no stored score. A reporter with a score but no
recorded report predates the feature: there is no instant to measure from, so
their score stands until their next accepted report sets one.

### Reporter inactivity warning and suspension (issue #315)

Inactivity tracking is opt-in and disabled while `inactivity_threshold()` is
`0`, so an upgraded deployment behaves as before until an admin configures it.
`set_inactivity_policy(threshold_secs, warning_secs)` sets the idle time before
automatic suspension and the lead time for the warning event. `warning_secs`
must not exceed `threshold_secs`; otherwise the call raises
`InvalidInactivityPolicy = 19`, appended to `RegistryError`.

Every registration, confirmed registration, expiry renewal and
`record_reporter_activity` write the current ledger timestamp to
`LastActivity(Address)` and clear any warning or suspension. A reporter first
registered before this feature falls back to `ReporterInfo.added_at`.
Any caller may call `check_reporter_inactivity(reporter)`, so a keeper can
drive the lifecycle without the reporter's signature:

- When `idle = now - last_activity` reaches `threshold_secs`, the reporter is
  marked suspended, `reporter_inactivity_suspended` is published once, and
  `is_reporter_active` returns `false` (so `role_of` returns `None` and the
  reporter cannot post).
- Otherwise, when `warning_secs > 0` and `idle >= threshold_secs - warning_secs`,
  `reporter_inactivity_warning` is published once with `last_active_at` and
  `suspend_at = last_active_at + threshold_secs`. Further checks during the
  same idle period return `Warning` without a duplicate event.
- Below the warning window the check returns `Active` and clears any stale
  warning marker. The returned `InactivityStatus` is `Active = 0`, `Warning =
  1`, `Suspended = 2`.

The reporter recovers with `record_reporter_activity(reporter)` (requires the
reporter's auth) or when the admin calls `set_expiry` to renew it. `revoke`
removes the activity, warning and suspension entries. Disabling the policy
stops new checks; a reporter already suspended stays suspended until one of
those reinstatements runs.

| Key | Storage | Value |
| --- | --- | --- |
| `LastActivity(Address)` | persistent, TTL extended on write and read | `u64` (Unix timestamp) |
| `InactivityWarned(Address)` | persistent, TTL extended on write | `bool` |
| `InactivitySuspended(Address)` | persistent, TTL extended on write | `bool` |
| `InactivityThreshold` | instance | `u64` seconds (default `0`, disabled) |
| `InactivityWarning` | instance | `u64` seconds (default `0`) |

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_inactivity_policy(threshold_secs: u64, warning_secs: u64)` | admin | `()` | `InvalidInactivityPolicy` | `inactivity_policy_set threshold_secs, warning_secs` |
| `inactivity_threshold()` | — | `u64` | — | — |
| `inactivity_warning_secs()` | — | `u64` | — | — |
| `record_reporter_activity(reporter: Address)` | reporter | `()` | `ReporterNotFound` | `reporter_activity_recorded {reporter} last_active_at` |
| `reporter_last_active(reporter: Address)` | — | `Option<u64>` | — | — |
| `is_inactivity_suspended(reporter: Address)` | — | `bool` | — | — |
| `check_reporter_inactivity(reporter: Address)` | none (permissionless) | `InactivityStatus` | `ReporterNotFound` | `reporter_inactivity_warning {reporter} last_active_at, suspend_at`, `reporter_inactivity_suspended {reporter} last_active_at, suspended_at` |

## coverage-ledger

Records what was said, and answers coverage questions.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `Admin` | instance | `Address` |
| `Registry` | instance | `Address` |
| `PendingUpgrade` | instance | `PendingUpgrade` |
| `TtlGrace` | instance | `u32` (ledger count; default 0) |
| `MaxCoverageBps` | instance | `u32` (basis points; absent means `MAX_PLAUSIBLE_BPS = 1_000_000`) |
| `Paused` | instance | `bool` (absent means not paused) |
| `MinDocUriLen` | instance | `u32`: shortest `doc_uri` accepted. Absent means `DEFAULT_MIN_DOC_URI_LEN = 10` |
| `Asset(Address)` | persistent | `AssetRecord` |
| `Supply(Address)` | persistent | `SupplySnapshot` (latest only) |
| `NativeSupply(Address)` | persistent | `Address`: the SEP-41 token queried for supply when the opt-in is set |
| `ReportBy(Address, Tier, Address)` | persistent | `ReserveReport`: the latest from one reporter at one tier for one asset |
| `Reporters(Address, Tier)` | persistent | `Vec<Address>`: the reporters with a `ReportBy` entry at that tier, in the order they first posted; at most `MAX_REPORTERS_PER_TIER = 4` |
| `Assets` | persistent | `Vec<Address>`: every listed asset, in listing order. The `asset_reporter_pairs` index |
| `Report(Address, Tier)` | persistent | `ReserveReport`: the v0.1 layout (one per tier). Read until migrated, never written; see [Upgrading a v0.1 deployment](#upgrading-a-v01-deployment) |
| `IssuerDelegate(Address)` | persistent | `Address`: the account the asset's issuer appointed to post `IssuerSigned` reports for it; absent when none is set |
| `RecentReports` | persistent | `Vec<RecentReport>`: the most recently posted reports across all assets, newest first, capped at 50 |
| `Dispute(Address, u64)` | persistent | `DisputeRecord`: an active dispute keyed by `(sac, as_of)` |
| `DisputeHold` | instance | `u32`: number of ledgers a disputed report is frozen for (default: `DAY_IN_LEDGERS`) |
| `SupplyFeed(Address)` | persistent | `String`: external Horizon supply feed key anchored to the asset; absent when none |
| `LastReportAt(Address, Address)` | persistent | `u64`: last successful `post_reserve` timestamp for `(reporter, sac)` |
| `ReportRateLimit` | instance | `u64` seconds: minimum interval between reserve posts by one reporter for one asset (default `0`, disabled) |
| `Alias(Address)` | persistent | `Address`: maps a deprecated asset SAC to its successor SAC |
| `AssetTag(Address)` | persistent | `AssetTag`: the asset's category label; absent means untagged |
| `CoverageHook` | persistent | `Address`: the contract notified after every coverage write |

`RecentReport` is a local `#[contracttype]` struct `{ sac: Address, report: ReserveReport }`.
`DisputeRecord` is a local `#[contracttype]` struct `{ disputer: Address, hold_until_ledger: u32 }`.
| `Alias(Address)` | persistent | `Address`: maps a deprecated asset SAC to its successor SAC |
Every reporter keeps their own figure. Two auditors' reports coexist, and a
transcriber who posts a later `as_of` adds a fresher figure without erasing
anyone else's. The key includes the tier as well as the reporter so that a
reporter whose role changes (transcriber promoted to auditor, say) starts a
new entry at the new tier instead of moving the old one between indexes; the
old entry stops counting by the rule below.

A stored report **counts** while its reporter is still entitled to its tier:

- `IssuerSigned`: while the reporter is the asset's issuer (fixed by the asset
  record, so always) or the asset's current issuer delegate. A delegate the
  issuer has cleared or replaced no longer speaks for the figures it posted.
- `AuditorSigned`: while `registry.role_of(reporter) == Some(Auditor)`.
- `Transcribed`: while `registry.role_of(reporter) == Some(Transcriber)`.

So `reporter-registry.revoke` takes a bad actor's figures out of
`coverage`, `is_covered`, `get_report` and `get_reports` in the same
transaction, with no second admin action, and restoring the role with
`set_reporter` brings them back. Issuer-signed reports never depend on the
registry; `set_issuer_delegate` does the same for a delegate's figures,
taking them out when the delegate is cleared or replaced and bringing them
back if it is appointed again. The reports are not deleted when the reporter is revoked; they stay
in storage until their slot is reclaimed (see the cap rule) and their history
is in events either way.

`coverage` first picks the report that would win on `as_of` and tier, then
asks the registry about that one only, and moves to the next only if it no
longer counts. So a fresh issuer-signed report costs no `role_of` call, a
fresh auditor or transcriber report costs one, and the worst case (every
fresher report revoked) is `2 * MAX_REPORTERS_PER_TIER` calls. The alternative, an admin-only
`void_report`, is cheaper to read but leaves the bad figure in force until a
maintainer remembers the second step. That gap is what this rule removes.

History lives in events. The indexer keeps the full series. Their topic and
data layouts, with real testnet examples, are in [EVENTS.md](EVENTS.md).

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `__constructor(admin: Address, registry: Address)` | — | — | — | — |
| `list_asset(sac: Address)` | none (permissionless) | `AssetRecord` | `NotAStellarAsset`, `AlreadyListed` | `asset_listed {sac} code, issuer` |
| `batch_list_assets(assets_to_list: Vec<Address>)` | admin | `Vec<AssetRecord>` | `EmptyBatch`, `TooManyAssets` (more than `MAX_BATCH_ASSETS = 20`), `AlreadyListed`, `NotAStellarAsset` | one `asset_listed {sac}` per asset |
| `post_supply(poster: Address, sac: Address, amount: i128, ledger: u32, breakdown_hash: BytesN<32>)` | poster | `()` | `NotSupplyPoster`, `AssetNotListed`, `InsufficientStake`, `InvalidAmount`, `FutureLedger`, `StaleLedger` | `supply_posted {sac} amount, ledger, breakdown_hash, poster` |
| `batch_delist(assets: Vec<Address>)` | admin | `()` | — | `asset_delisted {sac}` for each listed asset removed |
| `post_reserve(reporter: Address, sac: Address, amount: i128, as_of: u64, doc_hash: BytesN<32>, doc_uri: String)` | reporter | `Tier` | `NotReporter`, `AssetNotListed`, `InvalidAmount`, `InvalidHash`, `FutureTimestamp`, `StaleReport`, `RateLimited`, `InvalidUri`, `UriTooShort`, `ImplausibleAmount`, `TooManyReporters`, `TooManyReportersPerAsset` | `reserve_posted {sac, tier} amount, as_of, reporter, doc_hash, doc_uri` |
| `set_issuer_delegate(sac: Address, delegate: Option<Address>)` | asset's issuer | `()` | `AssetNotListed` | `issuer_delegate_set {sac} delegate` when `Some`, `issuer_delegate_cleared {sac}` when `None` |
| `get_issuer_delegate(sac: Address)` | — | `Option<Address>` | — | — |
| `post_reserve(reporter: Address, sac: Address, amount: i128, as_of: u64, doc_hash: BytesN<32>, doc_uri: String)` | reporter | `Tier` | `NotReporter`, `AssetNotListed`, `InvalidAmount`, `FutureTimestamp`, `StaleReport`, `InvalidUri`, `UriTooShort`, `ImplausibleAmount`, `TooManyReporters` | `reserve_posted {sac, tier} amount, as_of, reporter, doc_hash, doc_uri` |
| `retract_reserve(reporter: Address, sac: Address)` | reporter | `()` | `AssetNotListed`, `NotReporter`, `NoReportToRetract` | `reserve_retracted {sac, tier} reporter, as_of` |
| `get_asset(sac)` | — | `Option<AssetRecord>` | — | — |
| `get_supply(sac)` | — | `Option<SupplySnapshot>` | — | — |
| `get_report(sac, tier: Tier)` | — | `Option<ReserveReport>` (the freshest report at that tier that counts) | — | — |
| `get_reports(sac)` | — | `Vec<ReserveReport>` (every stored report that counts: strongest tier first, then first-post order within a tier) | — | — |
| `get_recent_reports(n: u32)` | — | `Vec<RecentReport>` (the min(n, 50) most recently posted reports across all assets, newest first) | — | — |
| `coverage(sac, min_tier: Tier)` | — | `Option<Coverage>` | — | — |
| `coverage_bps(sac: Address, max_age: u64)` | — | `Option<u128>` (basis-point coverage as u128; `None` when no live report or supply is within `max_age` seconds) | — | — |
| `is_covered(sac, min_bps: u32, max_age: u64, min_tier: Tier)` | — | `bool` | — | — |
| `dispute_report(watcher: Address, sac: Address, as_of: u64)` | watcher (must have `Role::Watcher`) | `()` | `AssetNotListed`, `NotAWatcher`, `AlreadyDisputed` | `report_disputed {sac, as_of} disputer, hold_until_ledger` |
| `get_dispute_status(sac: Address, as_of: u64)` | — | `Option<DisputeRecord>` | — | — |
| `resolve_dispute(sac: Address, as_of: u64)` | admin | `()` | `DisputeNotFound` | `dispute_resolved {sac, as_of}` |
| `set_dispute_hold(n: u32)` | admin | `()` | — | — |
| `get_dispute_hold()` | — | `u32` | — | — |
| `can_post_report(reporter: Address, asset: Address)` | — | `Result<(), LedgerError>` | `Paused`, `AssetNotListed`, `NotReporter`, `RateLimited`, `TooManyReporters` | — |
| `get_all_reports(sac)` | — | `Vec<ReserveReport>` (live, non-expired counting reports, strongest tier first, capped at `MAX_ALL_REPORTS = 20`) | — | — |
| `last_updated(asset: Address)` | — | `Option<u64>` (the ledger timestamp of the asset's most recent reserve post; `None` when unlisted or never reported) | — | — |
| `get_all_latest_reports(cursor: Option<u32>, limit: u32)` | — | `Vec<ReserveReport>` (one figure per (asset, reporter) pair, up to `MAX_PAIRS_PER_CALL = 50`) | — | — |
| `historical_coverage_bps(asset: Address, max_age: u32, as_of_ledger: u32)` | — | `Option<u128>` (coverage as the figures posted by `as_of_ledger` gave it; `None` outside the `max_age`-ledger window) | — | — |
| `reporter_contribution_bps(sac: Address, reporter: Address)` | — | `Option<u32>` (the reporter's share of all counting reserves, in basis points) | — | — |
| `reporter_last_post(reporter: Address, asset: Address)` | — | `Option<u64>` (the ledger timestamp of that reporter's most recent post for the asset) | — | — |
| `asset_reporter_pairs(cursor: Option<u32>, limit: u32)` | — | `Vec<(Address, Address)>` (up to `MAX_PAIRS_PER_CALL = 50` (asset, reporter) pairs) | — | — |
| `coverage(sac, min_tier: Tier)` | — | `Option<Coverage>` | — | — |
| `is_covered(sac, min_bps: u32, max_age: u64, min_tier: Tier)` | — | `bool` | — | — |
| `sign_coverage(asset: Address, min_bps: u32, max_age: u64, min_tier: Tier)` | — | `Bytes` | — | — |

| `set_ttl_grace(grace_ledgers: u32)` | admin | `()` | — | `ttl_grace_updated grace_ledgers` |
| `ttl_grace()` | — | `u32` | — | — |
| `set_max_coverage_bps(max_coverage_bps: u32)` | admin | `()` | — | `max_coverage_bps_updated max_coverage_bps` |
| `max_coverage_bps()` | — | `u32` | — | — |
| `is_covered(sac, min_bps: u32, max_age: u64, min_tier: Tier)` | — | `bool` | `Paused` | — |
| `is_covered_at(sac, min_bps: u32, max_age: u64, min_tier: Tier, as_of_ledger: u32)` | — | `bool` | `FutureLedger`, `Paused` | — |
| `coverage_status(sac, min_bps: u32, max_age: u64, min_tier: Tier)` | — | `CoverageStatus` | — | — |
| `get_coverage_snapshot(sac, as_of_ledger: u32)` | — | `Option<Coverage>` (the ratio as it stood at that ledger) | `FutureLedger` | — |
| `set_min_doc_uri_len(min_len: u32)` | admin | `()` | `InvalidUri` (above `MAX_URI_LEN`) | — |
| `min_doc_uri_len()` | — | `u32` (`0` when the floor is disabled) | — | — |
| `pause()` / `unpause()` | admin | `()` | — | `paused` / `unpaused` `by` |
| `is_paused()` | — | `bool` | — | — |
| `enable_native_supply(sac, token: Address)` | admin | `()` | `AssetNotListed` | `native_supply_enabled {sac} token` |
| `native_supply_token(sac)` | — | `Option<Address>` | — | — |
| `set_supply_feed(sac: Address, feed_key: String)` | admin | `()` | `AssetNotListed`, `InvalidFeedKey` | `supply_feed_set {sac} feed_key` |
| `clear_supply_feed(sac: Address)` | admin | `()` | `AssetNotListed` | `supply_feed_cleared {sac}` |
| `get_supply_feed(sac: Address)` | — | `Option<String>` | — | — |
| `set_report_rate_limit(rate_limit_seconds: u64)` | admin | `()` | — | `report_rate_limit_set rate_limit_seconds` |
| `report_rate_limit()` | — | `u64` | — | — |
| `alias_asset(old: Address, new: Address)` | admin | `()` | `AssetNotListed` (either SAC unlisted), `SelfAlias` | `asset_aliased {old, new}` |
| `retire_asset(old: Address, replacement: Address)` | admin | `()` | `AssetNotListed` (either SAC unlisted), `SelfAlias`, `AlreadyRetired` | `asset_retired {old} replacement` |
| `successor_of(asset: Address)` | — | `Option<Address>` | — | — |
| `is_retired(asset: Address)` | — | `bool` | — | — |
| `retired_at(asset: Address)` | — | `Option<u64>` | — | — |
| `get_alias(asset: Address)` | — | `Option<Address>` | — | — || `registry()` / `admin()` | — | `Address` | — | — |
| `set_ttl_grace(grace_ledgers: u32)` | admin | `()` | — | `ttl_grace_updated grace_ledgers` |
| `ttl_grace()` | — | `u32` | — | — |
| `asset_count()` | — | `u32` (number of listed assets) | — | — |
| `set_asset_tag(sac: Address, tag: AssetTag)` | admin | `()` | `AssetNotListed` | `asset_tagged {sac} tag` |
| `get_asset_tag(sac: Address)` | — | `Option<AssetTag>` | — | — |
| `set_coverage_hook(hook: Option<Address>)` | admin | `()` | — | `coverage_hook_set hook` |
| `coverage_hook()` | — | `Option<Address>` | — | — |
| `registry()` / `admin()` | — | `Address` | — | — |
| `transfer_admin(new_admin)` | admin and new_admin | `()` | — | `admin_transferred` |
| `propose_upgrade(wasm_hash: BytesN<32>)` | admin | `()` | — | `upgrade_proposed {wasm_hash} executable_at_ledger` |
| `execute_upgrade()` | admin | `()` | `UpgradeNotProposed`, `UpgradeDelayNotElapsed` | `upgrade_executed {wasm_hash}` |
| `cancel_upgrade()` | admin | `()` | `UpgradeNotProposed` | `upgrade_cancelled {wasm_hash}` |
| `pending_upgrade()` | — | `Option<PendingUpgrade>` | — | — |
| `version()` | — | `u32` | — | — |

Rules:

- `list_asset` only accepts a genuine Stellar Asset Contract (the address's
  executable must be the built-in asset contract). The SAC's `name()` is
  `CODE:ISSUER`; the code and issuer are parsed from it, so nobody can list a
  look-alike token under a real issuer's name. Native XLM (`name() ==
  "native"`) is rejected: it has no issuer and no reserves.
- `post_reserve` tier resolution: if `reporter == asset.issuer` the tier is
  `IssuerSigned` (the classic issuer account signs the Soroban auth entry).
  If a delegate is set for the asset via `set_issuer_delegate` and
  `reporter == delegate`, the tier is also `IssuerSigned`. Otherwise the
  registry role decides: `Auditor → AuditorSigned`, `Transcriber →
  Transcribed`. A `SupplyPoster` or unknown address gets `NotReporter`.
  The report's `reporter` field records the delegate's address when a delegate
  posts; consumers infer `IssuerSigned` from the tier and that the reporter is
  the delegate, not the issuer itself.
- `set_issuer_delegate` needs the asset's issuer account to authorise, so only
  the issuer can appoint, replace or clear its delegate. There is at most one
  delegate per asset; setting a new one replaces the old.
- `version()` returns the contract's `VERSION` constant, raised on every
  behavioural change. The wasm also carries `description` and `repository`
  entries in its contract metadata.
- Supply snapshots must move forward: `ledger` strictly greater than the stored
  one and not greater than the current ledger. Reports per tier must move
  forward per reporter: `as_of` strictly greater than that reporter's stored
  report at that tier, and not in the future. Another reporter's report at the
  same tier does not make a figure stale.
- Before accepting a supply snapshot, `post_supply` verifies that the poster
  still has at least the reporter registry's configured native XLM balance.
- A supply snapshot's `ledger` must be no more than 720 ledgers behind the
  current ledger. This is approximately one hour at Stellar's usual five
  seconds per ledger; the sequence-number bound avoids treating a fresh
  submission time as evidence that an old snapshot is fresh. A snapshot
  exactly 720 ledgers behind is accepted.
- `can_post_report` is a read-only pre-flight for `post_reserve`. It runs
  the checks that depend only on the reporter and the asset, in the same
  order and with the same errors: `Paused`, `AssetNotListed`, `NotReporter`
  (tier resolution), then `TooManyReporters` (counting only slots that
  `post_reserve` would not reclaim). It writes no storage and extends no TTL.
  Checks that depend on the figure itself (`InvalidAmount`, `InvalidUri`,
  `FutureTimestamp`, `StaleReport`, `ImplausibleAmount`) are not covered,
  so `Ok(())` means the reporter may post to the asset, not that any given
  figure will be accepted.
- `reporter_contribution_bps` is `floor(own * 10_000 / total)`, where `total`
  sums one figure per reporter: the freshest of their counting, undisputed
  figures, ties to the stronger tier. Supply divides every reporter's coverage
  alike, so it cancels out and is not read. It measures concentration among
  reporters; `coverage` still judges the asset by one report, not by this sum.
  There is no freshness bound. A registered alias is followed, at most one
  hop. `None` when the reporter has no such figure, or when `total` is zero or
  overflows `i128`. Rounding down means shares can sum to just under `10_000`.
- `retract_reserve` resolves the reporter's tier exactly as `post_reserve`
  does, then removes only that reporter's stored report at that tier. If no
  such report exists, it fails with `NoReportToRetract`. Retraction frees the
  reporter's slot at that tier, and coverage falls back to the next qualifying
  report or returns `None`. The `reserve_retracted` event preserves the
  removed report's identity and `as_of`; history remains off-chain in events.
- Each tier holds reports from at most `MAX_REPORTERS_PER_TIER = 4` reporters
  per asset. When a reporter with no report at a tier posts to a full tier,
  `post_reserve` first drops the entries whose reporter no longer counts
  (revoked, or moved to another role), report and index entry both; if the
  tier is still full it fails with `TooManyReporters`. A maintainer frees a
  slot by revoking a reporter. The cap bounds what `coverage` reads, and so
  what every `is_covered` caller pays.
- On top of the per-tier caps, `post_reserve` enforces the registry's cap on
  how many reporters one asset may hold. A reporter new to the asset -- no
  stored report for it at any tier -- is refused with
  `TooManyReportersPerAsset` when the asset already holds
  `reporter-registry.max_reporters()` distinct reporters. Before failing, the
  ledger drops the entries of reporters who no longer count at every tier. The
  cap counts reporters, not entries: a reporter whose role changed and who now
  posts at a new tier keeps their slot, and the asset's issuer occupies one
  like anyone else. A v0.1 `Report(sac, tier)` entry counts until its tier is
  migrated. When both caps apply, `TooManyReporters` (the tier) is checked
  first. The setting defaults to `DEFAULT_MAX_REPORTERS_PER_ASSET = 20`, above
  the twelve entries the per-tier caps allow (four at each of three tiers), so
  it only binds once an admin lowers it. It is the knob for bounding how many
  figures `get_reports` walks.
- `post_reserve` rejects a figure whose coverage against the stored supply
  would fall outside `MIN_PLAUSIBLE_BPS = 1` (0.01%) to
  `MAX_PLAUSIBLE_BPS = 1_000_000` (10,000%), with `ImplausibleAmount`. Amounts
  are in the asset's smallest unit, so a reporter who types whole units posts a
  figure 10,000,000 times too small and the asset reads as uncovered; that is
  indistinguishable from a real collapse, which makes it worth refusing rather
  than publishing. The check is skipped when there is no supply snapshot to
  judge against, or when the stored supply is zero.
  `amount == 0` is always allowed: no reserves at all is a statement the
  protocol exists to be able to carry, and unlike a small non-zero figure it
  cannot be the result of a unit slip.
- `post_reserve` refuses a figure whose coverage would exceed the admin-set
  `max_coverage_bps` ceiling with `CoverageAboveCeiling`, after the
  plausibility window check. The default ceiling is `MAX_PLAUSIBLE_BPS`, so an
  unconfigured ledger accepts anything the window allows. Lowering the
  ceiling changes no stored figure; it only governs new reports. Ceilings
  cannot make a report valid where `ImplausibleAmount` already refuses it.

- `coverage(sac, min_tier)` picks, among the stored reports at tiers
  `>= min_tier` that count, the one with the latest `as_of`. Ties go to the
  higher tier, then to the reporter who first posted at that tier. It returns
  `None` if there is no supply snapshot or no qualifying report.
- `set_ttl_grace` publishes how many ledgers past `max_age` the operator
  considers a figure still usable, and `ttl_grace` reads it back (`0` when
  unset). It is advisory, for consumers that read `Stale` from
  `coverage_status`; it never changes what `is_covered` or `coverage_status`
  answer.
- `coverage` returns
  `None` if there is no supply figure or no qualifying report. The supply
  figure is the latest snapshot, or the token's `total_supply()` when the
  asset has opted in to a native supply source (see below).
- `is_covered` is true only if `coverage` is `Some`, both the supply figure
  and the report are no older than `max_age` seconds, and `bps >= min_bps`.
- `sign_coverage(asset, min_bps, max_age, min_tier)` evaluates
  `is_covered(asset, min_bps, max_age, min_tier)` and returns a compact,
  domain-separated SHA-256-authenticated binary attestation (`Bytes`) encoding
  the asset, policy parameters, boolean result, ledger sequence, ledger
  timestamp, and ledger contract address so a third party can verify the
  payload off-chain without an RPC call via `plimsoll_types::attestation`.

### Coverage attestation proof format (v1)

All multi-byte integers are big-endian.

| Offset | Size | Field | Encoding |
| --- | --- | --- | --- |
| `0` | 4 | `magic` | ASCII `b"PLMS"` |
| `4` | 1 | `version` | `0x01` |
| `5` | 1 | `covered` | `0x01` if covered, `0x00` otherwise |
| `6` | 4 | `min_bps` | `u32` big-endian |
| `10` | 8 | `max_age` | `u64` big-endian |
| `18` | 4 | `min_tier` | `u32` big-endian (`1` = Transcribed, `2` = IssuerSigned, `3` = AuditorSigned) |
| `22` | 4 | `ledger_sequence` | `u32` big-endian |
| `26` | 8 | `ledger_timestamp` | `u64` big-endian |
| `34` | 2 | `asset_xdr_len` | `u16` big-endian (`N`) |
| `36` | `N` | `asset_xdr` | `asset.to_xdr()` |
| `36 + N` | 2 | `ledger_xdr_len` | `u16` big-endian (`M`) |
| `38 + N` | `M` | `ledger_xdr` | `ledger_contract.to_xdr()` |
| `38 + N + M` | 32 | `digest` | `sha256(b"plimsoll-coverage-attestation-v1" \|\| body)` |

`body` is the exact byte slice `0..(38 + N + M)`. Verification checks the
magic, version, `covered` byte (`0` or `1`), `min_tier` (`1..=3`), XDR-decodes
both addresses, and confirms `digest` matches the domain-separated SHA-256 hash.

  It raises `Paused` rather than answering while the ledger is paused.
  The comparison is **inclusive**: a coverage ratio exactly equal to `min_bps`
  returns `true`. This matters at exact round numbers such as `min_bps = 10_000`
  (100 %): an asset with reserves equal to its circulating supply passes the
  gate.
- `is_covered_at` evaluates the latest stored supply snapshot and the latest
  stored report per reporter as they stood no later than `as_of_ledger`. It
  raises `FutureLedger` when `as_of_ledger` exceeds the executing ledger, and
  raises `Paused` while the ledger is paused. The target ledger's timestamp is
  estimated from the current ledger timestamp and the five-second ledger
  cadence; `max_age` remains in seconds. Historical queries use posted supply
  snapshots, not a live native-supply token. The ledger does not retain prior
  versions of replaced snapshots or reports, so it cannot reconstruct a
  figure that has since been replaced; such a value is excluded if its current
  stored version was posted after `as_of_ledger`. Entries written before this
  query was introduced have no posting-ledger metadata and are eligible only
  for a query at the current ledger.
- `last_updated(asset)` answers when the asset was last reported on: the latest
  `posted_at` across every tier, including a not-yet-migrated v0.1 entry. The
  registry is not consulted, so a figure whose reporter was later revoked still
  counts as a post, and a stale figure answers with when it was posted;
  `get_reports` answers which figures count now. `None` means the asset is
  unlisted or has never been reported on, which is not the same answer as a very
  old post. Like `coverage`, a registered alias is followed.
- `asset_reporter_pairs` and `get_all_latest_reports` walk the pair index the
  same way: assets in listing order, tiers strongest first within an asset,
  first-post order within a tier, one entry per reporter per asset.
  `get_all_latest_reports` carries that reporter's freshest figure (latest
  `as_of`, ties to the stronger tier). Both page with `cursor` (the index of the
  first pair, `0` when absent) and `limit`, capped at `MAX_PAIRS_PER_CALL = 50`;
  an empty page means the cursor is at or past the last pair. Neither consults
  the registry, so a revoked reporter's figure is still listed. A figure that
  exists only as a not-yet-migrated v0.1 entry is listed by neither: the pair
  index is the per-tier reporter index.
- `historical_coverage_bps(asset, max_age, as_of_ledger)` reads the figures
  posted no later than `as_of_ledger` and returns
  `coverage_bps(reserves, supply)` widened to `u128`. The supply snapshot and
  the chosen report (the freshest at `Transcribed` or stronger posted by then)
  must both have been posted at most `max_age` **ledgers** before
  `as_of_ledger`, inclusive — the ledger equivalent of `is_covered`'s seconds.
  It returns `None` when `as_of_ledger` is in the future (the view cannot fail,
  so it answers `None` rather than raising `FutureLedger`), when either side has
  no figure posted by then, or when either is older than `max_age`. The target
  is a ledger, not a timestamp, so no cadence is assumed. Like `is_covered_at`
  it reads the stored figures: replaced and retracted ones are not retained, so
  a ratio they gave cannot be reconstructed here, and the events are the source
  for that.

- `doc_uri` must be 1 to 256 bytes: empty or longer is `InvalidUri`. It must
  also be at least `min_doc_uri_len` bytes, which is `10` by default and
  admin-settable with `set_min_doc_uri_len`; a shorter one is `UriTooShort`.
  `0` disables the floor, and an empty URI is still `InvalidUri`. Values above
  `MAX_URI_LEN = 256` are refused when set, since they would reject every URI
  the contract accepts. The setting lives in instance storage under
  `MinDocUriLen`, and its default lives in code, so a ledger upgraded from
  v0.1 keeps the documented default until an admin changes it.
- `get_coverage_snapshot(sac, as_of_ledger)` returns the `Coverage` that
  `coverage(sac, Tier::Transcribed)` would have reported at that ledger: the
  posted supply snapshot and the freshest counting report whose current stored
  version was posted at or before `as_of_ledger`. It returns `None` when no
  supply snapshot or no report had been posted by then, and raises
  `FutureLedger` for a ledger that has not closed. It writes nothing and
  extends no TTL, so it can be simulated freely; like `is_covered_at` it uses
  the posted snapshot rather than a native supply token, and it follows a
  registered alias chain to the canonical asset.
- `alias_asset(old, new)` creates or replaces the alias mapping `old → new`.
  Both `old` and `new` must be listed assets; `old == new` is rejected with
  `SelfAlias`. Alias chains are followed transitively: `is_covered(old, ...)`
  and `coverage(old, ...)` resolve `old` through `new` and any further alias to
  the canonical asset, up to `ALIAS_MAX_DEPTH = 15` hops. A chain that revisits
  an asset or runs past that ceiling resolves to nothing, and those views then
  report no coverage. The admin may call `alias_asset` a second time with the
  same `old` to point it at a different successor, or to `old` itself (which
  would be rejected with `SelfAlias`; to remove an alias, use a new listing for
  `old`).
- `get_alias(asset)` returns the next hop's address if one has been registered,
  or `None`.
- `canonical_asset(asset)` follows the whole alias chain and returns the asset
  the coverage views actually read, or `asset` itself when it has no alias. It
  traps with `AliasCycle` on a loop and `AliasMaxDepthExceeded` on a chain
  longer than the ceiling, so clients can tell a broken chain from no coverage.
- `post_reserves` submits several reserve reports in one transaction. The
  caller authorises once, then each entry is validated, resolved to a tier
  and stored exactly as `post_reserve` would. Entries run in order, so two
  entries for the same asset and tier must have strictly increasing `as_of`.
  An empty list fails with `EmptyBatch`, and any entry failure reverts the
  whole transaction, so no partial batch is stored. Each stored entry emits
  its own `reserve_posted` event.
- `set_asset_tag` labels a listed asset with an `AssetTag` (stablecoin,
  commodity, fiat, crypto, other). It is admin-gated, requires the asset to be
  listed (`AssetNotListed`), and replaces any previous tag. `get_asset_tag`
  returns `None` for an untagged asset. Tags are metadata only: they never
  change coverage, listing or any gate. An asset listed before the tag system
  existed is simply untagged.
- `set_coverage_hook` registers the one contract the ledger notifies after a
  successful `post_supply`, `post_reserve` or `retract_reserve`, with
  `coverage_changed(asset)`. Passing `None` removes it. The hook is notified
  after the state change and the contract's own event, with a best-effort
  call: if the hook traps or fails, the error is ignored and the post still
  succeeds. The hook can call `is_covered` or `coverage_status` itself with its
  own thresholds. A hook call cannot change the figures the transaction
  wrote. `coverage_hook` returns the registered address, or `None`.

Errors (`LedgerError`): `NotAStellarAsset = 1`, `AlreadyListed = 2`,
`AssetNotListed = 3`, `NotSupplyPoster = 4`,
`NotReporter = 5`, `InvalidAmount = 6`,
`FutureLedger = 7`, `StaleLedger = 8`,
`FutureTimestamp = 9`, `StaleReport = 10`,
`InvalidUri = 11`, `ImplausibleAmount = 12`,
`TooManyReporters = 13`, `UpgradeNotProposed = 14`,
`UpgradeDelayNotElapsed = 15`, `SelfAlias = 16`,
`Paused = 17`, `LedgerTooOld = 18`,
`NoReportToRetract = 19`, `InsufficientStake = 20`,
`TooManyReportersPerAsset = 21`, `UriTooShort = 22`,
`NotAWatcher = 23`, `AlreadyDisputed = 24`,
`DisputeNotFound = 25`, `EmptyBatch = 26`,
`TooManyAssets = 27`, `AlreadyRetired = 28`.
Causes, remedies and the order they are checked in: [ERRORS.md](ERRORS.md#ledgererror).

### Emergency pause

`pause()` and `unpause()` are admin-gated switches for an incident. See [pause.md](pause.md) for what happens to in-flight reports during a pause and how to unpause safely. While the
ledger is paused:

- `post_supply` and `post_reserve` fail with `Paused` before any other check
  except authentication, so no figure is recorded from either side.
- `is_covered` raises `Paused` instead of returning false. A consumer such as
  `covered-vault.deposit` propagates that error, so a pause reads as a pause
  and not as an under-backed asset.
- `coverage`, `coverage_status`, all views and `list_asset` keep working. A
  dashboard can still show the last recorded state, and `coverage_status`
  returns `Paused`.

Both calls are idempotent and publish an event every time: `paused {by}` or
`unpaused {by}`, where `by` is the admin that signed. Keeping `unpause`
non-failing means an admin who is unsure of the current state can still assert
the state they want. The flag lives in instance storage and defaults to false
when absent, so an upgrade from a deployment without it starts unpaused.

### Coverage status

`coverage_status(sac, min_bps, max_age, min_tier)` answers the same question as
`is_covered` with enough detail for a UI, in one call:

| Variant | Meaning |
| --- | --- |
| `Paused` | The ledger is paused. Nothing is being recorded or gated. |
| `Uncovered` | There is no supply figure, no qualifying report, or fresh figures give `bps < min_bps`. |
| `Stale(StaleInfo { last_bps, age_ledgers })` | Figures exist and at least one of supply or report is older than `max_age` seconds. `last_bps` is the ratio they last gave; `age_ledgers` is the age of the older of the two in whole ledgers (seconds divided by the 5-second close time, rounded down). |
| `Covered(CoveredInfo { bps })` | Fresh figures give at least `min_bps`. |

The order is deliberate: paused first, stale second (a stale ratio is not a
verdict on backing), then under-backed, then covered. `age_ledgers` is derived
from the supply snapshot's `ledger` and the report's `as_of` timestamp using
the 5-second ledger close; it is an estimate for display, not a consensus
value. `is_covered` is exactly `CoverageStatus::Covered` while unpaused.

### Native supply source

By default the liability side is a posted snapshot. An asset can opt in to
reading supply directly from a SEP-41 token contract instead:
`enable_native_supply(sac, token)` is admin-gated and requires `sac` to be
listed. It stores the token under `NativeSupply(sac)` and publishes
`native_supply_enabled {sac} token`; `native_supply_token(sac)` returns it.

When the opt-in is set, `coverage`, `is_covered` and `coverage_status` call
`token.total_supply()` and treat the result as a supply figure stamped at the
current ledger and timestamp, so it is always fresh. If the call fails (the
token does not implement SEP-41 `total_supply`, traps, or returns a negative
amount), those functions fall back to the posted `Supply(sac)` snapshot. The
fallback is silent by design: a token that stops answering degrades to the
last published figure rather than making every consumer fail. `post_supply`
is unaffected, so a poster can keep publishing snapshots as a backstop.

The snapshot itself is not deleted when the opt-in is enabled, and
`get_supply` still returns it. `post_reserve`'s plausibility check also keeps
using the posted snapshot: the check exists to catch a reporter's unit slip,
and the native figure is not a statement the reporter made.

### Live supply feed anchor (issue #281)

The chain does not fetch external data. `set_supply_feed(sac, feed_key)` is an
admin-gated anchor that records which external Horizon supply feed key a
listed asset refers to, under persistent `SupplyFeed(sac)`. The key is 1 to
`MAX_SUPPLY_FEED_KEY_LEN = 256` bytes of non-space ASCII graphics; anything
else is refused with `InvalidFeedKey = 29`. An unlisted `sac` fails with
`AssetNotListed`. A later call replaces the key, `clear_supply_feed(sac)`
removes it (idempotently), and `get_supply_feed(sac)` returns the current
anchor or `None`. `batch_delist` removes the anchor with the asset. The anchor
is a reference only: `coverage`, `is_covered`, `post_supply` and
`enable_native_supply` keep using their existing on-chain supply sources.

### Report rate limit per reporter per asset (issue #308)

`set_report_rate_limit(rate_limit_seconds)` is an admin-gated instance setting
(default `0`, disabled, so upgraded deployments are unchanged). It applies to
every `(reporter, asset)` pair independently. When the limit is positive, a
successful `post_reserve` stores the ledger timestamp in
`LastReportAt(reporter, sac)`, and a further `post_reserve` by the same
reporter for the same asset is refused with `RateLimited = 30` until
`now >= last_report_at + rate_limit_seconds`; a post exactly at the boundary
is accepted. Another reporter for the same asset, or the same reporter for a
related asset, is not limited. `can_post_reserve` and `can_post_report` report
the same `RateLimited` error without changing state. The check runs after
`StaleReport` and before `TooManyReporters`.

### Upgrading a v0.1 deployment

The v0.1 ledger stored one report per tier under `Report(sac, tier)`. The
live testnet ledger holds such entries, and the deployed vaults store the
ledger's address in their config with no way to change it, so the ledger is
upgraded in place rather than redeployed.

Upgrade `reporter-registry` before `coverage-ledger`. The ledger asks the
registry for `max_reporters` when a reporter posts for an asset for the first
time, so a ledger running ahead of its registry would fail those calls with a
host error for the missing function. The registry first is safe: it keeps
`role_of`, and until an admin sets a cap it answers the default.

The deployed v0.1 code predates time locks and still exposes the old immediate
`upgrade(wasm_hash)`. Use it once to install this version:

```bash
stellar contract build
HASH=$(stellar contract upload --wasm target/wasm32v1-none/release/coverage_ledger.wasm \
  --source plimsoll-admin --network testnet)
stellar contract invoke --id "$COVERAGE_LEDGER_ID" --source plimsoll-admin --network testnet -- \
  upgrade --wasm_hash "$HASH"
```

Then record `HASH` under `liveWasm.coverageLedger` in
`deployments/testnet.json`. From this version on, every upgrade uses the
two-step flow:

```bash
HASH=$(stellar contract upload --wasm target/wasm32v1-none/release/coverage_ledger.wasm \
  --source plimsoll-admin --network testnet)
stellar contract invoke --id "$COVERAGE_LEDGER_ID" --source plimsoll-admin --network testnet -- \
  propose_upgrade --wasm_hash "$HASH"
# after UPGRADE_DELAY_LEDGERS have closed:
stellar contract invoke --id "$COVERAGE_LEDGER_ID" --source plimsoll-admin --network testnet -- \
  execute_upgrade
```

No migration call is needed. The new code migrates lazily:

- **Reads** treat a legacy `Report(sac, tier)` as one more stored report at
  that tier, from the reporter recorded in it, subject to the same counting
  rule, ordered before the indexed reporters.
- **Writes**: the first `post_reserve` at a tier moves that tier's legacy
  entry, if any, to `ReportBy(sac, tier, reporter)`, makes its reporter the
  first entry of `Reporters(sac, tier)`, and removes the legacy key, before
  applying the staleness and cap rules. A legacy key therefore exists only
  while its tier's index is empty, so nothing is ever counted twice.

- **`protocol_version`.** Reports stored before the field existed, in either
  layout, have no such key. Every read fills it in as `0`. A migrated entry is
  rewritten with that explicit `0`; only a new post gets the current version.

Views that return a `ReserveReport` now include `protocol_version`, so clients
that decode the struct strictly need regenerated bindings. Code from before the
field existed cannot decode a report that carries it: after a rollback, reads
of an asset with such a report fail until the new code is restored.

Contract ids, the coverage and query function signatures, and the existing
event layouts are unchanged, so the indexer, the dashboard and the vaults need
no change. The upgrade entry point changes from `upgrade(wasm_hash)` to
`propose_upgrade` / `execute_upgrade` / `cancel_upgrade`. Rolling back means
proposing and executing the previous hash through the same time lock; entries
that were already migrated would then be invisible to the old code, so a
rollback should be followed by each reporter posting again.

## Addendum: dispute resolution lifecycle

This addendum is normative for how a reserve report is disputed, what a dispute
does to coverage, and how it ends. There are **two independent mechanisms**.
They share the function name `dispute_report` and the event name
`report_disputed`, but not state: neither contract reads the other's disputes.

| | coverage-ledger | reporter-registry |
| --- | --- | --- |
| Identifies a report by | `(sac, as_of)` | `report_id: BytesN<32>`, opaque to the contract |
| Who may dispute | an address with `Role::Watcher` | any address that authorises the call |
| Disputes needed | one | `dispute_quorum()` distinct addresses (default `1`) |
| Effect on coverage | the report stops counting at once | none |
| Ends by | admin `resolve_dispute` | quorum, or the holding period running out |

Only the coverage-ledger mechanism changes what `coverage` and `is_covered`
answer. The registry's is a record for readers to act on.

### Ledger disputes: states

```text
              dispute_report (watcher)
  Undisputed ---------------------------> Held
      ^                                    |
      |                                    | sequence > hold_until_ledger
      |                                    v
      +------------------------------- Delisted
            resolve_dispute (admin), from Held or Delisted
```

| State | Stored `Dispute(sac, as_of)` | Report counts |
| --- | --- | --- |
| Undisputed | absent | yes, if its reporter is entitled to its tier |
| Held | present, `sequence <= hold_until_ledger` | no |
| Delisted | present, `sequence > hold_until_ledger` | no |

Held and Delisted differ only in what a reader should conclude: the admin is
still expected to act, or the window to do so has passed. The contract
stores no state field and emits no event when the hold runs out; readers
compare `hold_until_ledger` from `get_dispute_status` with the current ledger.
**Expiry of the hold never restores a report.**

### Ledger disputes: transitions

**Open.** `dispute_report(watcher, sac, as_of)`

1. `watcher` authorises the call.
2. `sac` must be listed (`AssetNotListed`).
3. `watcher` must hold `Role::Watcher` in the registry (`NotAWatcher`).
4. `(sac, as_of)` must have no dispute (`AlreadyDisputed`).
5. The ledger stores `DisputeRecord { disputer, hold_until_ledger }`, where
   `hold_until_ledger = sequence + get_dispute_hold()`, saturating, and emits
   `report_disputed {sac, as_of} disputer, hold_until_ledger`.

**Resolve.** `resolve_dispute(sac, as_of)`

1. The admin authorises the call.
2. A dispute must exist (`DisputeNotFound`).
3. The ledger deletes the record and emits `dispute_resolved {sac, as_of}`. The
   report counts again from that ledger on, if its reporter is still entitled
   to its tier.

Resolving therefore always means "the dispute is dismissed". To uphold one, the
admin leaves the record in place, and may also `revoke` the reporter.

**Configure.** `set_dispute_hold(n)` is admin-only and sets the hold in ledgers
(default `DAY_IN_LEDGERS`). It applies to disputes opened afterwards; an open
dispute keeps its `hold_until_ledger`. With `n = 0` a dispute is Delisted from
the next ledger.

### Ledger disputes: rules

- **Effect on coverage.** A disputed report is skipped wherever the ledger
  picks the report that counts, so `coverage` and `is_covered` fall back to
  the next freshest counting report, or answer as if there were none.
  `get_reports` and `get_all_reports` still list it; readers that need to
  exclude it check `get_dispute_status`.
- **The key has no reporter or tier.** A dispute on `(sac, as_of)` covers every
  report for that asset with that `as_of`, whoever posted it.
- **The report need not exist.** `dispute_report` does not look for a report at
  `as_of`, so a dispute can precede the report it stops.
- **A new report is not disputed.** The reporter can post a corrected figure
  with a later `as_of`, which counts immediately. The old dispute stays with
  the old `as_of`.
- **Retraction** removes the report and leaves the dispute record.
- **The disputer is fixed.** Revoking the watcher does not withdraw a dispute,
  and a watcher cannot withdraw their own; only the admin ends one.
- **Pause** does not block either transition.

### Registry disputes

`dispute_report(watcher, report_id)` records `watcher` against `report_id`. The
first dispute creates `DisputeRecord { report_id, watchers, opened_at, status:
Held }`. The holding period is `DISPUTE_HOLDING_PERIOD_SECS = 86_400` seconds
from `opened_at`, inclusive, and is not configurable.

| From | Call | To |
| --- | --- | --- |
| no record | first dispute, quorum above `1` | `Held` |
| no record | first dispute, quorum `1` | `Rejected` |
| `Held` | distinct address, count below quorum | `Held` |
| `Held` | distinct address, count reaches quorum | `Rejected` |
| `Held` | address already recorded | refused, `DuplicateDispute` |
| `Held` | after the holding period | refused, `HoldingPeriodElapsed` |
| `Rejected` | any | refused, `DisputeAlreadyRejected` |

Every accepted dispute emits `report_disputed {report_id} watcher,
dispute_count`; the one that reaches quorum then emits `report_rejected
{report_id} dispute_count`. `Rejected` is terminal. A record still `Held` when
the period ends stays `Held` permanently: that `report_id` can be neither
rejected nor disputed afresh. The quorum is read at each dispute, so
`set_dispute_quorum` affects open records at their next dispute and never
changes a status by itself.

The contract does not check `Role::Watcher` here, nor that `report_id` names a
real report. Readers should weigh `watchers` accordingly.

### What disputes do not do

- They do not move or slash stake, and do not change a reporter's role.
- They do not change the reputation score. The ledger reports `+1` for an
  accepted post and `-1` for a retraction, and nothing for a dispute.
- They do not cover supply figures; see
  [Out of scope](#out-of-scope-for-v01).


## covered-vault (reference consumer)

A deposit vault for one asset that refuses deposits while the asset is not
covered. Withdrawals are never gated on coverage, but a withdrawal above the
configured threshold also needs the approver, and when the admin has set a
withdrawal delay a withdrawal must be requested before it can be executed.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `Admin` | instance | `Address` |
| `PendingAdmin` | instance | `Address` proposed by `propose_admin` (absent means none) |
| `Config` | instance | `VaultConfig` |
| `Paused` | instance | `bool` (absent means not paused) |
| `WithdrawalDelay` | instance | `u64` seconds (absent means no delay) |
| `Fee` | instance | `u32` basis points and the recipient (absent means no fee) |
| `CoverageFloor` | instance | `u32` basis points below which the vault reads at risk (absent means none) |
| `AtRisk` | instance | `bool`: the last computed at-risk state |
| `ReserveWhitelistEnabled` | instance | `bool` (absent means off) |
| `EmergencyWithdrawal` | instance | `EmergencyWithdrawal`: the one time-locked withdrawal awaiting execution (absent means none) |
| `ReserveSnapshots` | instance | `Vec<ReserveSnapshot>`: the snapshot ring, oldest first |
| `WithdrawalQueue` | instance | `Vec<(Address, i128, u32)>`: queued requests |
| `Balance(Address)` | persistent | `i128` |
| `PendingWithdrawal(Address)` | persistent | `PendingWithdrawal`: amount and the timestamp it becomes available |
| `ApprovedReserve(Address)` | persistent | present when the asset is an approved reserve denomination |
| `Lock(Address)` | persistent | `u64`: timestamp until which the account's stake is locked |

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `__constructor(admin: Address, ledger: Address, asset: Address, min_bps: u32, max_age: u64, min_tier: Tier, approver: Address, large_withdrawal_threshold: i128)` | — | — | `InvalidThreshold` | — |
| `deposit(from: Address, amount: i128)` | from | `i128` new balance | `InvalidAmount`, `NotCovered`, `ReserveAssetNotApproved`, `Paused` | `deposited {from} amount, balance_after`, `coverage_dropped {asset}` |
| `withdraw(to: Address, amount: i128)` | to, and the approver when `amount > large_withdrawal_threshold` | `i128` new balance | `InvalidAmount`, `InsufficientBalance`, `StakeLocked`, `Paused` | `withdrawn {to} amount, balance_after` |
| `request_withdraw(to: Address, amount: i128)` | to | `u64 available_at` | `InvalidAmount`, `InsufficientBalance`, `InvalidDelay`, `Paused` | `withdrawal_queued {to} amount, available_at` |
| `execute_withdraw(to: Address)` | to | `i128` new balance | `NoPendingWithdrawal`, `WithdrawalDelayNotElapsed`, `InsufficientBalance`, `StakeLocked`, `Paused` | `withdrawn {to} amount, balance_after` |
| `set_withdrawal_delay(delay_seconds: u64)` | admin | `()` | `InvalidDelay` | — |
| `withdrawal_delay_seconds()` | — | `u64` | — | — |
| `set_withdrawal_tiers(small_delay: u64, large_delay: u64)` | admin | `()` | `InvalidDelay` | `withdrawal_tiers_set small_delay, large_delay` |
| `withdrawal_delays()` | — | `(u64, u64)` | — | — |
| `balance(of: Address)` | — | `i128` | — | — |
| `config()` | — | `VaultConfig` | — | — |
| `version()` | — | `u32` | — | — |
| `can_deposit()` | — | `bool` | — | — |
| `simulate_coverage(proposed_reserve: i128)` | — | `u128` | — | — |
| `health_score()` | — | `Option<u32>` | — | — |
| `set_approved_reserve(asset: Address, approved: bool)` | admin | `bool` (whether the set changed) | — | `approved_reserve_set {asset} approved` |
| `is_approved_reserve(asset: Address)` | — | `bool` (an approved denomination, whether or not the whitelist currently gates deposits) | — | — |
| `set_reserve_whitelist_enabled(enabled: bool)` | admin | `()` | — | `reserve_whitelist_enabled_set enabled` |
| `reserve_whitelist_enabled()` | — | `bool` | — | — |
| `record_reserve_snapshot()` | — | `ReserveSnapshot` | — | `reserve_snapshot_recorded ledger, reserves, supply, coverage_bps` |
| `reserve_snapshot_at(ledger: u32)` | — | `Option<ReserveSnapshot>` | — | — |
| `latest_reserve_snapshot()` | — | `Option<ReserveSnapshot>` | — | — |
| `reserve_snapshots()` | — | `Vec<ReserveSnapshot>` (oldest first) | — | — |
| `get_audit_log(start: u64, limit: u32)` | — | `Vec<AuditEntry>` | — | — |
| `audit_log_count()` | — | `u64` | — | — |
| `set_coverage_floor(floor_bps: u32)` | admin | `()` | `InvalidCoverageFloor` | `coverage_floor_set floor_bps` |
| `coverage_floor_bps()` | — | `u32` | — | — |
| `is_at_risk()` | — | `bool` | — | — |
| `sync_at_risk()` | — | `bool` | — | `at_risk_changed at_risk` |
| `admin()` | — | `Address` | — | — |
| `pending_admin()` | — | `Option<Address>` | — | — |
| `propose_admin(new_admin: Address)` | admin | `()` | — | `vault_admin_proposed {new_admin}` |
| `accept_admin()` | pending admin | `()` | `NoPendingAdmin` | `vault_admin_transferred {old_admin, new_admin}` |
| `update_thresholds(min_bps: u32, max_age: u64, min_tier: Tier)` | admin | `()` | — | `thresholds_updated old_min_bps, old_max_age, old_min_tier, new_min_bps, new_max_age, new_min_tier` |
| `lock_stake(account: Address, duration_secs: u64)` | ledger admin | `()` | `InvalidLockDuration` | `stake_locked {account} until` |
| `unlock_stake(account: Address)` | ledger admin | `()` | `NotLocked` | `stake_unlocked {account}` |
| `stake_lock_until(account: Address)` | — | `Option<u64>` | — | — |
| `is_stake_locked(account: Address)` | — | `bool` | — | — |
| `propose_emergency_withdrawal(owner: Address, to: Address, amount: i128)` | admin | `u64` (unlock timestamp) | `InvalidAmount`, `EmergencyWithdrawalPending`, `InsufficientBalance`, `InvalidDelay` | `emergency_withdrawal_proposed {owner, to} amount, unlock_at` |
| `execute_emergency_withdrawal()` | admin | `i128` (owner's balance afterwards) | `NoEmergencyWithdrawal`, `EmergencyLocked`, `InsufficientBalance` | `emergency_withdrawal_executed {owner, to} amount` |
| `cancel_emergency_withdrawal()` | admin | `()` | `NoEmergencyWithdrawal` | `emergency_withdrawal_cancelled {owner}` |
| `pending_emergency_withdrawal()` | — | `Option<EmergencyWithdrawal>` | — | — |
| `pause()` | admin | `()` | `Paused` | `paused {by}` |
| `unpause()` | admin | `()` | — | `unpaused {by}` |
| `is_paused()` | — | `bool` | — | — |

`can_deposit()` returns true exactly when a positive deposit would pass the
coverage gate (`is_covered` returns `Covered`). A front end can call it to
show whether the vault is open without simulating a deposit and reading a
`NotCovered` failure.

`update_thresholds` replaces the stored `min_bps`, `max_age`, and `min_tier` in
one atomic call. The admin's auth is required. Existing deposits are unaffected;
only future deposit attempts see the new thresholds.

`request_withdraw` replaces any existing request for the same address and
restarts its delay. It checks the current balance, stores the requested amount
and `available_at = current timestamp + withdrawal_delay_seconds`, then emits
`withdrawal_queued`. `execute_withdraw` requires the owner's auth, fails until
the request's `available_at`, then removes the request, transfers the tokens,
updates the balance, and emits `withdrawn`. A delay of zero is valid but still
uses the two calls. The deployer supplies the vault admin as the `admin` constructor argument.
`set_withdrawal_delay` requires that address's auth and fails with
`InvalidDelay` if adding the delay to the current timestamp overflows `u64`;
changing the delay affects newly queued withdrawals and does not change an
existing request's `available_at`.
| `admin()` | — | `Address` | — | — |
| `can_deposit()` | — | `bool` | — | — |
| `update_thresholds(min_bps: u32, max_age: u64, min_tier: Tier)` | admin | `()` | — | `thresholds_updated old_min_bps, old_max_age, old_min_tier, new_min_bps, new_max_age, new_min_tier` |

`can_deposit()` returns true exactly when a positive deposit would pass the
coverage gate (`is_covered` returns `Covered`). A front end can call it to
show whether the vault is open without simulating a deposit and reading a
`NotCovered` failure.

`update_thresholds` replaces the stored `min_bps`, `max_age`, and `min_tier` in
one atomic call. The admin's auth is required. Existing deposits are unaffected;
only future deposit attempts see the new thresholds.

`simulate_coverage(proposed_reserve)` is a pure view function (no vault state
writes) that reads the current on-chain supply and qualifying reserves from the
configured `coverage-ledger` and returns the resulting `coverage_bps` (as
`u128`) if `proposed_reserve` were added to the current reserves.
`withdraw` always requires `to` authorization. When `amount` is strictly
greater than `large_withdrawal_threshold`, it also requires authorization from
the configured `approver`; an amount equal to the threshold needs only `to`.
The threshold must be non-negative. Withdrawals remain available regardless
of coverage status.

`deposit` publishes `deposited` once the balance is written, then asks
`is_covered` again with the same config and publishes `coverage_dropped
{asset}` if that post-deposit answer is `false`. The second read is fresh
rather than the answer the gate used, so the event reports the coverage of the
vault's post-deposit state and a keeper watching for it can restate reserves.
A deposit writes no supply snapshot and no report, so on a ledger that behaves
as this document specifies the two reads agree and the event is not published;
it fires when the ledger's answer changes between the gate and the post-deposit
read — a later ledger version whose `is_covered` depends on live state, for
instance — which is exactly the case a keeper would otherwise miss. It costs
one cross-contract call per successful deposit.

A refused deposit publishes nothing at all: the `NotCovered` error rolls the
transaction back, and a rolled-back transaction keeps no events. A keeper
therefore cannot learn about a coverage drop from a refused deposit, only from
the `coverage_dropped` event on one that succeeds, or from `can_deposit()`.

`set_withdrawal_tiers(small_delay, large_delay)` stores a fast delay for
withdrawals at or below `large_withdrawal_threshold` and a slow delay for
withdrawals above it. `small_delay` must not exceed `large_delay`, and neither
may overflow the current timestamp; otherwise `InvalidDelay` is raised. Calling
`set_withdrawal_delay` clears the tier overrides, and `withdrawal_delays()`
returns the effective `(small_delay, large_delay)` pair.

Errors (`VaultError`): `InvalidAmount = 1`, `NotCovered = 2`,
`InsufficientBalance = 3`, `InvalidThreshold = 4`,
`NoPendingWithdrawal = 5`, `WithdrawalDelayNotElapsed = 6`,
`NoPendingAdmin = 7`, `InvalidDelay = 8`. Causes and remedies, and the
asset-contract errors a vault call can surface: [ERRORS.md](ERRORS.md#vaulterror).

### Emergency withdrawal override (issue #248)

A vault admin needs a way to move a depositor's funds out in an incident --
a compromised depositor key, a frozen asset, a wind-down -- without the
normal coverage gate and withdrawal approver standing in the way. Giving the
admin that power outright would make them a custodian, so it is time-locked
instead.

`propose_emergency_withdrawal` records one pending withdrawal and returns the
timestamp at which it may run: always `EMERGENCY_WITHDRAWAL_DELAY_SECS`
(48 hours) ahead. The delay is a constant, not a setting, so an admin cannot
shorten the window on the withdrawal they are about to make. Only one may be
pending at a time, so the withdrawal depositors were told about by
`emergency_withdrawal_proposed` is the one that runs, and
`cancel_emergency_withdrawal` abandons it.

`execute_emergency_withdrawal` rechecks the balance before transferring: a
withdrawal the owner has since spent down through the normal path cannot
overdraw them. It is deliberately **not** gated on the pause, because an
incident is exactly when this path is needed; the 48-hour notice, not the
vault's operating state, is what protects depositors.

### Audit log

The vault keeps an append-only log of its mutations in persistent storage. No
function updates or removes an entry. `AuditEntry` holds `seq` (from 0),
`action`, `actor`, `amount` (0 when no asset amount applies) and `timestamp`.

Actions: `Initialized`, `ThresholdsUpdated`, `Deposit`, `WithdrawalRequested`,
`WithdrawalExecuted`, `WithdrawalQueued`, `WithdrawalDelaySet`,
`AdminProposed`, `AdminTransferred`. A call that fails records nothing.

- `get_audit_log(start: u64, limit: u32) -> Vec<AuditEntry>`: oldest first,
  at most 50 entries. No auth.
- `audit_log_count() -> u64`: entries written so far. No auth.

### Delta reporting, reserve whitelist and reserve snapshots (issues #297, #307, #280)

`post_reserve_delta(reporter, sac, delta, as_of, doc_hash, doc_uri)` restates
the reporter's own latest figure at the tier they speak at now by a signed
`delta`, instead of resubmitting the whole amount. The resulting figure goes
through every `post_reserve` check (tier, plausibility, staleness, reporter
caps, document floor) and is stored as a full `ReserveReport`, emitting
`reserve_posted` with the resulting amount followed by
`reserve_delta_posted {sac, tier} delta, amount_after, reporter, as_of`.
`delta == 0`, a result below zero, and overflow are `InvalidAmount`; a
reporter with no stored figure at their current tier (including after a role
change) gets `NoPreviousReport = 29` and must post a full figure first. The
document attests the resulting figure, not just the change.

The covered vault gains an opt-in reserve denomination whitelist.
`set_approved_reserve(asset, approved)` (admin, idempotent, returning
whether the set changed) maintains the approved set;
`set_reserve_whitelist_enabled(bool)` (admin) turns enforcement on. It is off
by default, including on vaults deployed before it existed, so enabling it is
the deliberate step that starts refusing deposits whose configured asset is
not approved, with `ReserveAssetNotApproved = 9`. Removal never affects
existing balances or withdrawals. `can_deposit()` reflects the whitelist as
well as coverage. Events: `reserve_approval_changed {asset} approved`,
`reserve_whitelist_toggled enabled`.

For auditors, the vault records reserve snapshots: `ReserveSnapshot { asset,
total_reserves, ledger, timestamp }`, where `total_reserves` is the vault's
whole token balance. Deposits and withdrawals record one automatically;
`record_reserve_snapshot()` (admin) records one on demand. Storage is a
bounded ring of the most recent `MAX_RESERVE_SNAPSHOTS = 32` ledgers (a second
record in one ledger replaces the first), emitting
`reserve_snapshot_recorded {asset} total_reserves, ledger`.
`reserve_snapshot_at(ledger)` returns the snapshot recorded at or before that
ledger, or `None` when the ring holds nothing that old;
`latest_reserve_snapshot()` reads the newest entry. Soroban
cannot reconstruct state at a past ledger, so snapshots answer only from when
this feature was deployed and only for retained ledgers; older history lives
in events, off-chain. Both contracts' `version()` is now 2.

The vault has an admin, set in the constructor, who configures the coverage
fee. `set_fee(fee_bps, recipient)` stores the fee in basis points and the
address that receives it; `MAX_FEE_BPS = 1_000` (10%) is the ceiling, and a
larger value fails with `InvalidFee`. Both values are stored together. A
vault that never called `set_fee` takes no fee and has no recipient; a rate
of `0` takes no fee and leaves the last recipient stored. `fee_bps()` and
`fee_recipient()` are public views.

On a successful `deposit`, the vault takes
`fee = amount * fee_bps / 10_000` (rounded down) from the deposited amount and
sends it from the vault to the recipient in the same transaction. The
depositor is credited with `amount - fee`, while `deposited {from} amount`
records the gross amount transferred in, unchanged from before the fee
existed. When `fee > 0` the vault also publishes
`fee_charged {from, recipient} fee, net`, where `net = amount - fee`, so an
indexer can reconcile the two figures without knowing the current rate. A fee
that rounds down to zero publishes no `fee_charged` event. The coverage gate
is checked on the gross amount, exactly as before.

Errors (`VaultError`): `InvalidAmount = 1`, `NotCovered = 2`,
`InsufficientBalance = 3`, `InvalidFee = 4`. Causes and remedies, and the
asset-contract errors a vault call can surface:
[ERRORS.md](ERRORS.md#vaulterror).

## User flow → function map

| Step in the product | Function |
| --- | --- |
| Anyone adds an asset to the dashboard | `coverage-ledger.list_asset` |
| Indexer posts circulating supply every N minutes | `coverage-ledger.post_supply` |
| Issuer publishes monthly reserve figure | `coverage-ledger.post_reserve` (issuer account) |
| Auditor publishes attestation | `coverage-ledger.post_reserve` (auditor) |
| Volunteer copies a figure from a PDF report | `coverage-ledger.post_reserve` (transcriber) |
| Front end checks a reporter may post before asking them to sign | `coverage-ledger.can_post_report` |
| Reporter sets a human-readable name shown by the dashboard | `reporter-registry.set_reporter_name`, `get_reporter_name` |
| Reporter commits to metadata pinned on IPFS; a reader checks a fetched copy | `reporter-registry.set_reporter_metadata_hash`, `verify_reporter_metadata` |
| Maintainer onboards an auditor / transcriber / poster | `reporter-registry.set_reporter` |
| Supply poster self-registers | `reporter-registry.register_reporter` (minimum XLM balance required) |
| Maintainer onboards several reporters at once | `reporter-registry.batch_register` |
| Maintainer caps how many reporters an asset may hold | `reporter-registry.set_max_reporters` |
| Maintainer removes a bad actor | `reporter-registry.revoke` (their reports stop counting at once) |
| Dashboard shows ratio and freshness | `coverage-ledger.coverage`, `get_supply`, `get_reports` |
| Dashboard shows how concentrated an asset's reporting is | `coverage-ledger.reporter_contribution_bps` |
| Lending pool refuses an under-backed asset | `coverage-ledger.is_covered` (see `covered-vault`) |
| Front end shows whether the vault is taking deposits | `covered-vault.can_deposit` |
| Keeper restates reserves after the vault reports a coverage drop | `covered-vault.deposit` (emits `coverage_dropped`) |

## Out of scope for v0.1

- Listing a Soroban-native SEP-41 token as an asset. Its supply can be read
  through `enable_native_supply`, but `list_asset` still accepts only a
  Stellar Asset Contract, because the issuer and code come from the SAC name.
- On-chain dispute of supply figures. Watchers recompute off-chain; disputes
  are tracked as an open issue.
- Zero-knowledge proof of individual holder inclusion.

## Reserve quality weighting, key rotation, and vault accounting

These rules extend the `coverage-ledger`, `reporter-registry`, and
`covered-vault` behavior above.

### Weighted reserve coverage (issue #311)

The ledger continues to select the freshest counting report at the strongest
eligible tier. Before calculating coverage, it discounts that report by a
fixed quality weight:

| Tier | Weight |
| --- | ---: |
| `Transcribed` | 5,000 bps (50%) |
| `IssuerSigned` | 7,500 bps (75%) |
| `AuditorSigned` | 10,000 bps (100%) |

`weighted_reserves = report.amount * tier_weight_bps / 10_000`, rounded down.
`Coverage.bps` uses `weighted_reserves`; `Coverage.reserves` returns that
weighted amount. The original, undiscounted figure remains available through
`get_report` and `get_reports`. The same weighting applies to live coverage,
historical coverage, coverage status, and every `is_covered` query. The
weights are protocol constants and do not require an admin transaction.

### Reporter signing-key rotation (issue #309)

`rotate_reporter_key(old_reporter, new_reporter)` requires authorization from
both addresses. It rejects identical addresses, an unregistered/retired old
key, or a new address that is already registered. The new key takes the old
key's role, name, metadata, display name, expiry, and tracked stake. The old
registration remains stored as a retired historical identity, but is removed
from the active reporter index and cannot post new supply snapshots or reserve
reports. Its existing report records are not rewritten or deleted: registry
role lookups continue to recognize them for coverage and report-history reads.
`is_current_key(reporter)` distinguishes a current signing key from a retired
historical identity.

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `rotate_reporter_key(old_reporter: Address, new_reporter: Address)` | old and new reporters | `()` | `InvalidKeyRotation` | `reporter_key_rotated {old_reporter} new_reporter` |
| `is_current_key(reporter: Address)` | — | `bool` | — | — |

The coverage ledger checks `is_current_key` before accepting a new post. A
retired key's previously stored reports continue to count while its role and
report remain valid.

### Vault reconciliation and reserve-overflow stake (issues #310 and #301)

The vault tracks total depositor liabilities and previously staked overflow.
Pending withdrawals remain liabilities until executed. `reconciliation()`
returns `BalanceReconciliation { liabilities, overflow_staked, expected,
actual, difference }`, where `expected = liabilities + overflow_staked`,
`actual` is the configured SAC balance held by the vault, and
`difference = actual - expected`. A positive difference is unallocated
surplus; a negative difference is a deficit. The query is read-only.

The vault admin configures an overflow-stake target with
`configure_overflow_stake(registry, reporter)`. The registry admin must first
trust the vault as a stake source with `set_trusted_stake_source(vault, true)`.
The registry stake asset must equal the vault asset, and the target reporter
must be registered.

`top_up_stake_from_overflow()` is permissionless and credits all positive
surplus to the configured reporter's tracked stake through
`top_up_stake_from_vault`; it records the amount in `overflow_staked`, leaving
the tokens in the vault as collateral. The vault also runs this operation
after each successful deposit when a stake target is configured. A deficit is
never treated as overflow. With no target configured, the automatic deposit
path does not sweep; a direct call fails with `StakeTargetNotConfigured`.

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_trusted_stake_source(source: Address, trusted: bool)` | registry admin | `()` | — | `stake_source_set {source} trusted` |
| `top_up_stake_from_vault(reporter: Address, amount: i128)` | trusted vault caller | `i128` new stake | `ReporterNotFound`, `InvalidStakeAmount`, `UntrustedStakeSource` | `stake_changed {reporter} old_stake, new_stake` |
| `configure_overflow_stake(registry: Address, reporter: Address)` | vault admin | `()` | `InvalidStakeTarget` | — |
| `reconciliation()` | — | `BalanceReconciliation` | — | — |
| `top_up_stake_from_overflow()` | — | `i128` credited amount | `StakeTargetNotConfigured` | registry `stake_changed` event when amount is positive |

`InvalidKeyRotation = 10` and `UntrustedStakeSource = 11` are appended to
`RegistryError`. `InvalidStakeTarget = 7` and
`StakeTargetNotConfigured = 8` are appended to `VaultError`.
## Coverage floor, endorsements, and aggregation strategies (issues #284, #296, #299)

### Covered vault: configurable coverage floor and at-risk state (issue #284)

The vault can track a coverage floor independently of its deposit gate. The
floor defaults to the vault's `min_bps` until an admin sets a separate value,
so existing vaults keep their behaviour without a migration.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `CoverageFloor` | instance | `u32`: minimum coverage ratio in bps. Absent means `Config.min_bps` |
| `AtRisk` | instance | `bool`: true while the asset is marked at-risk. Absent means healthy |

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_coverage_floor(floor_bps: u32)` | admin | `()` | `InvalidCoverageFloor` (`floor_bps == 0`) | `coverage_floor_updated old_floor_bps, new_floor_bps` |
| `coverage_floor_bps()` | — | `u32` (the effective floor) | — | — |
| `sync_at_risk()` | none (permissionless) | `bool` (at-risk after sync) | — | `asset_at_risk {asset} bps` on transition to at-risk; `asset_recovered {asset} bps` on recovery |
| `is_at_risk()` | — | `bool` | — | — |

Rules:

- An asset is at-risk when the coverage `coverage-ledger.coverage(asset,
  min_tier)` reports is below the floor, or when no qualifying coverage exists
  (treated as `0` bps).
- `sync_at_risk` reads the ledger's current `coverage`, compares `bps` with the
  floor, and updates the marker. It is idempotent: an event is published only
  when the state changes. Any address can call it, so a keeper does not need
  the admin key. The marker lives in instance storage and is read by
  `is_at_risk` without a cross-contract call.
- `set_coverage_floor` rejects `0` with the new `InvalidCoverageFloor = 9`
  error (appended to `VaultError`). A positive floor above 10,000 bps is valid
  and means the asset must stay over-collateralised to avoid the at-risk mark.
- Changing the floor affects later `sync_at_risk` calls. A successful
  `deposit` also refreshes the marker when the floor is stricter than `min_bps`
  or when the asset is already marked, while a healthy vault with the default
  floor costs no extra ledger call. Deposits and withdrawals still use the
  existing `min_bps`/`max_age`/`min_tier` gate, so at-risk marking never blocks
  a withdrawal.

### Reporter registry: reporter endorsements (issue #296)

Existing registered reporters can vouch for pending applicants before they
confirm their registration.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `Endorsements(Address)` | persistent, TTL extended on write and read | `Vec<Address>`: endorsers in endorsement order |
| `EndorsementThreshold` | instance | `u32`: required endorsements before confirmation. Absent means `0` (disabled) |

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_endorsement_threshold(threshold: u32)` | admin | `()` | — | `endorsement_threshold_set {threshold}` |
| `endorsement_threshold()` | — | `u32` (`0` when disabled) | — | — |
| `endorse(endorser: Address, applicant: Address)` | endorser | `u32` (valid endorsement count) | `ReporterNotFound` (endorser not registered), `SelfEndorsement`, `PendingRegistrationNotFound`, `RegistrationExpired`, `AlreadyEndorsed`, `TooManyEndorsements` | `reporter_endorsed {applicant, endorser} endorsement_count` |
| `withdraw_endorsement(endorser: Address, applicant: Address)` | endorser | `u32` (remaining count) | `EndorsementNotFound` | `endorsement_withdrawn {applicant, endorser} endorsement_count` |
| `endorsements_of(applicant: Address)` | — | `Vec<Address>` (currently valid endorsers) | — | — |
| `endorsement_count(applicant: Address)` | — | `u32` (valid endorsers) | — | — |

Rules:

- `endorse` requires a registered endorser and a live `PendingReporter` entry
  for `applicant`. An address cannot endorse itself. Each endorser appears once
  per applicant; at most `MAX_ENDORSEMENTS_PER_APPLICANT = 16` valid
  endorsements are kept.
- Only endorsements from currently registered reporters count. When an endorser
  is revoked, their endorsement stops counting without a second admin action;
  the stale entry is dropped from the valid list and overwritten on the next
  write.
- When `endorsement_threshold` is greater than zero, `confirm_registration`
  fails with `InsufficientEndorsements` until the applicant has at least that
  many valid endorsements. Threshold `0` (the default) disables the requirement,
  so an upgraded registry keeps its existing onboarding flow.
- `withdraw_endorsement` removes the caller's stored endorsement and decreases
  the count. Calling it without an endorsement fails with
  `EndorsementNotFound`.
- New error codes appended to `RegistryError`: `AlreadyEndorsed = 19`,
  `EndorsementNotFound = 20`, `TooManyEndorsements = 21`,
  `InsufficientEndorsements = 22`, `SelfEndorsement = 23`.

### Coverage ledger: aggregation strategy selector (issue #299)

An admin can choose how `coverage` combines the counting reserve reports of an
asset across reporters.

**Storage**

| Key | Storage | Value |
| --- | --- | --- |
| `Aggregation(Address)` | persistent, TTL extended on write and read | `AggregationStrategy`: absent means `Freshest` |

**Functions**

| Function | Auth | Returns | Errors | Event |
| --- | --- | --- | --- | --- |
| `set_aggregation_strategy(sac: Address, strategy: AggregationStrategy)` | admin | `()` | `AssetNotListed` | `aggregation_strategy_set {sac} strategy` |
| `aggregation_strategy(sac: Address)` | — | `AggregationStrategy` (`Freshest` by default) | — | — |

Rules:

- `Freshest` (the default) preserves the original rule: pick the counting,
  non-disputed report with the latest `as_of`, ties to the stronger tier, then
  first-post order.
- `Median`, `Mean` and `Min` collect every counting, non-disputed report at or
  above `min_tier` (issuer-signed reports need the issuer or its delegate;
  auditor and transcriber reports need the matching registry role). They
  combine the reserve amounts: `Min` takes the lowest, `Mean` the arithmetic
  mean rounded down, and `Median` the middle value (mean of the two middle
  values for an even count, rounded down). Amounts are non-negative, so no
  aggregation can overflow.
- An aggregated `Coverage` reports the combined reserve amount and its `bps`
  against the supply figure, with the weakest tier among the included reports
  and their oldest `as_of`. This makes freshness and tier checks conservative.
- The selector applies to `coverage`, `is_covered`, `coverage_status`,
  `coverage_bps`, `is_covered_at`, `historical_coverage_bps` and
  `get_coverage_snapshot`. Historical aggregate queries require every included
  report to satisfy the same posting-ledger age bound.
- `set_aggregation_strategy` requires the asset to be listed; an unlisted
  address fails with `AssetNotListed`. The setting is stored per asset, so
  aliases follow the successor asset like other coverage queries.

## Coverage insights

- Covered vault `health_score() -> Option<u32>` is informational. Cap coverage at 10,000 bps and weight by source assurance (auditor 100%, issuer 80%, transcribed 60%), rounding down. Return None for missing, future-dated or stale supply or reserve observations, nonpositive supply or negative reserves. This never authorizes withdrawals.
- Ledger `report_page(cursor: Option<(u32, u32)>, limit: u32) -> (Vec<ReserveReport>, Option<(u32, u32)>)` starts at (0, 0) by default. The cursor identifies the next asset index and the offset into that asset's distinct reporters in descending tier order, with first occurrence winning. Resume directly at that asset. Each call visits at most MAX_PAIRS_PER_CALL assets and at most min(limit, MAX_PAIRS_PER_CALL) distinct pairs. An expired report consumes a pair slot. Continue even after an empty page if the cursor is present. None ends traversal, including a zero limit. Read against a stable ledger or restart after index changes. Existing offset-based methods are unchanged.
- Registry `set_contact(reporter: Address, uri: String)` requires the registered reporter's signature. A public HTTPS or IPFS pointer up to MAX_WEBSITE_URI_LEN bytes replaces the previous pointer. The destination must be nonempty and contain only visible ASCII (percent-encode other characters). Unsupported or oversized values fail with InvalidMetadata. Empty clears it. `contact(reporter: Address) -> Option<String>` is public and returns None for unregistered reporters. Use an indirect contact page, never personal details. Treat links as untrusted.
