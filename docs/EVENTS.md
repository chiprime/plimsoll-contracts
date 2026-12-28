# Event layouts

Every figure Plimsoll publishes reaches off-chain readers as a contract event.
The indexer rebuilds its tables from these alone, so their shape is part of the
protocol's surface: changing a topic order or a data key breaks every reader.
This file is the normative record of that shape.

Events are declared with `#[contractevent]` in each contract, and the field
order below is the declaration order. Two rules follow from how soroban-sdk 28
encodes them:

- **Topics** are the event name first (the struct name in `snake_case`), then
  each `#[topic]` field in declaration order. Topics are filterable; the data
  map is not.
- **Data** is an `ScMap` of the remaining fields, keyed by symbol. A map's
  entries are sorted by key, so **do not read the data map positionally** —
  key order in the encoded event is alphabetical, not declaration order.

`Address` appears as a strkey (`G…` for an account, `C…` for a contract),
`BytesN<32>` as 64 hex characters, `i128` as a decimal string (amounts are in
the asset's smallest unit, 7 decimals for a Stellar asset), `u64` timestamps as
seconds since the Unix epoch, and `Tier` / `Role` as the `u32` discriminants in
[SPEC.md](SPEC.md).

## coverage-ledger

`CC2QQ7R4FLPHZP7KA5AO4IASXXICTG6N4GQXCXITTEBNYQEYTYXKMN4D` on testnet.

### `asset_listed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_listed` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `code` | `String` |
| data | `issuer` | `Address` (account) |

Raised once per asset by `list_asset`, which is permissionless. The code and
issuer are read from the asset's own Stellar Asset Contract, not supplied by the
caller, so a look-alike token cannot be listed under a real issuer.

Testnet: PUSD was listed in
[`4d000675…`](https://stellar.expert/explorer/testnet/tx/4d000675f11b64e0f699574a901f648724aae4e425646d20c388aeebc8c4a258),
with `code = "PUSD"` and
`issuer = GBIE3ANCRVCBWETUZXWYKRMP27LQVJHX757XXAQUT3LYHVTNFPPPXEY4`.

### `asset_delisted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_delisted` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |

No data map. Raised once per listed asset actually removed by `batch_delist`;
unlisted addresses passed in the batch are skipped without emitting an event.

### `asset_retired`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_retired` | `Symbol` |
| topic 1 | `old` | `Address` (contract) |
| data | `replacement` | `Address` (contract) |

Raised by `retire_asset` after the alias and retirement timestamp are stored.
Both assets must be listed, and `old` can be retired only once.

### `supply_posted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `supply_posted` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `amount` | `i128` |
| data | `ledger` | `u32` |
| data | `breakdown_hash` | `BytesN<32>` |
| data | `poster` | `Address` (account) |

`ledger` is the ledger the supply was counted at, which is behind the ledger the
event was emitted in. `breakdown_hash` is the SHA-256 of the canonical JSON
breakdown the poster computed; the indexer serves those exact bytes at
`/v1/breakdowns/{hash}` so anyone can recompute the hash and the total.

As `stellar events --output json` prints it, captured from testnet:

```json
{
  "id": "0023476291239972864-0000000000",
  "ledger": 5466000,
  "ledger_closed_at": "2026-10-30T09:47:20Z",
  "type": "contract",
  "contract_id": "CC2QQ7R4FLPHZP7KA5AO4IASXXICTG6N4GQXCXITTEBNYQEYTYXKMN4D",
  "event_name": "SupplyPosted",
  "prefix_topics": ["supply_posted"],
  "params": {
    "sac": "CCHPT4TEJDPZQDSUVW3NP6A35ROGV4WEFZKT45SKWYCFZSUB7R5HIM7S",
    "amount": "9999000000000",
    "ledger": 5465998,
    "breakdown_hash": "2f54ff8cd9d84fa4f6f40a91f449de6fde92caa0b64b24d352e376d39f1384a5",
    "poster": "GDACI55IMI5DDZWMZ2EAXWK57AV75VE4626YYBAHQJYDV7QFPNNFK6HJ"
  }
}
```

The first supply post on testnet was
[`c3ae90c4…`](https://stellar.expert/explorer/testnet/tx/c3ae90c40b1dbf0575e0e9babaefd9ae20dee457fb5b37d2d40105f005f6b81b).

### `reserve_posted`

One `reserve_posted` is emitted for each stored entry of `post_reserves`, in
entry order.

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_posted` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| topic 2 | `tier` | `Tier` (`u32`) |
| data | `amount` | `i128` |
| data | `as_of` | `u64` |
| data | `reporter` | `Address` (account) |
| data | `doc_hash` | `BytesN<32>` |
| data | `doc_uri` | `String` (at most 256 characters) |

The tier is a topic, so a reader can subscribe to auditor-signed reports alone.
The contract decides the tier from who signed: the asset's own issuer account
or the delegate it appointed, a registered auditor, or a registered
transcriber. `as_of` is the date the
reserve figure describes, which is what freshness is judged on; the ledger
timestamp when it was posted is stored on chain as `posted_at` but is not in the
event.

Testnet, issuer-signed, 10,200,000 PUSD as of 2026-10-05:
[`2b41a94e…`](https://stellar.expert/explorer/testnet/tx/2b41a94efe4cf881ab097ce9b8e0e14f4cf90f9cc4fe38958b9b9d18e7bb9c0c).
Auditor-signed, 10,150,000 as of 2026-10-04:
[`b434db8d…`](https://stellar.expert/explorer/testnet/tx/b434db8d240502176ef22f066a1d16ad3e9a4e9c35a283d0e2837bede3a811ce).

### `reserve_delta_posted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_delta_posted` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| topic 2 | `tier` | `Tier` (`u32`) |
| data | `delta` | `i128` (signed) |
| data | `amount_after` | `i128` |
| data | `reporter` | `Address` (account) |
| data | `as_of` | `u64` |

Raised by `post_reserve_delta` immediately after the `reserve_posted` event
carrying the resulting full figure. Indexers that only track figures can
ignore it; it records that the reporter submitted a change, and how large.
No testnet example yet.

### `issuer_delegate_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `issuer_delegate_set` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `delegate` | `Address` |

Raised by `set_issuer_delegate` with `Some(delegate)`, which the asset's
issuer must authorise. From then on `delegate` posts at `IssuerSigned` for
`sac`, and a previous delegate's issuer-signed figures stop counting. No
testnet example yet.

### `issuer_delegate_cleared`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `issuer_delegate_cleared` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |

Raised by `set_issuer_delegate` with `None`. The cleared delegate can no longer
post for `sac`, and its issuer-signed figures stop counting. No testnet example
yet.
### `reserve_retracted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_retracted` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| topic 2 | `tier` | `Tier` (`u32`) |
| data | `reporter` | `Address` (account) |
| data | `as_of` | `u64` |

Raised after the reporter's latest report at the resolved tier is removed.
The reporter must be the one who posted that report. Events retain the
retracted report's identity and effective date for off-chain history; the next
qualifying report, if any, becomes eligible for coverage.

### `admin_transferred`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `admin_transferred` | `Symbol` |
| topic 1 | `new_admin` | `Address` (account) |

Raised by `transfer_admin`, which requires both the outgoing and incoming
admin to authorise. No testnet example: admin has never been transferred on the
demo deployment.

### `paused`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `paused` | `Symbol` |
| data | `by` | `Address` (account) |

Raised by `pause()` after the flag is set. The ledger stops recording figures
and `is_covered` raises `Paused`; see [SPEC.md](SPEC.md#emergency-pause).
Idempotent: calling `pause()` while already paused still emits the event, so a
watcher sees the admin asserting the state either way.

### `unpaused`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `unpaused` | `Symbol` |
| data | `by` | `Address` (account) |

Raised by `unpause()` after the flag is cleared.

### `asset_tagged`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_tagged` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `tag` | `AssetTag` (`u32`: `Stablecoin = 1`, `Commodity = 2`, `Fiat = 3`, `Crypto = 4`, `Other = 5`) |

Raised by the admin-only `set_asset_tag` after the label is stored, and again
when it replaces a previous label. A reader should treat it as an upsert keyed
on `sac`. No testnet example yet.

### `coverage_hook_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `coverage_hook_set` | `Symbol` |
| data | `hook` | `Option<Address>` |

Raised by the admin-only `set_coverage_hook`; a `None` value means the hook
was removed. The hook itself is notified with a separate cross-contract call,
so its own events are emitted by the hook's contract id, not this one. No
testnet example yet.

### `native_supply_enabled`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `native_supply_enabled` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `token` | `Address` (contract) |

Raised by `enable_native_supply`, which opts an asset in to reading supply
from a SEP-41 token's `total_supply()` instead of the posted snapshot. The
snapshot is kept and is used again if the token call fails.

### `supply_feed_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `supply_feed_set` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `feed_key` | `String` (1-256 visible ASCII bytes) |

Raised by `set_supply_feed`. The key is an off-chain reference to an external
Horizon supply feed; the contract stores the anchor and never fetches it.

### `supply_feed_cleared`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `supply_feed_cleared` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |

No data map. Raised by `clear_supply_feed`, including when no anchor was set.

### `report_rate_limit_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `report_rate_limit_set` | `Symbol` |
| data | `rate_limit_seconds` | `u64` |

Raised by `set_report_rate_limit` with the minimum interval between reserve
posts by one reporter for one asset. `0` disables the limit.

### `max_coverage_bps_updated`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `max_coverage_bps_updated` | `Symbol` |
| data | `max_coverage_bps` | `u32` |

Raised by `set_max_coverage_bps` with the highest coverage a new reserve
report may claim, in basis points. Above it `post_reserve` fails with
`CoverageAboveCeiling`. Stored figures are untouched; the ceiling governs new
reports only.

### `upgrade_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `upgrade_proposed` | `Symbol` |
| topic 1 | `wasm_hash` | `BytesN<32>` |
| data | `executable_at_ledger` | `u32` |

Raised by `propose_upgrade`. `executable_at_ledger` is the first ledger at
which `execute_upgrade` may succeed. A new proposal replaces any pending one
and restarts the clock.

### `upgrade_executed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `upgrade_executed` | `Symbol` |
| topic 1 | `wasm_hash` | `BytesN<32>` |

No data map. Raised when `execute_upgrade` installs the proposed wasm. If the
installation fails the transaction rolls back, so neither the event nor the
cleared proposal survives.

### `upgrade_cancelled`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `upgrade_cancelled` | `Symbol` |
| topic 1 | `wasm_hash` | `BytesN<32>` |

No data map. Raised by `cancel_upgrade`, which clears the pending proposal.

## reporter-registry

`CCZCBR7MGSW5LGIEUQR5TU5Z7JQWBDEESB3RGPTRPMCBUMOISRPY7GOB` on testnet.

### `reporter_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_set` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `role` | `Role` (`u32`) |
| data | `name` | `String` (at most 64 characters) |

Raised both when a reporter is first registered and when its role or name
changes, so a reader should treat it as an upsert keyed on `reporter`.
`set_reporter` raises one; `batch_register` raises one per entry, in entry
order, so a reader sees the same events whether the admin onboarded reporters
one at a time or in one transaction.

Testnet: the indexer's supply poster was registered in
[`f4681dc3…`](https://stellar.expert/explorer/testnet/tx/f4681dc3ea065f770a1e715f1f43ae08171e40ef9cb6228c791d12c45a5b1c34)
(`role = 3`, `name = "Plimsoll indexer"`), the demo auditor in
[`44343a1e…`](https://stellar.expert/explorer/testnet/tx/44343a1e2ed5837159cc84b5a7cfd24b1d60ef12ce589b2b1a9d5ac7946dbc08)
(`role = 1`), and the demo transcriber in
[`6f9bce5a…`](https://stellar.expert/explorer/testnet/tx/6f9bce5af1b52dc53058c3d172591a36cb3b4e1839c726a56aca0a83ae3fd4ee)
(`role = 2`).

### `reporter_grace_ledgers_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_grace_ledgers_set` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `grace_ledgers` | `u32` |

How many ledgers of grace the reporter keeps after its registration expiry,
during which `is_reporter_active` still answers `true` and
`reporter_status` answers `GracePeriod`. `0` removes the window, so the expiry
takes effect the moment it passes. See
[SPEC.md](SPEC.md#reporter-expiry-and-grace-period-issues-92-and-140).

### `emergency_withdrawal_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `emergency_withdrawal_proposed` | `Symbol` |
| topic 1 | `owner` | `Address` (account) |
| topic 2 | `to` | `Address` (account) |
| data | `amount` | `i128` |
| data | `unlock_at` | `u64` |

Raised by `propose_emergency_withdrawal`. `unlock_at` is the first timestamp
at which the withdrawal may run, always 48 hours ahead. This event is the
notice depositors get, so watch it on any vault you hold a balance in. See
[SPEC.md](SPEC.md#emergency-withdrawal-override-issue-248).

### `emergency_withdrawal_executed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `emergency_withdrawal_executed` | `Symbol` |
| topic 1 | `owner` | `Address` (account) |
| topic 2 | `to` | `Address` (account) |
| data | `amount` | `i128` |

Raised when the scheduled withdrawal transfers. The balance is rechecked
first, so a withdrawal the owner has since spent down never gets this far.

### `emergency_withdrawal_cancelled`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `emergency_withdrawal_cancelled` | `Symbol` |
| topic 1 | `owner` | `Address` (account) |

No data map. Raised when the admin abandons a pending emergency withdrawal.

### `score_decay_updated`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `score_decay_updated` | `Symbol` |
| data | `decay_ledgers` | `u32` |

Raised by `set_score_decay_ledgers` with how many ledgers of silence cost a
reporter one reputation point. `0` turns decay off. No stored score changes:
the window only governs what `get_reporter_score` computes. See
[SPEC.md](SPEC.md#reporter-score-decay-issue-250).

### `stake_requirement_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `stake_requirement_set` | `Symbol` |
| topic 1 | `stake_asset` | `Address` (contract) |
| data | `min_stake_stroops` | `i128` |

Raised by `set_stake_requirement` whenever the admin changes the XLM SAC or
minimum balance. Consumers should treat the event as the latest configured
balance requirement; it does not represent XLM held by the registry.
### `reporter_registration_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_registration_proposed` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `role` | `Role` (`u32`) |
| data | `name` | `String` |
| data | `expires_at_ledger` | `u32` |

Raised by `register_reporter` when the admin creates a pending reporter entry.
The reporter is not active until `confirm_registration` is called before
`expires_at_ledger`.

### `reporter_registration_confirmed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_registration_confirmed` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `role` | `Role` (`u32`) |
| data | `name` | `String` |

Raised by `confirm_registration` when the reporter accepts their pending
registration within the confirmation window.

### `reporter_registration_expired`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_registration_expired` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |

No data map. Raised by `cleanup_expired_registration` when an expired pending
entry is removed.

### `reporter_metadata_updated`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_metadata_updated` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `name` | `Option<Symbol>` |
| data | `website_uri` | `Option<String>` |
| data | `contact_hash` | `Option<Bytes>` |

Raised by `update_reporter_metadata` when a registered reporter replaces their
optional public metadata. An absent field is encoded as ScVal void, so a reader
must treat "no key" and "void" as the same thing. The preimage of
`contact_hash` is never published on-chain. `revoke` removes the metadata
entry without a separate event; treat `reporter_revoked` as clearing it.

### `reporter_metadata_hash_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_metadata_hash_set` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `metadata_hash` | `Option<BytesN<32>>` |

Raised by `set_reporter_metadata_hash`. `metadata_hash` is the SHA-256 of the
document the reporter pins on IPFS; void means the commitment was cleared.
`revoke` removes the commitment without a separate event; treat
`reporter_revoked` as clearing it.

### `reporter_revoked`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_revoked` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |

### `reporter_key_rotated`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_key_rotated` | `Symbol` |
| topic 1 | `old_reporter` | `Address` (account) |
| data | `new_reporter` | `Address` (account) |

Raised after the new key inherits the reporter's active registry state. The
old key remains as a retired historical identity so reserve-report records
already posted under it remain queryable, but it cannot submit new reports.
### `reporter_banned`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_banned` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |

No data map. Raised by `ban_reporter` after the ban is recorded. When the
banned address was registered, the call also publishes `reporter_revoked`
(and `stake_changed` to `0` if it held a positive stake) first, exactly as
`revoke` does. A ban never expires and no call removes it, so treat this as a
permanent fact keyed on `reporter`. No testnet example yet.

### `stake_changed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `stake_changed` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `old_stake` | `i128` |
| data | `new_stake` | `i128` |

Raised by `top_up_stake` and `reduce_stake` whenever a reporter's tracked stake
is updated, and by `revoke` (with `new_stake = 0`) if the revoked reporter held
a positive tracked stake.

### `stake_source_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `stake_source_set` | `Symbol` |
| topic 1 | `source` | `Address` (contract) |
| data | `trusted` | `bool` |

Raised by the registry admin when a contract is enabled or disabled as a source
of overflow-backed stake updates.

No data map. Revocation does not delete the reports a reporter already posted,
but from that transaction on the coverage ledger stops counting them:
`coverage`, `is_covered`, `get_report` and `get_reports` skip an auditor or
transcriber report whose reporter no longer holds the matching role (see
SPEC.md). A key rotation is distinct from revocation: it retains the retired
key's role for previously posted reports while preventing further posts from
that key. The indexer leaves the history in place. No testnet example.

### `receipt_minted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `receipt_minted` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `amount` | `i128` |
| data | `balance` | `i128` |

Raised after `stake_changed` when a stake change leaves a reporter with more
deposit receipts than before. `amount` is what was minted and `balance` what
the reporter now holds, which equals their tracked stake. For stake recorded
before receipts existed, `amount` can differ from the change in stake.

### `receipt_burned`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `receipt_burned` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `amount` | `i128` |
| data | `balance` | `i128` |

Raised after `stake_changed` by `reduce_stake`, and by `revoke` and
`batch_deregister` with `balance = 0` when the reporter held receipts.

### `max_reporters_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `max_reporters_set` | `Symbol` |
| topic 1 | `max` | `u32` |

No data map. Raised by `set_max_reporters` with the new registry-level cap on
how many reporters one asset may hold. The cap itself is a view: read
`max_reporters()` for the value in force, including the default of 20 that no
event reports.
### `dispute_quorum_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `dispute_quorum_set` | `Symbol` |
| data | `quorum` | `u32` |

Raised by `set_dispute_quorum` when the admin updates the number of distinct
watchers required to reject a disputed report.

### `report_disputed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `report_disputed` | `Symbol` |
| topic 1 | `report_id` | `BytesN<32>` |
| data | `watcher` | `Address` |
| data | `dispute_count` | `u32` |

Raised by `dispute_report` whenever a watcher records a new dispute against
`report_id`.

### `report_rejected`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `report_rejected` | `Symbol` |
| topic 1 | `report_id` | `BytesN<32>` |
| data | `dispute_count` | `u32` |

Raised by `dispute_report` immediately after `report_disputed` when
`dispute_count` reaches `dispute_quorum`.

### `inactivity_policy_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `inactivity_policy_set` | `Symbol` |
| data | `threshold_secs` | `u64` |
| data | `warning_secs` | `u64` |

Raised by `set_inactivity_policy` when the admin changes the inactivity
threshold or warning lead time. A threshold of `0` disables tracking.

### `reporter_inactivity_warning`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_inactivity_warning` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `last_active_at` | `u64` |
| data | `suspend_at` | `u64` |

Raised once by `check_reporter_inactivity` when a reporter enters the warning
window before automatic suspension. `suspend_at = last_active_at +
threshold_secs`. Monitors should treat this as a request to contact the
reporter; repeated checks in the same idle period do not repeat the event.

### `reporter_inactivity_suspended`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_inactivity_suspended` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `last_active_at` | `u64` |
| data | `suspended_at` | `u64` |

Raised once by `check_reporter_inactivity` when idle time reaches the
configured threshold. From then on `is_reporter_active` is `false`, so
`role_of` returns `None` and the reporter cannot post. Recording activity or
renewing the expiry lifts the suspension.

### `reporter_activity_recorded`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_activity_recorded` | `Symbol` |
| topic 1 | `reporter` | `Address` (account) |
| data | `last_active_at` | `u64` |

Raised by `record_reporter_activity`, which refreshes the inactivity clock and
clears any warning or suspension from the previous idle period.

### `admin_transferred`

Same layout as the coverage ledger's, above. The two are distinct events on
distinct contracts, so filter on `contract_id` as well as the topic.

### `admin_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `admin_proposed` | `Symbol` |
| topic 1 | `proposer` | `Address` (account) |
| topic 2 | `candidate` | `Address` (account) |
| data | `created_at_ledger` | `u32` |

Raised by `propose_admin` when an active reporter opens a vote to admit a new
registry admin.

### `admin_vote_cast`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `admin_vote_cast` | `Symbol` |
| topic 1 | `voter` | `Address` (account) |
| topic 2 | `candidate` | `Address` (account) |
| data | `votes` | `u32` |

Raised by `vote_admin` for every accepted vote, including the one that reaches
quorum.

### `admin_admitted`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `admin_admitted` | `Symbol` |
| topic 1 | `candidate` | `Address` (account) |
| data | `votes` | `u32` |

Raised by `vote_admin`, after `admin_vote_cast`, when the candidate reaches
`admin_vote_quorum` and becomes the registry admin.

### `admin_vote_quorum_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `admin_vote_quorum_set` | `Symbol` |
| data | `quorum` | `u32` |

Raised by `set_admin_vote_quorum` after storing the new number of votes needed
to admit a new admin.

### `upgrade_proposed`, `upgrade_executed`, `upgrade_cancelled`

Same layouts as the coverage ledger's upgrade events, above. The two contracts
emit them independently, so filter on `contract_id` as well as the topic.

## covered-vault

`CC3SUECAJSAC4PBV4QLUII7X5Y4WNVL5YGTBAQ4CHCAH6R3QLRYJUZHQ` on testnet (PUSD),
and `CBURLBHWLWOTKJ5NVF574NAYFM7Y25JB366ZDO7WGJXCVC4C72UVKTO5` (QUSD, the
deliberately under-backed demo asset, where deposits are refused).

The vault is an example consumer, not part of the protocol. The indexer does not
ingest its events.

### `deposited`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `deposited` | `Symbol` |
| topic 1 | `from` | `Address` |
| data | `amount` | `i128` |
| data | `balance_after` | `i128` |

Raised only after `is_covered` returned true, which is the point of the example:
a deposit of an under-backed asset never reaches this event.

Testnet:
[`f86eecaa…`](https://stellar.expert/explorer/testnet/tx/f86eecaa2eb6252bd4e79708966fc510573b8a9878771641b8f8b514d2804b5b).

### `coverage_dropped`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `coverage_dropped` | `Symbol` |
| topic 1 | `asset` | `Address` (contract) |

No data map. Raised by `deposit` after its own `deposited` event, when a
second `is_covered` call, made once the deposit is recorded, answers `false`
with the vault's stored config. The gate that let the deposit through asked
the same question before the transfer, and a deposit writes no supply snapshot
and no report, so on the ledger described in [SPEC.md](SPEC.md) the two
answers agree and this event is not published. It appears when the ledger's
answer changes between the two reads, which is the case a keeper watching the
vault needs in order to restate reserves; subscribe by topic and filter on
`contract_id` when several vaults share an asset.

A refused deposit publishes nothing at all: the `NotCovered` error rolls the
transaction back, and a rolled-back transaction keeps no events, so this is
the only vault event a keeper can learn a drop from. No testnet example: no
deposit has been made while coverage was failing.

### `fee_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `fee_set` | `Symbol` |
| topic 1 | `recipient` | `Address` |
| data | `fee_bps` | `u32` |

Raised by the admin-only `set_fee` when the coverage fee changes. `fee_bps` is
at most `1_000` (10%). A rate of `0` means the vault takes no fee. No testnet
example yet.

### `fee_charged`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `fee_charged` | `Symbol` |
| topic 1 | `from` | `Address` (depositor) |
| topic 2 | `recipient` | `Address` |
| data | `fee` | `i128` |
| data | `net` | `i128` |

Raised by `deposit` when the fee is positive, after `deposited`. `fee` is the
part of the deposit sent to `recipient`; `net` is the part credited to the
depositor's vault balance, so `fee + net` equals the `amount` on the
`deposited` event for the same transaction. No event is raised when the fee
rounds down to zero. No testnet example yet.

### `withdrawn`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `withdrawn` | `Symbol` |
| topic 1 | `to` | `Address` |
| data | `amount` | `i128` |
| data | `balance_after` | `i128` |

Withdrawal is not gated on coverage. Amounts above the configured threshold
also require the vault's secondary approver. No testnet example yet.
Raised when a queued withdrawal is executed. Withdrawal is not gated on
coverage: a depositor can always leave once any configured delay has elapsed.
No testnet example yet.

### `withdrawal_queued`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `withdrawal_queued` | `Symbol` |
| topic 1 | `to` | `Address` |
| data | `amount` | `i128` |
| data | `available_at` | `u64` |

Raised by `request_withdraw` after the request is stored. A new request for the
same address replaces the previous request and restarts the delay; changing the
configured delay does not affect a request already queued.

### `withdrawal_tiers_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `withdrawal_tiers_set` | `Symbol` |
| data | `small_delay` | `u64` |
| data | `large_delay` | `u64` |

Raised by `set_withdrawal_tiers` after storing the tiered delays.

### `vault_admin_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `vault_admin_proposed` | `Symbol` |
| topic 1 | `new_admin` | `Address` |

No data map. Raised by `propose_admin` when the current vault admin proposes a
new admin address.

### `vault_admin_transferred`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `vault_admin_transferred` | `Symbol` |
| topic 1 | `old_admin` | `Address` |
| topic 2 | `new_admin` | `Address` |

No data map. Raised by `accept_admin` when the proposed admin accepts the role.

### `vault_admin_proposed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `vault_admin_proposed` | `Symbol` |
| topic 1 | `new_admin` | `Address` |

No data map. Raised by `propose_admin` when the current vault admin proposes a
new admin address.

### `vault_admin_transferred`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `vault_admin_transferred` | `Symbol` |
| topic 1 | `old_admin` | `Address` |
| topic 2 | `new_admin` | `Address` |

No data map. Raised by `accept_admin` when the proposed admin accepts the role.

### `reserve_approval_changed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_approval_changed` | `Symbol` |
| topic 1 | `asset` | `Address` |
| data | `approved` | `bool` |

Raised by `set_approved_reserve` when the approved set actually changes;
setting the state an asset already has emits nothing. No testnet example yet.

### `reserve_whitelist_toggled`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_whitelist_toggled` | `Symbol` |
| data | `enabled` | `bool` |

Raised when the admin turns denomination-whitelist enforcement on or off.
No testnet example yet.

### `reserve_snapshot_recorded`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reserve_snapshot_recorded` | `Symbol` |
| topic 1 | `asset` | `Address` (contract) |
| data | `total_reserves` | `i128` |
| data | `ledger` | `u32` |

Raised whenever the vault records a reserve snapshot: after every deposit
and withdrawal, and on an admin's `record_reserve_snapshot()`. Only the most
recent 32 ledgers are retained on-chain. No testnet example yet.

### `paused`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `paused` | `Symbol` |
| topic 1 | `by` | `Address` |

No data map. Raised by the admin-only `pause`, which freezes this vault: deposits
and withdrawals are rejected with `VaultError::Paused` until `unpause` is called.
The pause is per-vault and does not touch the coverage ledger or any other vault.
Idempotent: calling `pause` while already paused still emits the event. No
testnet example yet.

### `unpaused`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `unpaused` | `Symbol` |
| topic 1 | `by` | `Address` |

No data map. Raised by the admin-only `unpause`, which lifts a previously
asserted freeze and restores deposits and withdrawals. Idempotent. No testnet
example yet.

## Additional coverage-ledger events (issue #299)

### `aggregation_strategy_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `aggregation_strategy_set` | `Symbol` |
| topic 1 | `sac` | `Address` (contract) |
| data | `strategy` | `u32` (`0` Freshest, `1` Median, `2` Mean, `3` Min) |

Raised by `coverage-ledger.set_aggregation_strategy`, which requires the admin
and a listed asset. It changes how `coverage` combines counting reports for
that asset; `Freshest` is the default and preserves the original behaviour.

## Additional reporter-registry events (issue #296)

### `reporter_endorsed`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `reporter_endorsed` | `Symbol` |
| topic 1 | `applicant` | `Address` (account) |
| topic 2 | `endorser` | `Address` (account) |
| data | `endorsement_count` | `u32` (valid endorsements after this call) |

Raised by `endorse` when a registered reporter vouches for a pending applicant.

### `endorsement_withdrawn`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `endorsement_withdrawn` | `Symbol` |
| topic 1 | `applicant` | `Address` (account) |
| topic 2 | `endorser` | `Address` (account) |
| data | `endorsement_count` | `u32` (valid endorsements after this call) |

Raised by `withdraw_endorsement` when an endorser removes their vouch.

### `endorsement_threshold_set`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `endorsement_threshold_set` | `Symbol` |
| topic 1 | `threshold` | `u32` |

Raised by `set_endorsement_threshold`; `0` disables the confirmation
requirement.

## Additional covered-vault events (issue #284)

### `coverage_floor_updated`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `coverage_floor_updated` | `Symbol` |
| data | `old_floor_bps` | `u32` |
| data | `new_floor_bps` | `u32` |

Raised by `set_coverage_floor`.

### `asset_at_risk`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_at_risk` | `Symbol` |
| topic 1 | `asset` | `Address` (contract) |
| data | `bps` | `u32` (coverage when the asset was marked) |

Raised by `sync_at_risk` on the transition from healthy to at-risk: current
coverage is below the configured floor, or no figure exists.

### `asset_recovered`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `asset_recovered` | `Symbol` |
| topic 1 | `asset` | `Address` (contract) |
| data | `bps` | `u32` (coverage when the asset recovered) |

Raised by `sync_at_risk` on the transition from at-risk back to healthy.

### `stake_locked`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `stake_locked` | `Symbol` |
| topic 1 | `account` | `Address` |
| data | `until` | `u64` |

Emitted when the ledger admin locks an account's stake until `until`.

### `stake_unlocked`

| | Name | Type |
| --- | --- | --- |
| topic 0 | `stake_unlocked` | `Symbol` |
| topic 1 | `account` | `Address` |

No data map. Emitted when the ledger admin lifts a stake lock early.

## Reading these events

Soroban RPC serves roughly the last seven days of events, so an indexer cannot
rebuild history from RPC alone past that window — see
[plimsoll-indexer](https://github.com/plimsoll-protocol/plimsoll-indexer), which
keeps them in Postgres and reads current state back from the contracts to repair
gaps.

```bash
# every event from one contract, one JSON object per event
stellar events --network testnet \
  --id CC2QQ7R4FLPHZP7KA5AO4IASXXICTG6N4GQXCXITTEBNYQEYTYXKMN4D \
  --start-ledger 5466000 --count 10 --output json
```

`--topic` segments are base64 XDR `ScVal`s, not plain text, and `*` matches one
segment. The encodings for the event names above are fixed, so they can be
pasted:

| Event name topic | Base64 `ScVal` |
| --- | --- |
| `asset_listed` | `AAAADwAAAAxhc3NldF9saXN0ZWQ=` |
| `supply_posted` | `AAAADwAAAA1zdXBwbHlfcG9zdGVkAAAA` |
| `reserve_posted` | `AAAADwAAAA5yZXNlcnZlX3Bvc3RlZAAA` |
| `reporter_set` | `AAAADwAAAAxyZXBvcnRlcl9zZXQ=` |
| `stake_requirement_set` | `AAAADwAAABVzdGFrZV9yZXF1aXJlbWVudF9zZXQ=` |
| `reporter_grace_ledgers_set` | `AAAADwAAABpyZXBvcnRlcl9ncmFjZV9sZWRnZXJzX3NldAAA` |
| `reporter_metadata_updated` | `AAAADwAAABlyZXBvcnRlcl9tZXRhZGF0YV91cGRhdGVk` |
| `reporter_metadata_hash_set` | `AAAADwAAABpyZXBvcnRlcl9tZXRhZGF0YV9oYXNoX3NldAAA` |
| `reporter_revoked` | `AAAADwAAABByZXBvcnRlcl9yZXZva2Vk` |
| `max_reporters_set` | `AAAADwAAABFtYXhfcmVwb3J0ZXJzX3NldA==` |
| `admin_transferred` | `AAAADwAAABFhZG1pbl90cmFuc2ZlcnJlZAAAAA==` |
| `upgrade_proposed` | `AAAADwAAABB1cGdyYWRlX3Byb3Bvc2Vk` |
| `upgrade_executed` | `AAAADwAAABB1cGdyYWRlX2V4ZWN1dGVk` |
| `upgrade_cancelled` | `AAAADwAAABF1cGdyYWRlX2NhbmNlbGxlZA==` |
| `paused` | `AAAADwAAAAZwYXVzZWQAAA==` |
| `unpaused` | `AAAADwAAAAh1bnBhdXNlZA==` |
| `native_supply_enabled` | `AAAADwAAABVuYXRpdmVfc3VwcGx5X2VuYWJsZWQAAAA=` |

```bash
# supply posts for any asset: name, then any sac
stellar events --network testnet \
  --id CC2QQ7R4FLPHZP7KA5AO4IASXXICTG6N4GQXCXITTEBNYQEYTYXKMN4D \
  --start-ledger 5466000 --output json \
  --topic 'AAAADwAAAA1zdXBwbHlfcG9zdGVkAAAA,*'

# auditor-signed reports only: name, any sac, tier 3 (AAAAAwAAAAM= is u32 3)
stellar events --network testnet \
  --id CC2QQ7R4FLPHZP7KA5AO4IASXXICTG6N4GQXCXITTEBNYQEYTYXKMN4D \
  --start-ledger 5466000 --output json \
  --topic 'AAAADwAAAA5yZXNlcnZlX3Bvc3RlZAAA,*,AAAAAwAAAAM='
```

## Snapshot tests

The shape of every event above is pinned by
[`tests/events`](../tests/events/tests/snapshots.rs). It drives the ledger and
the vault through every event they can emit, normalises addresses, byte arrays
and strings to type placeholders, and compares the resulting topics and data
to the checked-in files under [`tests/snapshots`](snapshots). A change to an
event name, a topic's position or type, a data key, or a field's type fails
that test, which is what makes an unintentional event-schema change fail CI.

When a change is intentional, update [SPEC.md](SPEC.md) and this file, then
regenerate and review the snapshot:

```bash
UPDATE_SNAPSHOTS=1 cargo test -p plimsoll-event-snapshots
```

The snapshot records field **types and values that are not caller-specific**
(numbers, symbols, the tier topic), not addresses or hashes, because those are
random in the test host and are not part of the schema.


## Events added by #247, #248, #249, #250

- Ledger: `asset_group_created` (topics: `group`; data: `min_bps`, `max_age`,
  `min_tier`), `asset_group_member_added` (topics: `group`, `sac`),
  `asset_group_member_removed` (topics: `group`, `sac`), `asset_group_dissolved`
  (topic: `group`), `min_coverage_window_updated` (data: `min_max_age`).
- Vault: `emergency_withdrawal_proposed` (topics: `owner`, `to`, `amount`,
  `unlock_at`), `emergency_withdrawal_executed` (topics: `owner`, `to`,
  `amount`), `emergency_withdrawal_cancelled` (topic: `owner`).
- Registry: `score_decay_updated` (data: `decay_ledgers`).
