//! Read-only views for the coverage ledger.
//!
//! Separating these from the write paths in `lib.rs` keeps the contract's
//! mutation surface small and makes it obvious which calls can be simulated
//! without changing state. The tier check inside [`pick_counting`] is lazy:
//! the registry is asked only about the report that would win a query.

use plimsoll_types::{
    coverage_bps as compute_bps, AssetRecord, Coverage, CoverageSnapshot, CoverageStatus,
    CoveredInfo, PendingUpgrade, ReserveReport, StaleInfo, SupplySnapshot, Tier,
    SECONDS_PER_LEDGER,
};
use soroban_sdk::{contractimpl, Address, Env, Vec};

use super::{
    alias_target, assets, best_report, best_report_as_of, bump_instance, counts_public,
    coverage_of, effective_supply, gather_reports_at, pick_counting, read_persistent, reporters,
    CoverageLedger, CoverageLedgerArgs, CoverageLedgerClient, DataKey, DisputeRecord, LedgerError,
    RecentReport, HISTORY_CAPACITY, MAX_ALL_REPORTS, MAX_PAIRS_PER_CALL, MAX_RECENT_REPORTS,
    MAX_REPORT_AGE_SECS, VERSION,
};
use soroban_sdk::panic_with_error;

/// Latest supply against the freshest report at `min_tier` or stronger.
pub(crate) fn coverage_impl(env: &Env, sac: &Address, min_tier: Tier) -> Option<Coverage> {
    let resolved = alias_target(env, sac, false);
    let supply = effective_supply(env, &resolved)?;
    let report = best_report(env, &resolved, min_tier)?;
    Some(coverage_of(&supply, &report))
}

/// The `CoverageStatus` answer, computed without touching a report tier when
/// the supply snapshot is already older than `max_age + grace`.
pub(crate) fn coverage_status_impl(
    env: &Env,
    sac: &Address,
    min_bps: u32,
    max_age: u64,
    min_tier: Tier,
) -> CoverageStatus {
    if super::paused_flag(env) {
        return CoverageStatus::Paused;
    }
    let resolved = alias_target(env, sac, false);
    let supply = match effective_supply(env, &resolved) {
        Some(supply) => supply,
        None => return CoverageStatus::Uncovered,
    };
    let now = env.ledger().timestamp();
    let grace_ledgers: u32 = env
        .storage()
        .instance()
        .get(&DataKey::TtlGrace)
        .unwrap_or(0);
    let grace_secs = u64::from(grace_ledgers).saturating_mul(SECONDS_PER_LEDGER);
    let supply_age = now.saturating_sub(supply.timestamp);
    if supply_age > max_age.saturating_add(grace_secs) {
        return CoverageStatus::Uncovered;
    }
    let report = match best_report(env, &resolved, min_tier) {
        Some(report) => report,
        None => return CoverageStatus::Uncovered,
    };
    let age = supply_age.max(now.saturating_sub(report.as_of));
    let bps = compute_bps(report.amount, supply.amount);
    if bps < min_bps {
        return CoverageStatus::Uncovered;
    }
    if age > max_age.saturating_add(grace_secs) {
        return CoverageStatus::Uncovered;
    }
    if age > max_age {
        return CoverageStatus::Stale(StaleInfo {
            last_bps: bps,
            age_ledgers: (age / SECONDS_PER_LEDGER).min(u32::MAX as u64) as u32,
        });
    }
    CoverageStatus::Covered(CoveredInfo { bps })
}

pub(crate) fn is_covered_impl(
    env: &Env,
    sac: &Address,
    min_bps: u32,
    max_age: u64,
    min_tier: Tier,
) -> bool {
    match coverage_status_impl(env, sac, min_bps, max_age, min_tier) {
        CoverageStatus::Paused => {
            panic_with_error!(env, LedgerError::Paused);
        }
        CoverageStatus::Covered(_) => true,
        CoverageStatus::Stale(_) | CoverageStatus::Uncovered => false,
    }
}

