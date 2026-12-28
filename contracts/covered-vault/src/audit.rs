//! Append-only log of vault mutations. Entries are written once and never
//! updated or removed; this module exposes no function that does either.

use plimsoll_types::{PERSISTENT_EXTEND_TO, PERSISTENT_THRESHOLD};
use soroban_sdk::{contracttype, Address, Env, Vec};

/// Most entries returned by one read.
pub const MAX_PAGE: u32 = 50;

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuditAction {
    Initialized,
    ThresholdsUpdated,
    Deposit,
    WithdrawalRequested,
    WithdrawalExecuted,
    WithdrawalQueued,
    WithdrawalDelaySet,
    AdminProposed,
    AdminTransferred,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditEntry {
    pub seq: u64,
    pub action: AuditAction,
    /// The address whose action changed the vault.
    pub actor: Address,
    /// Asset units for deposits and withdrawals, otherwise 0.
    pub amount: i128,
    pub timestamp: u64,
}

#[contracttype]
#[derive(Clone)]
enum AuditKey {
    Count,
    Entry(u64),
}

/// Number of entries written so far.
pub fn count(env: &Env) -> u64 {
    env.storage().instance().get(&AuditKey::Count).unwrap_or(0)
}

/// Append one entry. The caller bumps the instance TTL.
pub fn record(env: &Env, action: AuditAction, actor: &Address, amount: i128) {
    let seq = count(env);
    let key = AuditKey::Entry(seq);
    env.storage().persistent().set(
        &key,
        &AuditEntry {
            seq,
            action,
            actor: actor.clone(),
            amount,
            timestamp: env.ledger().timestamp(),
        },
    );
    env.storage()
        .persistent()
        .extend_ttl(&key, PERSISTENT_THRESHOLD, PERSISTENT_EXTEND_TO);
    env.storage().instance().set(&AuditKey::Count, &(seq + 1));
}

/// Entries from sequence `start`, oldest first, at most [`MAX_PAGE`].
pub fn page(env: &Env, start: u64, limit: u32) -> Vec<AuditEntry> {
    let end = count(env).min(start.saturating_add(u64::from(limit.min(MAX_PAGE))));
    let mut out = Vec::new(env);
    for seq in start..end {
        let key = AuditKey::Entry(seq);
        if let Some(entry) = env.storage().persistent().get(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, PERSISTENT_THRESHOLD, PERSISTENT_EXTEND_TO);
            out.push_back(entry);
        }
    }
    out
}
