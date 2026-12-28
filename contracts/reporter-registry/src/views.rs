//! Read-only views for the reporter registry.

use plimsoll_types::{
    PendingReporter, PendingUpgrade, RegistryRole, ReporterInfo, ReporterMetadata, Role,
};
use soroban_sdk::{contractimpl, Address, BytesN, Env, Symbol, Vec};

use super::{
    bump_instance, configured_max_reporters, meets_minimum_stake, read_persistent, read_score,
    reporters, DataKey, DisputeRecord, ReporterRegistry, ReporterRegistryArgs,
    ReporterRegistryClient, DISPUTE_HOLDING_PERIOD_SECS, MAX_NAME_LEN, MAX_REPORTERS_PAGE_LIMIT,
    VERSION,
};

pub(crate) fn dispute_quorum_impl(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey::DisputeQuorum)
        .unwrap_or(1)
}

#[contractimpl]
impl ReporterRegistry {
    pub fn admin(env: Env) -> Address {
        super::admin(&env)
    }

    pub fn min_stake_stroops(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::MinStakeStroops)
            .unwrap_or(0)
    }

    pub fn has_minimum_stake(env: Env, reporter: Address) -> bool {
        meets_minimum_stake(&env, &reporter)
    }

    pub fn role_of(env: Env, reporter: Address) -> Option<Role> {
        read_persistent::<ReporterInfo>(&env, &DataKey::Reporter(reporter)).map(|info| info.role)
    }

    pub fn get_reporter(env: Env, reporter: Address) -> Option<ReporterInfo> {
        read_persistent(&env, &DataKey::Reporter(reporter))
    }

    pub fn reporter_count(env: Env) -> u32 {
        let mut count = 0u32;
        for reporter in reporters(&env).iter() {
            if env.storage().persistent().has(&DataKey::Reporter(reporter)) {
                count += 1;
            }
        }
        count
    }

    pub fn reporters(env: Env, start: u32, limit: u32) -> Vec<Address> {
        let index = reporters(&env);
        let take = limit.min(MAX_REPORTERS_PAGE_LIMIT);
        let mut out = Vec::new(&env);
        let mut i = start;
        while i < index.len() && out.len() < take {
            if let Some(address) = index.get(i) {
                out.push_back(address);
            }
            i += 1;
        }
        out
    }

    pub fn max_reporters(env: Env) -> u32 {
        configured_max_reporters(&env)
    }

    pub fn stake_of(env: Env, reporter: Address) -> i128 {
        read_persistent::<i128>(&env, &DataKey::Stake(reporter)).unwrap_or(0)
    }

    pub fn get_reporter_metadata(env: Env, reporter: Address) -> Option<ReporterMetadata> {
        read_persistent(&env, &DataKey::Metadata(reporter))
    }

    pub fn get_reporter_name(env: Env, reporter: Address) -> Option<Symbol> {
        read_persistent::<Symbol>(&env, &DataKey::ReporterDisplayName(reporter.clone()))
            .or_else(|| read_persistent::<Symbol>(&env, &DataKey::DisplayName(reporter)))
    }

    pub fn get_pending_reporter(env: Env, reporter: Address) -> Option<PendingReporter> {
        read_persistent(&env, &DataKey::PendingReporter(reporter))
    }

    pub fn is_reporter_active(env: Env, reporter: Address) -> bool {
        if !env
            .storage()
            .persistent()
            .has(&DataKey::Reporter(reporter.clone()))
        {
            return false;
        }
        let key = DataKey::Expiry(reporter);
        match read_persistent::<u64>(&env, &key) {
            Some(expires_at) => env.ledger().timestamp() < expires_at,
            None => true,
        }
    }

    pub fn dispute_quorum(env: Env) -> u32 {
        dispute_quorum_impl(&env)
    }

    pub fn get_dispute(env: Env, report_id: BytesN<32>) -> Option<DisputeRecord> {
        read_persistent(&env, &DataKey::Dispute(report_id))
    }

    pub fn access_tier(env: Env, address: Address) -> Option<RegistryRole> {
        if let Some(tier) =
            read_persistent::<RegistryRole>(&env, &DataKey::AccessRole(address.clone()))
        {
            return Some(tier);
        }
        if env.storage().persistent().has(&DataKey::Reporter(address)) {
            return Some(RegistryRole::Reporter);
        }
        None
    }

    pub fn get_reporter_score(env: Env, reporter: Address) -> i32 {
        read_score(&env, &reporter)
    }

    pub fn ledger(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::Ledger)
    }

    pub fn get_reporter_tags(env: Env, reporter: Address) -> Vec<Symbol> {
        read_persistent::<Vec<Symbol>>(&env, &DataKey::Tags(reporter))
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub fn get_reporters_by_category(env: Env, tag: Symbol) -> Vec<Address> {
        read_persistent::<Vec<Address>>(&env, &DataKey::Category(tag))
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub fn pending_upgrade(env: Env) -> Option<PendingUpgrade> {
        let proposed = env.storage().instance().get(&DataKey::PendingUpgrade);
        if proposed.is_some() {
            bump_instance(&env);
        }
        proposed
    }

    pub fn version(_env: Env) -> u32 {
        VERSION
    }
}

// Keep the constants used by validation-related docs checked at compile time.
const _: u32 = MAX_NAME_LEN;
const _: u64 = DISPUTE_HOLDING_PERIOD_SECS;