fn pair_page(env: &Env, start: u32, page: u32) -> Vec<(Address, Address)> {
    let mut out = Vec::new(env);
    if page == 0 {
        return out;
    }
    let mut index = 0u32;
    for asset in assets(env).iter() {
        let mut reported = Vec::new(env);
        for tier in Tier::ALL_DESC {
            for reporter in reporters(env, &asset, tier).iter() {
                if reported.contains(&reporter) {
                    continue;
                }
                reported.push_back(reporter.clone());
                if index < start {
                    index += 1;
                    continue;
                }
                out.push_back((asset.clone(), reporter));
                if out.len() == page {
                    return out;
                }
            }
        }
    }
    out
}

fn latest_for(env: &Env, sac: &Address, reporter: &Address) -> Option<ReserveReport> {
    let mut best: Option<ReserveReport> = None;
    for tier in Tier::ALL_DESC {
        for report in gather_reports_at(env, sac, tier, false).iter() {
            if &report.reporter != reporter {
                continue;
            }
            best = Some(match best {
                None => report,
                Some(current) => {
                    if report.as_of > current.as_of
                        || (report.as_of == current.as_of && report.tier > current.tier)
                    {
                        report
                    } else {
                        current
                    }
                }
            });
        }
    }
    best
}

#[contractimpl]
impl CoverageLedger {
    pub fn admin(env: Env) -> Address {
        super::admin(&env)
    }

    pub fn registry(env: Env) -> Address {
        super::registry(&env)
    }

    pub fn asset_count(env: Env) -> u32 {
        assets(&env).len()
    }

    pub fn get_asset(env: Env, sac: Address) -> Option<AssetRecord> {
        read_persistent(&env, &DataKey::Asset(sac))
    }

    pub fn get_supply(env: Env, sac: Address) -> Option<SupplySnapshot> {
        read_persistent(&env, &DataKey::Supply(sac))
    }

    pub fn get_alias(env: Env, asset: Address) -> Option<Address> {
        read_persistent(&env, &DataKey::Alias(asset))
    }

    pub fn get_report(env: Env, sac: Address, tier: Tier) -> Option<ReserveReport> {
        pick_counting(&env, &sac, gather_reports_at(&env, &sac, tier, false))
    }

    pub fn get_reports(env: Env, sac: Address) -> Vec<ReserveReport> {
        let mut out = Vec::new(&env);
        for tier in Tier::ALL_DESC {
            for report in gather_reports_at(&env, &sac, tier, false).iter() {
                if counts_public(&env, &sac, &report) {
                    out.push_back(report);
                }
            }
        }
        out
    }

    pub fn get_all_reports(env: Env, sac: Address) -> Vec<ReserveReport> {
        let now = env.ledger().timestamp();
        let mut out = Vec::new(&env);
        for tier in Tier::ALL_DESC {
            for report in gather_reports_at(&env, &sac, tier, false).iter() {
                if now.saturating_sub(report.as_of) <= MAX_REPORT_AGE_SECS
                    && counts_public(&env, &sac, &report)
                {
                    out.push_back(report);
                    if out.len() >= MAX_ALL_REPORTS {
                        return out;
                    }
                }
            }
        }
        out
    }

    pub fn reporter_last_post(env: Env, reporter: Address, asset: Address) -> Option<u64> {
        let mut last: Option<u64> = None;
        for tier in Tier::ALL_DESC {
            if let Some(legacy) =
                read_persistent::<ReserveReport>(&env, &DataKey::Report(asset.clone(), tier))
            {
                if legacy.reporter == reporter {
                    last = Some(last.map_or(legacy.posted_at, |seen| seen.max(legacy.posted_at)));
                }
            }
            if let Some(report) = read_persistent::<ReserveReport>(
                &env,
                &DataKey::ReportBy(asset.clone(), tier, reporter.clone()),
            ) {
                last = Some(last.map_or(report.posted_at, |seen| seen.max(report.posted_at)));
            }
        }
        last
    }

    pub fn asset_reporter_pairs(
        env: Env,
        cursor: Option<u32>,
        limit: u32,
    ) -> Vec<(Address, Address)> {
        pair_page(&env, cursor.unwrap_or(0), limit.min(MAX_PAIRS_PER_CALL))
    }

    pub fn last_updated(env: Env, asset: Address) -> Option<u64> {
        let resolved = alias_target(&env, &asset, false);
        let key = DataKey::Asset(resolved.clone());
        if !env.storage().persistent().has(&key) {
            return None;
        }
        env.storage().persistent().extend_ttl(
            &key,
            plimsoll_types::PERSISTENT_THRESHOLD,
            plimsoll_types::PERSISTENT_EXTEND_TO,
        );
        let mut latest: Option<u64> = None;
        for tier in Tier::ALL_DESC {
            for report in gather_reports_at(&env, &resolved, tier, false).iter() {
                latest = Some(match latest {
                    None => report.posted_at,
                    Some(seen) => seen.max(report.posted_at),
                });
            }
        }
        latest
    }

    pub fn get_all_latest_reports(env: Env, cursor: Option<u32>, limit: u32) -> Vec<ReserveReport> {
        let mut out = Vec::new(&env);
        for (asset, reporter) in
            pair_page(&env, cursor.unwrap_or(0), limit.min(MAX_PAIRS_PER_CALL)).iter()
        {
            if let Some(report) = latest_for(&env, &asset, &reporter) {
                out.push_back(report);
            }
        }
        out
    }

    pub fn coverage(env: Env, sac: Address, min_tier: Tier) -> Option<Coverage> {
        coverage_impl(&env, &sac, min_tier)
    }

    pub fn coverage_bps(env: Env, sac: Address, max_age: u64) -> Option<u128> {
        let resolved = alias_target(&env, &sac, false);
        let supply = effective_supply(&env, &resolved)?;
        let report = best_report(&env, &resolved, Tier::Transcribed)?;
        let now = env.ledger().timestamp();
        if now.saturating_sub(supply.timestamp) > max_age
            || now.saturating_sub(report.as_of) > max_age
        {
            return None;
        }
        Some(u128::from(compute_bps(report.amount, supply.amount)))
    }

    pub fn is_covered(env: Env, sac: Address, min_bps: u32, max_age: u64, min_tier: Tier) -> bool {
        is_covered_impl(&env, &sac, min_bps, max_age, min_tier)
    }

    pub fn is_covered_at(
        env: Env,
        sac: Address,
        min_bps: u32,
        max_age: u64,
        min_tier: Tier,
        as_of_ledger: u32,
    ) -> bool {
        let current_ledger = env.ledger().sequence();
        if as_of_ledger > current_ledger {
            panic_with_error!(&env, LedgerError::FutureLedger);
        }
        if super::paused_flag(&env) {
            panic_with_error!(&env, LedgerError::Paused);
        }
        let resolved = alias_target(&env, &sac, false);
        let supply = match super::posted_supply_at_ledger(&env, &resolved, as_of_ledger, false) {
            Some(supply) => supply,
            None => return false,
        };
        let report = match best_report_as_of(&env, &resolved, min_tier, as_of_ledger, false) {
            Some(report) => report,
            None => return false,
        };
        let elapsed = u64::from(current_ledger - as_of_ledger).saturating_mul(SECONDS_PER_LEDGER);
        let as_of_timestamp = env.ledger().timestamp().saturating_sub(elapsed);
        let age = as_of_timestamp
            .saturating_sub(supply.timestamp)
            .max(as_of_timestamp.saturating_sub(report.as_of));
        age <= max_age && compute_bps(report.amount, supply.amount) >= min_bps
    }

    pub fn coverage_status(
        env: Env,
        sac: Address,
        min_bps: u32,
        max_age: u64,
        min_tier: Tier,
    ) -> CoverageStatus {
        coverage_status_impl(&env, &sac, min_bps, max_age, min_tier)
    }

    pub fn ttl_grace(env: Env) -> u32 {
        let grace = env
            .storage()
            .instance()
            .get(&DataKey::TtlGrace)
            .unwrap_or(0u32);
        if grace > 0 {
            bump_instance(&env);
        }
        grace
    }

    pub fn historical_coverage_bps(
        env: Env,
        asset: Address,
        max_age: u32,
        as_of_ledger: u32,
    ) -> Option<u128> {
        let current_ledger = env.ledger().sequence();
        if as_of_ledger > current_ledger {
            return None;
        }
        let resolved = alias_target(&env, &asset, false);
        let supply = super::posted_supply_at_ledger(&env, &resolved, as_of_ledger, false)?;
        let report = best_report_as_of(&env, &resolved, Tier::Transcribed, as_of_ledger, false)?;
        let supply_posted =
            read_persistent::<u32>(&env, &DataKey::SupplyPostedLedger(resolved.clone()))
                .unwrap_or(current_ledger);
        let report_posted = read_persistent::<u32>(
            &env,
            &DataKey::ReportPostedLedger(resolved.clone(), report.tier, report.reporter.clone()),
        )
        .unwrap_or(current_ledger);
        if as_of_ledger.saturating_sub(supply_posted) > max_age
            || as_of_ledger.saturating_sub(report_posted) > max_age
        {
            return None;
        }
        Some(u128::from(compute_bps(report.amount, supply.amount)))
    }

    pub fn get_coverage_snapshot(env: Env, sac: Address, as_of_ledger: u32) -> Option<Coverage> {
        if as_of_ledger > env.ledger().sequence() {
            panic_with_error!(&env, LedgerError::FutureLedger);
        }
        let resolved = alias_target(&env, &sac, true);
        let supply = super::posted_supply_at_ledger(&env, &resolved, as_of_ledger, true)?;
        let report = best_report_as_of(&env, &resolved, Tier::Transcribed, as_of_ledger, true)?;
        Some(coverage_of(&supply, &report))
    }

    pub fn is_paused(env: Env) -> bool {
        super::paused_flag(&env)
    }

    pub fn native_supply_token(env: Env, sac: Address) -> Option<Address> {
        read_persistent(&env, &DataKey::NativeSupply(sac))
    }

    pub fn get_recent_reports(env: Env, n: u32) -> Vec<RecentReport> {
        let cap = n.min(MAX_RECENT_REPORTS);
        let all: Vec<RecentReport> =
            read_persistent(&env, &DataKey::RecentReports).unwrap_or_else(|| Vec::new(&env));
        let len = all.len().min(cap);
        let mut out = Vec::new(&env);
        for i in 0..len {
            out.push_back(all.get(i).unwrap_or_else(|| unreachable!()));
        }
        out
    }

    pub fn get_coverage_history(env: Env, sac: Address, limit: u32) -> Vec<CoverageSnapshot> {
        let head: u32 =
            read_persistent::<u32>(&env, &DataKey::HistoryHead(sac.clone())).unwrap_or(0);
        let count: u32 =
            read_persistent::<u32>(&env, &DataKey::HistoryCount(sac.clone())).unwrap_or(0);
        let take = limit.min(count).min(HISTORY_CAPACITY);
        let mut out = Vec::new(&env);
        for i in 0..take {
            let slot = head.wrapping_sub(i + 1) % HISTORY_CAPACITY;
            if let Some(snap) =
                read_persistent::<CoverageSnapshot>(&env, &DataKey::HistorySlot(sac.clone(), slot))
            {
                out.push_back(snap);
            }
        }
        out
    }

    pub fn get_dispute_status(env: Env, sac: Address, as_of: u64) -> Option<DisputeRecord> {
        read_persistent(&env, &DataKey::Dispute(sac, as_of))
    }

    pub fn get_dispute_hold(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::DisputeHold)
            .unwrap_or(super::DEFAULT_DISPUTE_HOLD_LEDGERS)
    }

    pub fn min_doc_uri_len(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MinDocUriLen)
            .unwrap_or(super::DEFAULT_MIN_DOC_URI_LEN)
    }

    pub fn get_issuer_delegate(env: Env, sac: Address) -> Option<Address> {
        read_persistent(&env, &DataKey::IssuerDelegate(sac))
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
