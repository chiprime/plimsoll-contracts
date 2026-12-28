extern crate std;

use super::*;
use plimsoll_types::ReporterEntry;
use reporter_registry::{ReporterRegistry, ReporterRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, AuthorizedFunction, Events, Ledger as _, MockAuth, MockAuthInvoke},
    token::StellarAssetClient,
    xdr::{ContractEventBody, ScErrorCode, ScErrorType},
    Address, Bytes, BytesN, Env, Error, IntoVal, Map, String, Symbol, TryFromVal, Val,
};

const T0: u64 = 1_700_000_000;
const UNIT: i128 = 10_000_000;
const UPGRADE_WASM: &[u8] = include_bytes!("../../../testdata/upgrade.wasm");

#[allow(dead_code)]
fn upgrade_fixture_wasm() -> std::vec::Vec<u8> {
    const VENDORED: &[u8] =
        include_bytes!("../../upgrade-fixture-ledger/testdata/upgrade_fixture_ledger.wasm");
    let built = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/wasm32v1-none/release/upgrade_fixture_ledger.wasm");
    std::fs::read(built).unwrap_or_else(|_| VENDORED.to_vec())
}

#[allow(dead_code)]
fn upload_upgrade_fixture(env: &Env) -> BytesN<32> {
    env.deployer()
        .upload_contract_wasm(Bytes::from_slice(env, &upgrade_fixture_wasm()))
}

#[allow(dead_code)]
struct Fixture {
    env: Env,
    admin: Address,
    ledger: CoverageLedgerClient<'static>,
    registry: ReporterRegistryClient<'static>,
    sac: Address,
    issuer: Address,
    poster: Address,
    auditor: Address,
    transcriber: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(T0);
    env.ledger().set_sequence_number(1_000);

    let admin = Address::generate(&env);
    let registry_id = env.register(ReporterRegistry, (admin.clone(),));
    let registry = ReporterRegistryClient::new(&env, &registry_id);
    let ledger_id = env.register(CoverageLedger, (admin.clone(), registry_id.clone()));
    let ledger = CoverageLedgerClient::new(&env, &ledger_id);

    // The SAC admin is a contract address; the asset's issuer is the G-account
    // the test host creates, which is what `name()` reports.
    let sac_admin = Address::generate(&env);
    let handle = env.register_stellar_asset_contract_v2(sac_admin);
    let sac = handle.address();
    let issuer = handle.issuer().address();

    let poster = Address::generate(&env);
    let auditor = Address::generate(&env);
    let transcriber = Address::generate(&env);
    registry.set_reporter(
        &poster,
        &Role::SupplyPoster,
        &String::from_str(&env, "indexer"),
    );
    registry.set_reporter(
        &auditor,
        &Role::Auditor,
        &String::from_str(&env, "Acme Audit"),
    );
    registry.set_reporter(
        &transcriber,
        &Role::Transcriber,
        &String::from_str(&env, "volunteer"),
    );

    Fixture {
        env,
        admin,
        ledger,
        registry,
        sac,
        issuer,
        poster,
        auditor,
        transcriber,
    }
}

fn hash(env: &Env, byte: u8) -> BytesN<32> {
    BytesN::from_array(env, &[byte; 32])
}

fn uri(env: &Env) -> String {
    String::from_str(env, "https://example.org/attestation-2026-09.pdf")
}

/// The most recent event emitted by the ledger, decoded into the same
/// `Vec<Val>` topics and `Map<Symbol, Val>` data the indexer sees.
fn last_ledger_event(f: &Fixture) -> (Vec<Val>, Map<Symbol, Val>) {
    let events = f.env.events().all().filter_by_contract(&f.ledger.address);
    let event = events.events().last().expect("an event was emitted");
    let ContractEventBody::V0(body) = &event.body;
    let mut topics = Vec::new(&f.env);
    for topic in body.topics.iter() {
        topics.push_back(Val::try_from_val(&f.env, topic).unwrap());
    }
    let data = Val::try_from_val(&f.env, &body.data).unwrap();
    (topics, Map::try_from_val(&f.env, &data).unwrap())
}

fn last_ledger_topics(f: &Fixture) -> Vec<Val> {
    let events = f.env.events().all().filter_by_contract(&f.ledger.address);
    let event = events.events().last().expect("an event was emitted");
    let ContractEventBody::V0(body) = &event.body;
    let mut topics = Vec::new(&f.env);
    for topic in body.topics.iter() {
        topics.push_back(Val::try_from_val(&f.env, topic).unwrap());
    }
    topics
}

fn listed() -> Fixture {
    let f = setup();
    f.ledger.list_asset(&f.sac);
    f
}

// ---- list_asset -----------------------------------------------------------

#[test]
fn list_asset_reads_code_and_issuer_from_sac() {
    let f = setup();
    let record = f.ledger.list_asset(&f.sac);
    assert_eq!(record.issuer, f.issuer);
    assert_eq!(record.sac, f.sac);
    assert_eq!(record.listed_at, T0);
    assert!(!record.code.is_empty());
    assert_eq!(f.ledger.get_asset(&f.sac), Some(record));
}

#[test]
fn list_asset_twice_fails() {
    let f = listed();
    let res = f.ledger.try_list_asset(&f.sac);
    assert_eq!(res, Err(Ok(LedgerError::AlreadyListed.into())));
}

#[test]
fn list_asset_rejects_wasm_contract() {
    let f = setup();
    // The registry is a Wasm-style contract, not a Stellar Asset Contract.
    let res = f.ledger.try_list_asset(&f.registry.address);
    assert_eq!(res, Err(Ok(LedgerError::NotAStellarAsset.into())));
}

#[test]
fn list_asset_rejects_account_address() {
    let f = setup();
    let res = f.ledger.try_list_asset(&Address::generate(&f.env));
    assert!(res.is_err());
}

#[test]
fn asset_count_is_zero_on_a_fresh_ledger() {
    let f = setup();
    assert_eq!(f.ledger.asset_count(), 0);
}

#[test]
fn asset_count_increments_per_listed_asset() {
    let f = setup();
    f.ledger.list_asset(&f.sac, &None);
    assert_eq!(f.ledger.asset_count(), 1);

    let second_admin = Address::generate(&f.env);
    let second_sac = f
        .env
        .register_stellar_asset_contract_v2(second_admin)
        .address();
    f.ledger.list_asset(&second_sac, &None);
    assert_eq!(f.ledger.asset_count(), 2);
}

#[test]
fn parse_rejects_native_and_malformed() {
    let env = Env::default();
    assert!(parse_sac_name(&env, &String::from_str(&env, "native")).is_none());
    assert!(parse_sac_name(&env, &String::from_str(&env, "USDC")).is_none());
    let no_code = std::format!(":{}", "G".repeat(56));
    assert!(parse_sac_name(&env, &String::from_str(&env, &no_code)).is_none());
    let long_code = std::format!("ABCDEFGHIJKLM:{}", "G".repeat(56));
    assert!(parse_sac_name(&env, &String::from_str(&env, &long_code)).is_none());
}

#[test]
fn parse_accepts_real_name() {
    let env = Env::default();
    let name = "USDC:GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN";
    let (code, issuer) = parse_sac_name(&env, &String::from_str(&env, name)).unwrap();
    assert_eq!(code, String::from_str(&env, "USDC"));
    assert_eq!(
        issuer.to_string(),
        String::from_str(
            &env,
            "GA5ZSEJYB37JRC5AVCIA5MOP4RHTM335X2KGX3IHOJAPP5RE34K4KZVN"
        )
    );
}

// ---- events ---------------------------------------------------------------

#[test]
fn asset_listed_event_matches_the_documented_layout() {
    let f = setup();
    let record = f.ledger.list_asset(&f.sac);

    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> =
        (Symbol::new(&f.env, "asset_listed"), f.sac.clone()).into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let expected_data = Map::from_array(
        &f.env,
        [
            (
                Symbol::new(&f.env, "code"),
                record.code.clone().into_val(&f.env),
            ),
            (
                Symbol::new(&f.env, "issuer"),
                record.issuer.clone().into_val(&f.env),
            ),
        ],
    );
    assert_eq!(data, expected_data);
}

#[test]
fn supply_posted_event_matches_the_documented_layout() {
    let f = listed();
    let amount = 1_000 * UNIT;
    let ledger = 990u32;
    let breakdown_hash = hash(&f.env, 1);
    f.ledger
        .post_supply(&f.poster, &f.sac, &amount, &ledger, &breakdown_hash);

    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> =
        (Symbol::new(&f.env, "supply_posted"), f.sac.clone()).into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let expected_data = Map::from_array(
        &f.env,
        [
            (Symbol::new(&f.env, "amount"), amount.into_val(&f.env)),
            (Symbol::new(&f.env, "ledger"), ledger.into_val(&f.env)),
            (
                Symbol::new(&f.env, "breakdown_hash"),
                breakdown_hash.into_val(&f.env),
            ),
            (
                Symbol::new(&f.env, "poster"),
                f.poster.clone().into_val(&f.env),
            ),
        ],
    );
    assert_eq!(data, expected_data);
}

#[test]
fn reserve_posted_event_matches_the_documented_layout() {
    let f = listed();
    let amount = UNIT;
    let as_of = T0 - 60;
    let doc_hash = hash(&f.env, 2);
    let doc_uri = uri(&f.env);
    f.ledger
        .post_reserve(&f.auditor, &f.sac, &amount, &as_of, &doc_hash, &doc_uri);

    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> = (
        Symbol::new(&f.env, "reserve_posted"),
        f.sac.clone(),
        Tier::AuditorSigned,
    )
        .into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let expected_data = Map::from_array(
        &f.env,
        [
            (Symbol::new(&f.env, "amount"), amount.into_val(&f.env)),
            (Symbol::new(&f.env, "as_of"), as_of.into_val(&f.env)),
            (
                Symbol::new(&f.env, "reporter"),
                f.auditor.clone().into_val(&f.env),
            ),
            (Symbol::new(&f.env, "doc_hash"), doc_hash.into_val(&f.env)),
            (Symbol::new(&f.env, "doc_uri"), doc_uri.into_val(&f.env)),
        ],
    );
    assert_eq!(data, expected_data);
}

#[test]
fn admin_transferred_event_matches_the_documented_layout() {
    let f = setup();
    let next = Address::generate(&f.env);
    f.ledger.transfer_admin(&next);

    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> =
        (Symbol::new(&f.env, "admin_transferred"), next).into_val(&f.env);
    assert_eq!(topics, expected_topics);
    assert_eq!(data, Map::<Symbol, Val>::new(&f.env));
}

// ---- post_supply ----------------------------------------------------------

#[test]
fn post_supply_stores_snapshot() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(1_000 * UNIT), &990, &hash(&f.env, 1));
    let s = f.ledger.get_supply(&f.sac).unwrap();
    assert_eq!(s.amount, 1_000 * UNIT);
    assert_eq!(s.ledger, 990);
    assert_eq!(s.timestamp, T0);
    assert_eq!(s.poster, f.poster);
}

#[test]
fn post_supply_requires_poster_role() {
    let f = listed();
    let res = f
        .ledger
        .try_post_supply(&f.auditor, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::NotSupplyPoster.into())));
}

#[test]
fn post_supply_rejects_poster_below_minimum_stake() {
    let f = listed();
    let stake = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env));
    f.registry.set_stake_requirement(&stake.address(), &100);
    StellarAssetClient::new(&f.env, &stake.address()).mint(&f.poster, &99);

    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::InsufficientStake.into())));
    assert_eq!(f.ledger.get_supply(&f.sac), None);
}

#[test]
fn post_supply_requires_listed_asset() {
    let f = setup();
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::AssetNotListed.into())));
}

#[test]
fn post_supply_rejects_negative() {
    let f = listed();
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &-1, &990, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::InvalidAmount.into())));
}

#[test]
fn post_supply_rejects_future_ledger() {
    let f = listed();
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &1_001, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::FutureLedger.into())));
}

#[test]
fn post_supply_accepts_snapshot_at_maximum_age() {
    let f = listed();
    let ledger = 1_000 - MAX_SUPPLY_LEDGER_AGE;
    f.ledger
        .post_supply(&f.poster, &f.sac, &UNIT, &ledger, &hash(&f.env, 1));
    assert_eq!(f.ledger.get_supply(&f.sac).unwrap().ledger, ledger);
}

#[test]
fn post_supply_rejects_snapshot_older_than_maximum_age() {
    let f = listed();
    let ledger = 1_000 - MAX_SUPPLY_LEDGER_AGE - 1;
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &ledger, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::LedgerTooOld.into())));
}

#[test]
fn post_supply_must_move_forward() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 2));
    assert_eq!(res, Err(Ok(LedgerError::StaleLedger.into())));
}

#[test]
fn revoked_poster_cannot_post() {
    let f = listed();
    f.registry.revoke(&f.poster);
    let res = f
        .ledger
        .try_post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    assert_eq!(res, Err(Ok(LedgerError::NotSupplyPoster.into())));
}

// ---- post_reserve ---------------------------------------------------------

#[test]
fn issuer_report_is_issuer_signed() {
    let f = listed();
    let tier = f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(1_000 * UNIT),
        &(T0 - 60),
        &hash(&f.env, 9),
        &uri(&f.env),
    );
    assert_eq!(tier, Tier::IssuerSigned);
    let r = f.ledger.get_report(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(r.amount, 1_000 * UNIT);
    assert_eq!(r.reporter, f.issuer);
    assert_eq!(r.posted_at, T0);
}

#[test]
fn auditor_and_transcriber_tiers() {
    let f = listed();
    let a = f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    let t = f.ledger.post_reserve(
        &f.transcriber,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    assert_eq!(a, Tier::AuditorSigned);
    assert_eq!(t, Tier::Transcribed);
}

#[test]
fn stranger_cannot_report() {
    let f = listed();
    let res = f.ledger.try_post_reserve(
        &Address::generate(&f.env),
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::NotReporter.into())));
}

#[test]
fn supply_poster_cannot_report_reserves() {
    let f = listed();
    let res = f.ledger.try_post_reserve(
        &f.poster,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::NotReporter.into())));
}

#[test]
fn report_rejects_future_as_of() {
    let f = listed();
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &(T0 + 1),
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::FutureTimestamp.into())));
}

#[test]
fn report_must_move_forward_per_tier() {
    let f = listed();
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::StaleReport.into())));
    // A different tier at the same timestamp is fine.
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 3),
        &uri(&f.env),
    );
}

#[test]
fn report_rejects_empty_uri() {
    let f = listed();
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &String::from_str(&f.env, ""),
    );
    assert_eq!(res, Err(Ok(LedgerError::InvalidUri.into())));
}

#[test]
fn report_rejects_negative_amount() {
    let f = listed();
    let res =
        f.ledger
            .try_post_reserve(&f.auditor, &f.sac, &-5, &T0, &hash(&f.env, 1), &uri(&f.env));
    assert_eq!(res, Err(Ok(LedgerError::InvalidAmount.into())));
}

/// Posts `amount` as an auditor report against a supply of `supply`, returning
/// what `try_post_reserve` gave back so a caller can assert on the error.
type TryReserve = Result<
    Result<Tier, soroban_sdk::ConversionError>,
    Result<soroban_sdk::Error, soroban_sdk::InvokeError>,
>;

fn report_against_supply(f: &Fixture, supply: i128, amount: i128) -> TryReserve {
    f.ledger
        .post_supply(&f.poster, &f.sac, &supply, &990, &hash(&f.env, 1));
    f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &amount,
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    )
}

// The slip this guards against: 1,020 reserves typed in whole units rather
// than the 7-decimal units the contract counts in. The asset would read as
// 0.00% covered, which is what a collapse of backing looks like too.
#[test]
fn report_rejects_a_figure_typed_in_whole_units() {
    let f = listed();
    let res = report_against_supply(&f, 1_000 * UNIT, 1_020);
    assert_eq!(res, Err(Ok(LedgerError::ImplausibleAmount.into())));
}

#[test]
fn report_accepts_the_narrowest_plausible_coverage() {
    let f = listed();
    // 1 unit of reserves against 10,000 of supply is exactly 1 bps.
    assert!(report_against_supply(&f, 10_000 * UNIT, UNIT).is_ok());
}

#[test]
fn report_rejects_coverage_below_the_narrowest() {
    let f = listed();
    // One stroop less rounds to 0 bps.
    let res = report_against_supply(&f, 10_000 * UNIT, UNIT - 1);
    assert_eq!(res, Err(Ok(LedgerError::ImplausibleAmount.into())));
}

#[test]
fn report_accepts_the_widest_plausible_coverage() {
    let f = listed();
    // 100 units against 1 is 1,000,000 bps, or 10,000%.
    assert!(report_against_supply(&f, UNIT, 100 * UNIT).is_ok());
}

#[test]
fn report_rejects_coverage_above_the_widest() {
    let f = listed();
    // 1,000,001 bps: the smallest figure over the ceiling.
    let res = report_against_supply(&f, UNIT, 100 * UNIT + 1_000);
    assert_eq!(res, Err(Ok(LedgerError::ImplausibleAmount.into())));
}

// ---- admin-set coverage ceiling (issue #129) ----

#[test]
fn ceiling_defaults_to_the_plausibility_ceiling() {
    let f = listed();
    assert_eq!(f.ledger.max_coverage_bps(), MAX_PLAUSIBLE_BPS);
}

#[test]
fn report_rejects_coverage_above_the_admin_ceiling() {
    let f = listed();
    f.ledger.set_max_coverage_bps(&20_000u32);
    // 201% against a 200% ceiling.
    let res = report_against_supply(&f, 100 * UNIT, 201 * UNIT);
    assert_eq!(res, Err(Ok(LedgerError::CoverageAboveCeiling.into())));
}

#[test]
fn report_accepts_coverage_exactly_at_the_admin_ceiling() {
    let f = listed();
    f.ledger.set_max_coverage_bps(&20_000u32);
    assert!(report_against_supply(&f, 100 * UNIT, 200 * UNIT).is_ok());
}

// A ceiling cannot rescue a figure the plausibility window already refuses:
// that check runs first and its error is the one the caller sees.
#[test]
fn the_plausibility_window_is_checked_before_the_ceiling() {
    let f = listed();
    f.ledger.set_max_coverage_bps(&MAX_PLAUSIBLE_BPS);
    let res = report_against_supply(&f, UNIT, 100 * UNIT + 1_000);
    assert_eq!(res, Err(Ok(LedgerError::ImplausibleAmount.into())));
}

#[test]
fn raising_the_ceiling_leaves_stored_figures_alone() {
    let f = listed();
    f.ledger.set_max_coverage_bps(&20_000u32);
    assert!(report_against_supply(&f, 100 * UNIT, 200 * UNIT).is_ok());
    f.ledger.set_max_coverage_bps(&10_000u32);
    // The stored report still reads back at 200%.
    assert_eq!(f.ledger.max_coverage_bps(), 10_000);
    assert!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned).is_some());
}

// With no snapshot there is nothing to judge a figure against, and refusing
// reports until someone posts supply would stop an asset being described at
// all.
#[test]
fn report_skips_the_plausibility_check_when_no_supply_is_posted() {
    let f = listed();
    f.ledger
        .post_reserve(&f.auditor, &f.sac, &1, &T0, &hash(&f.env, 1), &uri(&f.env));
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .amount,
        1
    );
}

// No reserves at all is a statement the protocol exists to carry, and unlike a
// small non-zero figure it cannot be a unit slip.
#[test]
fn report_accepts_zero_reserves() {
    let f = listed();
    assert!(report_against_supply(&f, 1_000 * UNIT, 0).is_ok());
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap().bps,
        0
    );
}

// ---- get_reports ----------------------------------------------------------

#[test]
fn get_reports_is_empty_when_nothing_is_posted() {
    let f = listed();
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
}

#[test]
fn get_reports_returns_the_one_posted_tier() {
    let f = listed();
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(1_000 * UNIT),
        &(T0 - 60),
        &hash(&f.env, 9),
        &uri(&f.env),
    );
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 1);
    let only = reports.get(0).unwrap();
    assert_eq!(only.tier, Tier::IssuerSigned);
    assert_eq!(only.amount, 1_000 * UNIT);
}

#[test]
fn get_reports_returns_every_tier_strongest_first() {
    let f = listed();
    f.ledger.post_reserve(
        &f.transcriber,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(2 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &(3 * UNIT),
        &T0,
        &hash(&f.env, 3),
        &uri(&f.env),
    );
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 3);
    assert_eq!(reports.get(0).unwrap().tier, Tier::AuditorSigned);
    assert_eq!(reports.get(1).unwrap().tier, Tier::IssuerSigned);
    assert_eq!(reports.get(2).unwrap().tier, Tier::Transcribed);
    // Same order as calling get_report once per tier.
    for report in reports.iter() {
        assert_eq!(f.ledger.get_report(&f.sac, &report.tier), Some(report));
    }
}

#[test]
fn get_reports_keeps_the_latest_per_tier() {
    let f = listed();
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &UNIT,
        &(T0 - 600),
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(5 * UNIT),
        &(T0 - 60),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports.get(0).unwrap().amount, 5 * UNIT);
}

#[test]
fn get_reports_on_an_unlisted_asset_is_empty() {
    let f = setup();
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
}

// ---- coverage / is_covered ------------------------------------------------

#[test]
fn coverage_none_without_data() {
    let f = listed();
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
    f.ledger
        .post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
}

#[test]
fn coverage_computes_bps() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(1_000 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &(1_020 * UNIT),
        &(T0 - 100),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.bps, 10_200);
    assert_eq!(c.tier, Tier::AuditorSigned);
    assert_eq!(c.supply, 1_000 * UNIT);
    assert_eq!(c.reserves, 1_020 * UNIT);
    assert_eq!(c.supply_ledger, 990);
    assert_eq!(c.report_as_of, T0 - 100);
}

#[test]
fn coverage_prefers_freshest_report_at_or_above_min_tier() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    // Older audit says 90%, newer transcription says 101%.
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &(90 * UNIT),
        &(T0 - 1_000),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.transcriber,
        &f.sac,
        &(101 * UNIT),
        &(T0 - 10),
        &hash(&f.env, 3),
        &uri(&f.env),
    );
    let any = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(any.tier, Tier::Transcribed);
    assert_eq!(any.bps, 10_100);
    let audited = f.ledger.coverage(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(audited.tier, Tier::AuditorSigned);
    assert_eq!(audited.bps, 9_000);
}

#[test]
fn coverage_tie_goes_to_stronger_tier() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.transcriber,
        &f.sac,
        &(50 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 3),
        &uri(&f.env),
    );
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.tier, Tier::IssuerSigned);
}

#[test]
fn is_covered_checks_ratio_age_and_tier() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let day = 86_400;
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_001, &day, &Tier::Transcribed));
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::AuditorSigned));

    // Two days later both inputs are stale (no grace set → Uncovered).
    f.env.ledger().set_timestamp(T0 + 2 * day);
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &(3 * day), &Tier::Transcribed));
}

/// is_covered uses `bps >= min_bps` (inclusive boundary).
/// An asset whose coverage ratio equals min_bps exactly must return true,
/// and one bps below must return false. See SPEC.md "is_covered" rules.
#[test]
fn is_covered_at_filters_figures_by_posting_ledger() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.env.ledger().set_sequence_number(1_010);
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    assert!(!f
        .ledger
        .is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_000,));
    assert!(f
        .ledger
        .is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_010,));
}

#[test]
fn is_covered_at_cannot_reconstruct_replaced_reports() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    assert!(f
        .ledger
        .is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_000,));

    f.env.ledger().set_sequence_number(1_010);
    f.env.ledger().set_timestamp(T0 + 50);
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &(T0 + 50),
        &hash(&f.env, 3),
        &uri(&f.env),
    );
    assert!(!f
        .ledger
        .is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_005,));
}

#[test]
fn is_covered_at_rejects_a_future_ledger() {
    let f = listed();
    assert_eq!(
        f.ledger
            .try_is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_001),
        Err(Ok(LedgerError::FutureLedger.into()))
    );
}

#[test]
fn is_covered_at_propagates_pause() {
    let f = listed();
    f.ledger.pause();
    assert_eq!(
        f.ledger
            .try_is_covered_at(&f.sac, &10_000, &86_400, &Tier::Transcribed, &1_000,),
        Err(Ok(LedgerError::Paused.into()))
    );
}

#[test]
fn is_covered_exact_bps_boundary_is_inclusive() {
    let f = listed();
    // 100 reserves against 100 supply → exactly 10_000 bps (100 %).
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let day = 86_400u64;
    // Exactly at the boundary → covered.
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
    // One bps above the actual coverage → not covered.
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_001, &day, &Tier::Transcribed));
}

#[test]
fn is_covered_false_for_unlisted() {
    let f = setup();
    assert!(!f
        .ledger
        .is_covered(&f.sac, &0, &u64::MAX, &Tier::Transcribed));
}

#[test]
fn ttl_grace_is_advisory_and_never_extends_is_covered() {
    let f = covered();
    f.ledger.set_ttl_grace(&17_280u32);

    let day = 86_400u64;
    f.env.ledger().set_timestamp(T0 + day);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
    // One second past max_age the gate closes, whatever the grace window says.
    f.env.ledger().set_timestamp(T0 + day + 1);
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
    assert!(matches!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &day, &Tier::Transcribed),
        CoverageStatus::Stale(_)
    ));
}

#[test]
fn set_ttl_grace_stores_and_ttl_grace_reads_back() {
    let f = setup();
    assert_eq!(f.ledger.ttl_grace(), 0);
    f.ledger.set_ttl_grace(&1_000u32);
    assert_eq!(f.ledger.ttl_grace(), 1_000);
    f.ledger.set_ttl_grace(&0u32);
    assert_eq!(f.ledger.ttl_grace(), 0);
}

#[test]
fn zero_supply_counts_as_covered() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &0, &990, &hash(&f.env, 1));
    f.ledger
        .post_reserve(&f.issuer, &f.sac, &0, &T0, &hash(&f.env, 2), &uri(&f.env));
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.bps, u32::MAX);
}

// ---- asset aliasing (#80) -------------------------------------------------

fn second_sac(f: &Fixture) -> Address {
    let handle = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env));
    let sac = handle.address();
    f.ledger.list_asset(&sac);
    sac
}

#[test]
fn alias_asset_redirects_coverage_queries() {
    let f = listed();
    let new_sac = second_sac(&f);
    supply(&f, 100 * UNIT);

    // Post supply and reserve for the new asset (use auditor; f.issuer is new_sac's issuer only
    // when the SAC admin happens to match, but here we use the registered auditor to be safe).
    f.ledger
        .post_supply(&f.poster, &new_sac, &(100 * UNIT), &990, &hash(&f.env, 10));
    f.ledger.post_reserve(
        &f.auditor,
        &new_sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 11),
        &uri(&f.env),
    );

    // Before aliasing, old SAC has no data.
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);

    f.ledger.alias_asset(&f.sac, &new_sac);
    assert_eq!(f.ledger.get_alias(&f.sac), Some(new_sac.clone()));

    // After aliasing, coverage and is_covered transparently use new_sac.
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.bps, 10_000);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
}

#[test]
fn alias_asset_requires_both_assets_listed() {
    let f = listed();
    let unlisted = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address();
    let res = f.ledger.try_alias_asset(&f.sac, &unlisted);
    assert_eq!(res, Err(Ok(LedgerError::AssetNotListed.into())));
}

#[test]
fn alias_asset_rejects_self_alias() {
    let f = listed();
    let res = f.ledger.try_alias_asset(&f.sac, &f.sac);
    assert_eq!(res, Err(Ok(LedgerError::SelfAlias.into())));
}

#[test]
fn alias_asset_requires_admin_auth() {
    let f = listed();
    let new_sac = second_sac(&f);
    let non_admin = Address::generate(&f.env);
    authorise_only(
        &f,
        &[(
            &non_admin,
            "alias_asset",
            (f.sac.clone(), new_sac.clone()).into_val(&f.env),
        )],
    );
    assert_eq!(
        f.ledger.try_alias_asset(&f.sac, &new_sac),
        Err(Ok(auth_failure()))
    );
}

#[test]
fn alias_follows_the_whole_chain() {
    let f = listed();
    let mid = second_sac(&f);
    let handle = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env));
    let end = handle.address();
    f.ledger.list_asset(&end);

    // Supply + reserve only on `end` (use auditor since we don't have end's issuer).
    f.ledger
        .post_supply(&f.poster, &end, &(100 * UNIT), &990, &hash(&f.env, 20));
    f.ledger.post_reserve(
        &f.auditor,
        &end,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 21),
        &uri(&f.env),
    );

    // Chain: sac → mid → end, followed the whole way.
    f.ledger.alias_asset(&f.sac, &mid);
    f.ledger.alias_asset(&mid, &end);

    assert_eq!(f.ledger.canonical_asset(&f.sac), end);
    assert_eq!(f.ledger.canonical_asset(&mid), end);
    assert_eq!(f.ledger.canonical_asset(&end), end);

    // Both ends of the chain resolve to `end`, where the data lives.
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
    assert!(f
        .ledger
        .is_covered(&mid, &10_000, &86_400, &Tier::Transcribed));
    assert!(f.ledger.coverage(&f.sac, &Tier::Transcribed).is_some());
}

#[test]
fn alias_cycle_is_reported_and_reads_no_coverage() {
    let f = listed();
    let mid = second_sac(&f);

    // sac → mid → sac is a loop; neither end resolves.
    f.ledger.alias_asset(&f.sac, &mid);
    f.ledger.alias_asset(&mid, &f.sac);

    assert_eq!(
        f.ledger.try_canonical_asset(&f.sac),
        Err(Ok(LedgerError::AliasCycle.into()))
    );
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
    assert!(f.ledger.coverage(&f.sac, &Tier::Transcribed).is_none());
}

#[test]
fn alias_chain_longer_than_the_ceiling_is_rejected() {
    let f = listed();

    // A straight chain of ALIAS_MAX_DEPTH + 2 assets never reaches a
    // canonical asset within the hop ceiling.
    let mut prev = f.sac.clone();
    for _ in 0..(ALIAS_MAX_DEPTH + 2) {
        let handle = f
            .env
            .register_stellar_asset_contract_v2(Address::generate(&f.env));
        let next = handle.address();
        f.ledger.list_asset(&next, &None);
        f.ledger.alias_asset(&prev, &next);
        prev = next;
    }

    assert_eq!(
        f.ledger.try_canonical_asset(&f.sac),
        Err(Ok(LedgerError::AliasMaxDepthExceeded.into()))
    );
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
}

// ---- one report per reporter (#26) ---------------------------------------

fn add_reporter(f: &Fixture, role: Role) -> Address {
    let who = Address::generate(&f.env);
    f.registry
        .set_reporter(&who, &role, &String::from_str(&f.env, "extra"));
    who
}

fn post(f: &Fixture, who: &Address, amount: i128, as_of: u64) -> Tier {
    f.ledger
        .post_reserve(who, &f.sac, &amount, &as_of, &hash(&f.env, 4), &uri(&f.env))
}

fn supply(f: &Fixture, amount: i128) {
    f.ledger
        .post_supply(&f.poster, &f.sac, &amount, &990, &hash(&f.env, 1));
}

#[test]
fn retract_reserve_removes_only_the_callers_report_and_falls_back() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, 90 * UNIT, T0 - 100);
    post(&f, &second, 95 * UNIT, T0 - 10);

    f.ledger.retract_reserve(&second, &f.sac);

    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> = (
        Symbol::new(&f.env, "reserve_retracted"),
        f.sac.clone(),
        Tier::AuditorSigned,
    )
        .into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let expected_data = Map::from_array(
        &f.env,
        [
            (
                Symbol::new(&f.env, "reporter"),
                second.clone().into_val(&f.env),
            ),
            (Symbol::new(&f.env, "as_of"), (T0 - 10).into_val(&f.env)),
        ],
    );
    assert_eq!(data, expected_data);

    let remaining = f.ledger.get_report(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(remaining.reporter, f.auditor);
    assert_eq!(remaining.amount, 90 * UNIT);
    assert_eq!(
        f.ledger
            .coverage(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .reserves,
        90 * UNIT
    );

    f.ledger.retract_reserve(&f.auditor, &f.sac);
    assert!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned).is_none());
}

#[test]
fn retract_reserve_rejects_a_reporter_who_did_not_post_it() {
    let f = listed();
    let other = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, UNIT, T0);

    let res = f.ledger.try_retract_reserve(&other, &f.sac);
    assert_eq!(res, Err(Ok(LedgerError::NoReportToRetract.into())));
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 1);
}

#[test]
fn retract_reserve_rejects_when_the_reporter_has_nothing_to_retract() {
    let f = listed();
    let res = f.ledger.try_retract_reserve(&f.auditor, &f.sac);
    assert_eq!(res, Err(Ok(LedgerError::NoReportToRetract.into())));
}

#[test]
fn retract_reserve_rejects_an_unregistered_reporter() {
    let f = listed();
    let res = f.ledger.try_retract_reserve(&f.poster, &f.sac);
    assert_eq!(res, Err(Ok(LedgerError::NotReporter.into())));
}

#[test]
fn retract_reserve_requires_the_reporters_authorisation() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    authorise_only(&f, &[]);

    assert_eq!(
        f.ledger.try_retract_reserve(&f.auditor, &f.sac),
        Err(Ok(auth_failure()))
    );
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 1);
}

#[test]
fn retract_reserve_requires_a_listed_asset() {
    let f = setup();
    let res = f.ledger.try_retract_reserve(&f.auditor, &f.sac);
    assert_eq!(res, Err(Ok(LedgerError::AssetNotListed.into())));
}

#[test]
fn a_reporter_can_repost_after_retraction() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 10);
    f.ledger.retract_reserve(&f.auditor, &f.sac);

    post(&f, &f.auditor, 2 * UNIT, T0 - 10);

    let report = f.ledger.get_report(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(report.amount, 2 * UNIT);
    assert_eq!(report.as_of, T0 - 10);
}

#[test]
fn two_auditors_reports_coexist_and_coverage_picks_the_freshest() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, 90 * UNIT, T0 - 100);
    post(&f, &second, 105 * UNIT, T0 - 10);

    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 2);
    assert_eq!(reports.get(0).unwrap().reporter, f.auditor);
    assert_eq!(reports.get(0).unwrap().amount, 90 * UNIT);
    assert_eq!(reports.get(1).unwrap().reporter, second);

    let c = f.ledger.coverage(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(c.reserves, 105 * UNIT);
    assert_eq!(c.report_as_of, T0 - 10);
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .reporter,
        second
    );

    // The first auditor's next attestation is fresher again and wins, and the
    // second auditor's figure is still there.
    post(&f, &f.auditor, 95 * UNIT, T0);
    let c = f.ledger.coverage(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(c.reserves, 95 * UNIT);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 2);
}

#[test]
fn an_older_figure_from_another_reporter_is_recorded_not_stale() {
    let f = listed();
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, UNIT, T0);
    // Under one-report-per-tier this was StaleReport and the figure was lost.
    post(&f, &second, 2 * UNIT, T0 - 1_000);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 2);
    // The fresher figure still decides coverage.
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .reporter,
        f.auditor
    );
}

#[test]
fn a_later_transcription_does_not_erase_another_transcribers_figure() {
    let f = listed();
    let second = add_reporter(&f, Role::Transcriber);
    post(&f, &f.transcriber, UNIT, T0 - 100);
    post(&f, &second, 3 * UNIT, T0);
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 2);
    assert!(reports
        .iter()
        .any(|r| r.reporter == f.transcriber && r.amount == UNIT));
}

#[test]
fn staleness_is_per_reporter() {
    let f = listed();
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, UNIT, T0 - 10);
    post(&f, &second, UNIT, T0 - 10);
    let res = f.ledger.try_post_reserve(
        &second,
        &f.sac,
        &UNIT,
        &(T0 - 10),
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::StaleReport.into())));
}

#[test]
fn a_tie_within_a_tier_goes_to_the_first_reporter_to_post() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, 100 * UNIT, T0);
    post(&f, &second, 50 * UNIT, T0);
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.reserves, 100 * UNIT);
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .reporter,
        f.auditor
    );
}

#[test]
fn a_tie_across_tiers_still_goes_to_the_stronger_tier() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let second = add_reporter(&f, Role::Transcriber);
    post(&f, &f.transcriber, 10 * UNIT, T0);
    post(&f, &second, 20 * UNIT, T0);
    post(&f, &f.issuer, 100 * UNIT, T0);
    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.tier, Tier::IssuerSigned);
}

#[test]
fn reporters_per_tier_are_capped() {
    let f = listed();
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    for (i, a) in auditors.iter().enumerate() {
        post(&f, a, UNIT, T0 - 100 + i as u64);
    }
    let one_too_many = add_reporter(&f, Role::Auditor);
    let res = f.ledger.try_post_reserve(
        &one_too_many,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReporters.into())));

    // A reporter already holding a slot can still post its next figure.
    post(&f, &auditors[0], 2 * UNIT, T0);
    // And the cap is per tier: other tiers are unaffected.
    post(&f, &f.transcriber, UNIT, T0);
    assert_eq!(
        f.ledger.get_reports(&f.sac).len(),
        MAX_REPORTERS_PER_TIER + 1
    );
}

#[test]
fn reporters_per_tier_are_capped_per_asset() {
    let f = listed();
    for _ in 1..MAX_REPORTERS_PER_TIER {
        let a = add_reporter(&f, Role::Auditor);
        post(&f, &a, UNIT, T0);
    }
    post(&f, &f.auditor, UNIT, T0);
    // A second asset has its own slots.
    let other = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address();
    f.ledger.list_asset(&other);
    let late = add_reporter(&f, Role::Auditor);
    f.ledger
        .post_reserve(&late, &other, &UNIT, &T0, &hash(&f.env, 6), &uri(&f.env));
}

#[test]
fn a_reporter_whose_role_changes_starts_a_new_entry_at_the_new_tier() {
    let f = listed();
    post(&f, &f.transcriber, UNIT, T0 - 100);
    f.registry.set_reporter(
        &f.transcriber,
        &Role::Auditor,
        &String::from_str(&f.env, "promoted"),
    );
    // Not stale: the new figure is at a different tier.
    let tier = post(&f, &f.transcriber, 2 * UNIT, T0 - 100);
    assert_eq!(tier, Tier::AuditorSigned);
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .amount,
        2 * UNIT
    );
}

// ---- perf: lazy coverage selection with 20-report-equivalent asset (#78) ---

/// Fills all three tiers to their per-tier cap, posts one legacy entry per
/// tier, then verifies that is_covered returns the correct answer. Ensures the
/// lazy cursor path handles the maximum number of stored reports correctly, and
/// that the early stale-supply exit fires before any report reads.
#[test]
fn is_covered_with_fully_loaded_tiers_returns_correct_result() {
    let f = listed();
    supply(&f, 100 * UNIT);

    // Fill the auditor tier (4 reporters).
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    for (i, a) in auditors.iter().enumerate() {
        post(&f, a, 100 * UNIT, T0 - 400 + i as u64);
    }
    // Fill the transcriber tier (4 reporters).
    let mut transcribers = std::vec![f.transcriber.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        transcribers.push(add_reporter(&f, Role::Transcriber));
    }
    for (i, t) in transcribers.iter().enumerate() {
        post(&f, t, 100 * UNIT, T0 - 300 + i as u64);
    }
    // Issuer also posts.
    post(&f, &f.issuer, 100 * UNIT, T0 - 200);

    let total = f.ledger.get_reports(&f.sac).len();
    // 4 auditors + 4 transcribers + 1 issuer = 9 counting reports.
    assert_eq!(total, MAX_REPORTERS_PER_TIER * 2 + 1);

    let day = 86_400u64;
    // Fully covered asset with many reporters: should be true.
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));

    // Early-exit on stale supply: advance time beyond max_age for the supply;
    // is_covered must return false without loading reports.
    f.env.ledger().set_timestamp(T0 + 2 * day);
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
}

// ---- v0.1 storage migration ----------------------------------------------

/// Write a report the way the v0.1 ledger stored it: one per tier.
fn write_legacy(f: &Fixture, report: &ReserveReport) {
    f.env.as_contract(&f.ledger.address, || {
        f.env
            .storage()
            .persistent()
            .set(&DataKey::Report(f.sac.clone(), report.tier), report);
    });
}

fn has_legacy(f: &Fixture, tier: Tier) -> bool {
    f.env.as_contract(&f.ledger.address, || {
        f.env
            .storage()
            .persistent()
            .has(&DataKey::Report(f.sac.clone(), tier))
    })
}

fn legacy_report(
    f: &Fixture,
    reporter: &Address,
    tier: Tier,
    amount: i128,
    as_of: u64,
) -> ReserveReport {
    ReserveReport {
        amount,
        as_of,
        posted_at: as_of,
        tier,
        reporter: reporter.clone(),
        doc_hash: hash(&f.env, 8),
        doc_uri: uri(&f.env),
        protocol_version: PROTOCOL_VERSION,
    }
}

#[test]
fn a_legacy_report_is_read_before_migration() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let legacy = legacy_report(&f, &f.auditor, Tier::AuditorSigned, 101 * UNIT, T0 - 50);
    write_legacy(&f, &legacy);
    assert_eq!(
        f.ledger.get_report(&f.sac, &Tier::AuditorSigned),
        Some(legacy.clone())
    );
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 1);
    let c = f.ledger.coverage(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(c.bps, 10_100);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::AuditorSigned));
}

#[test]
fn the_first_post_at_a_tier_migrates_its_legacy_report() {
    let f = listed();
    let legacy = legacy_report(&f, &f.auditor, Tier::AuditorSigned, UNIT, T0 - 50);
    write_legacy(&f, &legacy);
    let issuer_legacy = legacy_report(&f, &f.issuer, Tier::IssuerSigned, UNIT, T0 - 50);
    write_legacy(&f, &issuer_legacy);

    let second = add_reporter(&f, Role::Auditor);
    post(&f, &second, 2 * UNIT, T0 - 60);

    assert!(!has_legacy(&f, Tier::AuditorSigned));
    // Another tier's legacy entry is left until that tier is written.
    assert!(has_legacy(&f, Tier::IssuerSigned));
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 3);
    // Legacy auditor keeps first place in its tier; nothing is counted twice.
    assert_eq!(reports.get(0).unwrap(), legacy);
    assert_eq!(reports.get(1).unwrap().reporter, second);
    assert_eq!(reports.get(2).unwrap(), issuer_legacy);
    assert_eq!(
        f.ledger.get_report(&f.sac, &Tier::AuditorSigned),
        Some(legacy)
    );
}

#[test]
fn a_migrated_reporter_must_still_move_forward() {
    let f = listed();
    write_legacy(
        &f,
        &legacy_report(&f, &f.auditor, Tier::AuditorSigned, UNIT, T0 - 50),
    );
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &(T0 - 50),
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::StaleReport.into())));
    post(&f, &f.auditor, 3 * UNIT, T0 - 49);
    assert!(!has_legacy(&f, Tier::AuditorSigned));
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports.get(0).unwrap().amount, 3 * UNIT);
}

// ---- revoked reporters stop counting (#27) ---------------------------------

const DAY: u64 = 86_400;

/// One fully-covering report per tier, freshest at the weakest tier so that
/// each tier is what decides coverage at its own `min_tier`.
fn one_report_per_tier(f: &Fixture) {
    supply(f, 100 * UNIT);
    post(f, &f.auditor, 100 * UNIT, T0 - 300);
    post(f, &f.issuer, 100 * UNIT, T0 - 200);
    post(f, &f.transcriber, 100 * UNIT, T0 - 100);
}

#[test]
fn revoking_the_auditor_drops_its_report_at_every_tier() {
    let f = listed();
    one_report_per_tier(&f);
    f.registry.revoke(&f.auditor);

    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &DAY, &Tier::AuditorSigned));
    // Weaker floors are still met by the reports that count.
    let issuer = f.ledger.coverage(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(issuer.tier, Tier::IssuerSigned);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &DAY, &Tier::IssuerSigned));
    let any = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(any.tier, Tier::Transcribed);

    assert_eq!(f.ledger.get_report(&f.sac, &Tier::AuditorSigned), None);
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 2);
    assert!(reports.iter().all(|r| r.reporter != f.auditor));
}

#[test]
fn revoking_the_transcriber_drops_its_report_at_every_tier() {
    let f = listed();
    one_report_per_tier(&f);
    f.registry.revoke(&f.transcriber);

    // The freshest report overall was the transcription; coverage now falls
    // back to the issuer's older one.
    let any = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(any.tier, Tier::IssuerSigned);
    assert_eq!(any.report_as_of, T0 - 200);
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::IssuerSigned).unwrap().tier,
        Tier::IssuerSigned
    );
    assert_eq!(
        f.ledger
            .coverage(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .tier,
        Tier::AuditorSigned
    );
    assert_eq!(f.ledger.get_report(&f.sac, &Tier::Transcribed), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 2);
}

#[test]
fn a_revoked_transcribers_bad_figure_stops_satisfying_is_covered() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 80 * UNIT, T0 - 1_000);
    // A bad actor posts a fresher, flattering figure.
    post(&f, &f.transcriber, 120 * UNIT, T0);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &DAY, &Tier::Transcribed));
    f.registry.revoke(&f.transcriber);
    // Immediately, with no action on the ledger.
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &DAY, &Tier::Transcribed));
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap().bps,
        8_000
    );
}

#[test]
fn issuer_signed_reports_are_unaffected_by_the_registry() {
    let f = listed();
    one_report_per_tier(&f);
    f.registry.revoke(&f.auditor);
    f.registry.revoke(&f.transcriber);
    // Even an issuer that was registered and then revoked keeps signing as
    // the issuer.
    f.registry.set_reporter(
        &f.issuer,
        &Role::Transcriber,
        &String::from_str(&f.env, "issuer"),
    );
    f.registry.revoke(&f.issuer);

    for min_tier in [Tier::Transcribed, Tier::IssuerSigned] {
        let c = f.ledger.coverage(&f.sac, &min_tier).unwrap();
        assert_eq!(c.tier, Tier::IssuerSigned);
        assert!(f.ledger.is_covered(&f.sac, &10_000, &DAY, &min_tier));
    }
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports.get(0).unwrap().tier, Tier::IssuerSigned);
}

#[test]
fn revoking_the_freshest_auditor_falls_back_to_another_auditor() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);
    post(&f, &second, 150 * UNIT, T0);
    f.registry.revoke(&second);
    let c = f.ledger.coverage(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(c.reserves, 100 * UNIT);
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .reporter,
        f.auditor
    );
}

#[test]
fn a_report_stops_counting_when_its_reporter_changes_role() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0);
    f.registry.set_reporter(
        &f.auditor,
        &Role::Transcriber,
        &String::from_str(&f.env, "demoted"),
    );
    // The auditor-tier figure is no longer backed by an auditor.
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
}

#[test]
fn reinstating_a_reporter_restores_its_report() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0);
    f.registry.revoke(&f.auditor);
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);
    f.registry.set_reporter(
        &f.auditor,
        &Role::Auditor,
        &String::from_str(&f.env, "Acme Audit"),
    );
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &DAY, &Tier::AuditorSigned));
}

#[test]
fn a_revoked_reporters_slot_is_reclaimed_when_the_tier_is_full() {
    let f = listed();
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    for a in auditors.iter() {
        post(&f, a, UNIT, T0 - 100);
    }
    f.registry.revoke(&auditors[1]);
    let newcomer = add_reporter(&f, Role::Auditor);
    post(&f, &newcomer, 2 * UNIT, T0);

    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), MAX_REPORTERS_PER_TIER);
    assert!(reports.iter().any(|r| r.reporter == newcomer));
    // The reclaimed report is gone, not just hidden: reinstating its reporter
    // does not bring it back.
    f.registry.set_reporter(
        &auditors[1],
        &Role::Auditor,
        &String::from_str(&f.env, "back"),
    );
    assert!(f
        .ledger
        .get_reports(&f.sac)
        .iter()
        .all(|r| r.reporter != auditors[1]));
    // ...and with every slot held by a reporter who counts, the tier is full.
    let res = f.ledger.try_post_reserve(
        &auditors[1],
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReporters.into())));
}

#[test]
fn a_revoked_reporters_slot_is_kept_while_the_tier_has_room() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 100);
    f.registry.revoke(&f.auditor);
    let second = add_reporter(&f, Role::Auditor);
    post(&f, &second, UNIT, T0);
    // Reinstated before anyone needed the slot: the old report is still there.
    f.registry.set_reporter(
        &f.auditor,
        &Role::Auditor,
        &String::from_str(&f.env, "back"),
    );
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 2);
}

#[test]
fn a_legacy_report_from_a_revoked_reporter_does_not_count() {
    let f = listed();
    supply(&f, 100 * UNIT);
    write_legacy(
        &f,
        &legacy_report(&f, &f.auditor, Tier::AuditorSigned, 100 * UNIT, T0),
    );
    f.registry.revoke(&f.auditor);
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
}

#[test]
fn a_revoked_auditor_cannot_post_again() {
    let f = listed();
    f.registry.revoke(&f.auditor);
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::NotReporter.into())));
}

// ---- coverage history ring buffer (#82) ------------------------------------

#[test]
fn history_empty_before_first_post() {
    let f = listed();
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &10).len(), 0);
}

#[test]
fn history_not_pushed_without_reserve() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &10).len(), 0);
}

#[test]
fn history_not_pushed_without_supply() {
    let f = listed();
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &10).len(), 0);
}

#[test]
fn reserve_post_after_supply_pushes_snapshot() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let history = f.ledger.get_coverage_history(&f.sac, &10);
    assert_eq!(history.len(), 1);
    let snap = history.get(0).unwrap();
    assert_eq!(snap.bps, 10_000);
    assert_eq!(snap.supply, 100 * UNIT);
    assert_eq!(snap.reserves, 100 * UNIT);
    assert_eq!(snap.tier, Tier::IssuerSigned);
    assert_eq!(snap.timestamp, T0);
}

#[test]
fn supply_post_after_reserve_pushes_snapshot() {
    let f = listed();
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &10).len(), 0);
    f.ledger
        .post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 2));
    let history = f.ledger.get_coverage_history(&f.sac, &10);
    assert_eq!(history.len(), 1);
    assert_eq!(history.get(0).unwrap().bps, 10_000);
}

#[test]
fn history_returns_newest_first() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    // First reserve post: 80% coverage
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &(80 * UNIT),
        &(T0 - 200),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    // Second reserve post at a later timestamp: 100% coverage
    f.env.ledger().set_timestamp(T0 + 1);
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 3),
        &uri(&f.env),
    );
    let history = f.ledger.get_coverage_history(&f.sac, &10);
    assert_eq!(history.len(), 2);
    assert_eq!(history.get(0).unwrap().timestamp, T0 + 1);
    assert_eq!(history.get(1).unwrap().timestamp, T0);
}

#[test]
fn history_limit_is_respected() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    for i in 0..3u8 {
        f.env.ledger().set_timestamp(T0 + i as u64);
        f.ledger.post_reserve(
            &f.issuer,
            &f.sac,
            &((100 + i as i128) * UNIT),
            &(T0 + i as u64),
            &hash(&f.env, 10 + i),
            &uri(&f.env),
        );
    }
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &2).len(), 2);
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &3).len(), 3);
    assert_eq!(f.ledger.get_coverage_history(&f.sac, &0).len(), 0);
}

#[test]
fn history_ring_wraps_at_capacity() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    // Post 12 reserves to overflow the capacity-10 ring buffer.
    for i in 0..12u8 {
        f.env.ledger().set_timestamp(T0 + i as u64);
        f.ledger.post_reserve(
            &f.issuer,
            &f.sac,
            &((100 + i as i128) * UNIT),
            &(T0 + i as u64),
            &hash(&f.env, 20 + i),
            &uri(&f.env),
        );
    }
    let history = f.ledger.get_coverage_history(&f.sac, &20);
    assert_eq!(history.len(), 10);
    // Newest entry is post i=11 (timestamp T0+11).
    assert_eq!(history.get(0).unwrap().timestamp, T0 + 11);
    // Oldest retained entry is post i=2 (timestamp T0+2).
    assert_eq!(history.get(9).unwrap().timestamp, T0 + 2);
}

// ---- admin ----------------------------------------------------------------

#[test]
fn transfer_admin_changes_admin() {
    let f = setup();
    let next = Address::generate(&f.env);
    f.ledger.transfer_admin(&next);
    assert_eq!(f.ledger.admin(), next);
    assert_eq!(f.ledger.registry(), f.registry.address);
}

/// Authorise exactly these `(address, function, args)` calls on the ledger and
/// nothing else, replacing the fixture's `mock_all_auths`.
fn authorise_only(f: &Fixture, entries: &[(&Address, &str, soroban_sdk::Vec<soroban_sdk::Val>)]) {
    let invokes: std::vec::Vec<MockAuthInvoke> = entries
        .iter()
        .map(|(_, fn_name, args)| MockAuthInvoke {
            contract: &f.ledger.address,
            fn_name,
            args: args.clone(),
            sub_invokes: &[],
        })
        .collect();
    let mocks: std::vec::Vec<MockAuth> = entries
        .iter()
        .zip(invokes.iter())
        .map(|((address, _, _), invoke)| MockAuth { address, invoke })
        .collect();
    f.env.mock_auths(&mocks);
}

/// What a client sees when a `require_auth` inside the ledger finds no
/// matching authorisation: the host reports it against the failing frame.
fn auth_failure() -> Error {
    Error::from_type_and_code(ScErrorType::Context, ScErrorCode::InvalidAction)
}

#[test]
fn transfer_admin_requires_both() {
    let f = setup();
    let admin = f.ledger.admin();
    let next = Address::generate(&f.env);
    f.ledger.transfer_admin(&next);

    // Both the outgoing and the incoming admin signed this exact call.
    let call = AuthorizedFunction::Contract((
        f.ledger.address.clone(),
        Symbol::new(&f.env, "transfer_admin"),
        (next.clone(),).into_val(&f.env),
    ));
    let auths = f.env.auths();
    assert_eq!(auths.len(), 2);
    for signer in [&admin, &next] {
        assert!(auths
            .iter()
            .any(|(a, inv)| a == signer && inv.function == call));
    }
    assert_eq!(f.ledger.admin(), next);
}

#[test]
fn transfer_admin_fails_without_the_new_admins_signature() {
    let f = setup();
    let admin = f.ledger.admin();
    let next = Address::generate(&f.env);
    authorise_only(
        &f,
        &[(&admin, "transfer_admin", (next.clone(),).into_val(&f.env))],
    );
    assert_eq!(f.ledger.try_transfer_admin(&next), Err(Ok(auth_failure())));
    assert_eq!(f.ledger.admin(), admin);
}

#[test]
fn transfer_admin_fails_without_the_current_admins_signature() {
    let f = setup();
    let admin = f.ledger.admin();
    let next = Address::generate(&f.env);
    authorise_only(
        &f,
        &[(&next, "transfer_admin", (next.clone(),).into_val(&f.env))],
    );
    assert_eq!(f.ledger.try_transfer_admin(&next), Err(Ok(auth_failure())));
    assert_eq!(f.ledger.admin(), admin);
}

#[test]
fn old_admin_loses_upgrade_and_transfer_after_transfer() {
    let f = setup();
    let old = f.ledger.admin();
    let next = Address::generate(&f.env);
    let third = Address::generate(&f.env);
    let wasm_hash = BytesN::from_array(&f.env, &[7; 32]);
    authorise_only(
        &f,
        &[
            (&old, "transfer_admin", (next.clone(),).into_val(&f.env)),
            (&next, "transfer_admin", (next.clone(),).into_val(&f.env)),
        ],
    );
    f.ledger.transfer_admin(&next);
    assert_eq!(f.ledger.admin(), next);

    // The old admin's signature on any upgrade step no longer carries weight.
    authorise_only(
        &f,
        &[(
            &old,
            "propose_upgrade",
            (wasm_hash.clone(),).into_val(&f.env),
        )],
    );
    assert_eq!(
        f.ledger.try_propose_upgrade(&wasm_hash),
        Err(Ok(auth_failure()))
    );
    authorise_only(&f, &[(&old, "execute_upgrade", ().into_val(&f.env))]);
    assert_eq!(f.ledger.try_execute_upgrade(), Err(Ok(auth_failure())));
    authorise_only(&f, &[(&old, "cancel_upgrade", ().into_val(&f.env))]);
    assert_eq!(f.ledger.try_cancel_upgrade(), Err(Ok(auth_failure())));

    // Nor can the old admin hand the role on, even with the recipient's
    // signature.
    authorise_only(
        &f,
        &[
            (&old, "transfer_admin", (third.clone(),).into_val(&f.env)),
            (&third, "transfer_admin", (third.clone(),).into_val(&f.env)),
        ],
    );
    assert_eq!(f.ledger.try_transfer_admin(&third), Err(Ok(auth_failure())));
    assert_eq!(f.ledger.admin(), next);

    // The new admin can.
    authorise_only(
        &f,
        &[
            (&next, "transfer_admin", (third.clone(),).into_val(&f.env)),
            (&third, "transfer_admin", (third.clone(),).into_val(&f.env)),
        ],
    );
    f.ledger.transfer_admin(&third);
    assert_eq!(f.ledger.admin(), third);
}

// ---- time-locked upgrades -------------------------------------------------

fn upgrade_hash(env: &Env) -> BytesN<32> {
    env.deployer().upload_contract_wasm(UPGRADE_WASM)
}

fn pending_storage(f: &Fixture) -> Option<PendingUpgrade> {
    f.env.as_contract(&f.ledger.address, || {
        f.env.storage().instance().get(&DataKey::PendingUpgrade)
    })
}

#[test]
fn propose_upgrade_stores_the_hash_and_execution_ledger() {
    let f = setup();
    let wasm_hash = upgrade_hash(&f.env);
    f.ledger.propose_upgrade(&wasm_hash);

    let (topics, data) = last_ledger_event(&f);
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "upgrade_proposed")
    );
    assert_eq!(
        BytesN::<32>::try_from_val(&f.env, &topics.get(1).unwrap()).unwrap(),
        wasm_hash
    );
    assert_eq!(
        u32::try_from_val(
            &f.env,
            &data
                .get(Symbol::new(&f.env, "executable_at_ledger"))
                .unwrap()
        )
        .unwrap(),
        1_000 + UPGRADE_DELAY_LEDGERS
    );
    assert_eq!(
        f.ledger.pending_upgrade(),
        Some(PendingUpgrade {
            wasm_hash,
            executable_at_ledger: 1_000 + UPGRADE_DELAY_LEDGERS,
        })
    );
}

#[test]
fn execute_upgrade_before_the_delay_fails() {
    let f = setup();
    f.ledger.propose_upgrade(&upgrade_hash(&f.env));
    f.env
        .ledger()
        .set_sequence_number(1_000 + UPGRADE_DELAY_LEDGERS - 1);

    assert_eq!(
        f.ledger.try_execute_upgrade(),
        Err(Ok(LedgerError::UpgradeDelayNotElapsed.into()))
    );
    assert!(f.ledger.pending_upgrade().is_some());
}

#[test]
fn execute_upgrade_without_a_proposal_fails() {
    let f = setup();
    assert_eq!(
        f.ledger.try_execute_upgrade(),
        Err(Ok(LedgerError::UpgradeNotProposed.into()))
    );
}

#[test]
fn execute_upgrade_after_the_delay_installs_the_wasm() {
    let f = setup();
    let wasm_hash = upgrade_hash(&f.env);
    f.ledger.propose_upgrade(&wasm_hash);
    f.env
        .ledger()
        .set_sequence_number(1_000 + UPGRADE_DELAY_LEDGERS);

    f.ledger.execute_upgrade();

    let topics = last_ledger_topics(&f);
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "upgrade_executed")
    );
    assert_eq!(
        BytesN::<32>::try_from_val(&f.env, &topics.get(1).unwrap()).unwrap(),
        wasm_hash
    );
    assert_eq!(pending_storage(&f), None);
}

#[test]
fn cancel_upgrade_clears_the_proposal() {
    let f = setup();
    let wasm_hash = upgrade_hash(&f.env);
    f.ledger.propose_upgrade(&wasm_hash);
    f.ledger.cancel_upgrade();

    let topics = last_ledger_topics(&f);
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "upgrade_cancelled")
    );
    assert_eq!(
        BytesN::<32>::try_from_val(&f.env, &topics.get(1).unwrap()).unwrap(),
        wasm_hash
    );
    assert_eq!(f.ledger.pending_upgrade(), None);
    assert_eq!(
        f.ledger.try_execute_upgrade(),
        Err(Ok(LedgerError::UpgradeNotProposed.into()))
    );
}

#[test]
fn cancel_upgrade_without_a_proposal_fails() {
    let f = setup();
    assert_eq!(
        f.ledger.try_cancel_upgrade(),
        Err(Ok(LedgerError::UpgradeNotProposed.into()))
    );
}

#[test]
fn a_new_proposal_restarts_the_clock() {
    let f = setup();
    let first = upgrade_hash(&f.env);
    f.ledger.propose_upgrade(&first);

    f.env.ledger().set_sequence_number(1_500);
    let second = f.env.deployer().upload_contract_wasm(UPGRADE_WASM);
    f.ledger.propose_upgrade(&second);

    assert_eq!(
        f.ledger.pending_upgrade(),
        Some(PendingUpgrade {
            wasm_hash: second,
            executable_at_ledger: 1_500 + UPGRADE_DELAY_LEDGERS,
        })
    );
    f.env
        .ledger()
        .set_sequence_number(1_000 + UPGRADE_DELAY_LEDGERS);
    assert_eq!(
        f.ledger.try_execute_upgrade(),
        Err(Ok(LedgerError::UpgradeDelayNotElapsed.into()))
    );
}

// ---- upgrade path from a historical wasm to current (#331) -----------------

/// The vendored upgrade fixture: a real build of this contract with the same
/// exported functions and storage layout, but a different wasm hash. It stands
/// in for any previously deployed historical version.
const HISTORICAL_WASM: &[u8] =
    include_bytes!("../../upgrade-fixture-ledger/testdata/upgrade_fixture_ledger.wasm");

fn historical_wasm_hash(env: &Env) -> BytesN<32> {
    env.deployer()
        .upload_contract_wasm(Bytes::from_slice(env, HISTORICAL_WASM))
}

#[test]
fn execute_upgrade_preserves_all_state_from_a_historical_wasm() {
    let f = setup();
    let historical_hash = historical_wasm_hash(&f.env);

    // Write state under the current executable.
    f.ledger.list_asset(&f.sac, &None);
    let sequence = f.env.ledger().sequence();
    f.ledger.post_supply(
        &f.poster,
        &f.sac,
        &(1_000 * UNIT),
        &sequence,
        &BytesN::from_array(&f.env, &[1; 32]),
    );
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(1_000 * UNIT),
        &T0,
        &BytesN::from_array(&f.env, &[2; 32]),
        &uri(&f.env),
    );

    f.ledger.propose_upgrade(&historical_hash);
    f.env
        .ledger()
        .set_sequence_number(1_000 + UPGRADE_DELAY_LEDGERS);
    f.ledger.execute_upgrade();

    // Every value written before the upgrade is preserved and readable under
    // the historical executable, which shares this contract's storage layout.
    assert_eq!(f.ledger.admin(), f.admin);
    assert_eq!(f.ledger.get_asset(&f.sac).unwrap().sac, f.sac);
    assert_eq!(f.ledger.get_supply(&f.sac).unwrap().amount, 1_000 * UNIT);

    // The contract still accepts new writes under the upgraded executable.
    let next = f.env.ledger().sequence();
    f.ledger.post_supply(
        &f.poster,
        &f.sac,
        &(2_000 * UNIT),
        &next,
        &BytesN::from_array(&f.env, &[3; 32]),
    );
    assert_eq!(f.ledger.get_supply(&f.sac).unwrap().amount, 2_000 * UNIT);
}

#[test]
fn execute_upgrade_from_a_historical_wasm_keeps_the_admin() {
    let f = setup();
    let historical_hash = historical_wasm_hash(&f.env);
    f.ledger.propose_upgrade(&historical_hash);
    f.env
        .ledger()
        .set_sequence_number(1_000 + UPGRADE_DELAY_LEDGERS);
    f.ledger.execute_upgrade();
    assert_eq!(f.ledger.admin(), f.admin);
}

// ---- issuer delegate ------------------------------------------------------

fn appoint(f: &Fixture) -> Address {
    let delegate = Address::generate(&f.env);
    f.ledger
        .set_issuer_delegate(&f.sac, &Some(delegate.clone()));
    delegate
}

#[test]
fn set_issuer_delegate_appoints_replaces_and_clears() {
    let f = listed();
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), None);
    let first = appoint(&f);
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), Some(first));
    let second = appoint(&f);
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), Some(second));
    f.ledger.set_issuer_delegate(&f.sac, &None);
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), None);
}

#[test]
fn set_issuer_delegate_is_signed_by_the_issuer() {
    let f = listed();
    let delegate = appoint(&f);
    let call = AuthorizedFunction::Contract((
        f.ledger.address.clone(),
        Symbol::new(&f.env, "set_issuer_delegate"),
        (f.sac.clone(), Some(delegate)).into_val(&f.env),
    ));
    let auths = f.env.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, f.issuer);
    assert_eq!(auths[0].1.function, call);
}

#[test]
fn set_issuer_delegate_fails_without_the_issuers_signature() {
    let f = listed();
    let delegate = Address::generate(&f.env);
    let args: soroban_sdk::Vec<Val> = (f.sac.clone(), Some(delegate.clone())).into_val(&f.env);
    // Neither the ledger admin nor the would-be delegate can appoint it.
    for signer in [&f.admin, &delegate] {
        authorise_only(&f, &[(signer, "set_issuer_delegate", args.clone())]);
        assert_eq!(
            f.ledger
                .try_set_issuer_delegate(&f.sac, &Some(delegate.clone())),
            Err(Ok(auth_failure()))
        );
    }
    f.env.mock_all_auths();
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), None);
}

#[test]
fn set_issuer_delegate_requires_a_listed_asset() {
    let f = setup();
    let delegate = Address::generate(&f.env);
    assert_eq!(
        f.ledger.try_set_issuer_delegate(&f.sac, &Some(delegate)),
        Err(Ok(LedgerError::AssetNotListed.into()))
    );
    assert_eq!(
        f.ledger.try_set_issuer_delegate(&f.sac, &None),
        Err(Ok(LedgerError::AssetNotListed.into()))
    );
}

#[test]
fn get_issuer_delegate_on_an_unlisted_asset_is_none() {
    let f = setup();
    assert_eq!(f.ledger.get_issuer_delegate(&f.sac), None);
}

#[test]
fn issuer_delegate_set_event_matches_the_documented_layout() {
    let f = listed();
    let delegate = appoint(&f);
    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> =
        (Symbol::new(&f.env, "issuer_delegate_set"), f.sac.clone()).into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let expected_data = Map::from_array(
        &f.env,
        [(Symbol::new(&f.env, "delegate"), delegate.into_val(&f.env))],
    );
    assert_eq!(data, expected_data);
}

#[test]
fn issuer_delegate_cleared_event_matches_the_documented_layout() {
    let f = listed();
    appoint(&f);
    f.ledger.set_issuer_delegate(&f.sac, &None);
    let (topics, data) = last_ledger_event(&f);
    let expected_topics: Vec<Val> = (
        Symbol::new(&f.env, "issuer_delegate_cleared"),
        f.sac.clone(),
    )
        .into_val(&f.env);
    assert_eq!(topics, expected_topics);
    assert_eq!(data, Map::<Symbol, Val>::new(&f.env));
}

#[test]
fn a_delegate_posts_issuer_signed() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let delegate = appoint(&f);
    assert_eq!(post(&f, &delegate, 101 * UNIT, T0 - 60), Tier::IssuerSigned);
    let r = f.ledger.get_report(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(r.reporter, delegate);
    assert_eq!(r.amount, 101 * UNIT);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &3_600, &Tier::IssuerSigned));
}

#[test]
fn a_delegate_who_is_also_an_auditor_posts_issuer_signed() {
    let f = listed();
    f.ledger
        .set_issuer_delegate(&f.sac, &Some(f.auditor.clone()));
    assert_eq!(post(&f, &f.auditor, UNIT, T0 - 60), Tier::IssuerSigned);
}

#[test]
fn a_delegate_speaks_only_for_its_own_asset() {
    let f = listed();
    let other = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address();
    f.ledger.list_asset(&other, &None);
    let delegate = appoint(&f);
    assert_eq!(post(&f, &delegate, UNIT, T0 - 60), Tier::IssuerSigned);
    assert_eq!(
        f.ledger.try_post_reserve(
            &delegate,
            &other,
            &UNIT,
            &(T0 - 60),
            &hash(&f.env, 4),
            &uri(&f.env)
        ),
        Err(Ok(LedgerError::NotReporter.into()))
    );
}

// ---- get_recent_reports (issue #90) ----------------------------------------

#[test]
fn recent_reports_empty_before_any_post() {
    let f = listed();
    assert_eq!(f.ledger.get_recent_reports(&0).len(), 0);
    assert_eq!(f.ledger.get_recent_reports(&50).len(), 0);
}

#[test]
fn recent_reports_newest_first() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 300);
    post(&f, &f.issuer, 2 * UNIT, T0 - 200);
    post(&f, &f.transcriber, 3 * UNIT, T0 - 100);

    let recent = f.ledger.get_recent_reports(&10);
    assert_eq!(recent.len(), 3);
    // Most recently posted is first.
    assert_eq!(recent.get(0).unwrap().report.amount, 3 * UNIT);
    assert_eq!(recent.get(1).unwrap().report.amount, 2 * UNIT);
    assert_eq!(recent.get(2).unwrap().report.amount, UNIT);
}

#[test]
fn recent_reports_includes_sac() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    let recent = f.ledger.get_recent_reports(&1);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent.get(0).unwrap().sac, f.sac);
}

#[test]
fn recent_reports_n_caps_the_result() {
    let f = listed();
    for i in 1u64..=5 {
        post(&f, &f.auditor, UNIT * i as i128, T0 - (10 - i));
    }
    let recent = f.ledger.get_recent_reports(&3);
    assert_eq!(recent.len(), 3);
}

#[test]
fn recent_reports_capped_at_50() {
    let f = listed();
    // Rotate through reporters to stay under the per-tier cap.
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    // Advance ledger so all 60 timestamps (T0..T0+59) are in the past.
    f.env.ledger().set_timestamp(T0 + 100);
    // Post 60 reports across the 4 auditors (15 each).
    for i in 0u64..60 {
        let reporter = &auditors[(i as usize) % MAX_REPORTERS_PER_TIER as usize];
        f.ledger.post_reserve(
            reporter,
            &f.sac,
            &UNIT,
            &(T0 + i),
            // +1 so i == 0 does not produce the all-zero hash, which
            // post_reserve now rejects.
            &hash(&f.env, (i % 254 + 1) as u8),
            &uri(&f.env),
        );
    }
    // get_recent_reports(100) is still bounded at 50.
    let recent = f.ledger.get_recent_reports(&100);
    assert_eq!(recent.len(), 50);
}

#[test]
fn recent_reports_zero_n_returns_empty() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    assert_eq!(f.ledger.get_recent_reports(&0).len(), 0);
}

// ---- coverage_bps view (issue #93) -----------------------------------------

#[test]
fn coverage_bps_view_none_without_data() {
    let f = listed();
    let day = 86_400u64;
    assert_eq!(f.ledger.coverage_bps(&f.sac, &day), None);
    // Supply only — no report.
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    assert_eq!(f.ledger.coverage_bps(&f.sac, &day), None);
}

#[test]
fn coverage_bps_view_returns_bps_as_u128() {
    let f = listed();
    let day = 86_400u64;
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &(102 * UNIT),
        &(T0 - 100),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let bps = f.ledger.coverage_bps(&f.sac, &day).unwrap();
    assert_eq!(bps, 10_200u128);
}

#[test]
fn coverage_bps_view_none_when_supply_stale() {
    let f = listed();
    let max_age = 3_600u64; // 1 hour
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let proof = f
        .ledger
        .sign_coverage(&f.sac, &10_000, &DAY, &Tier::IssuerSigned);
    let att = plimsoll_types::attestation::verify_coverage_attestation(&f.env, &proof)
        .expect("proof should verify");

    assert_eq!(att.asset, f.sac);
    assert_eq!(att.ledger_contract, f.ledger.address);
    assert_eq!(att.min_bps, 10_000);
    assert_eq!(att.max_age, DAY);
    assert_eq!(att.min_tier, Tier::IssuerSigned);
    assert!(att.covered);
    assert_eq!(att.ledger_sequence, seq);
    assert_eq!(att.ledger_timestamp, T0);
}

#[test]
fn coverage_bps_view_none_when_report_stale() {
    let f = listed();
    let max_age = 3_600u64;
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &(T0 - 2 * max_age - 1),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    assert_eq!(f.ledger.coverage_bps(&f.sac, &max_age), None);
}

#[test]
fn coverage_bps_view_uses_weakest_tier_floor() {
    let f = listed();
    let day = 86_400u64;
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    // Only a transcribed report.
    f.ledger.post_reserve(
        &f.transcriber,
        &f.sac,
        &(75 * UNIT),
        &(T0 - 60),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    let bps = f.ledger.coverage_bps(&f.sac, &day).unwrap();
    assert_eq!(bps, 7_500u128);
}

// ---- dispute resolution (issue #91) ----------------------------------------

fn register_watcher(f: &Fixture) -> Address {
    let w = Address::generate(&f.env);
    f.registry
        .set_reporter(&w, &Role::Watcher, &String::from_str(&f.env, "watcher"));
    w
}

#[test]
fn dispute_freezes_report_from_coverage() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 60);
    let watcher = register_watcher(&f);

    assert!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned).is_some());
    f.ledger.dispute_report(&watcher, &f.sac, &(T0 - 60));
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);
}

#[test]
fn dispute_stores_a_dispute_record() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0);
    let watcher = register_watcher(&f);

    f.ledger.dispute_report(&watcher, &f.sac, &T0);
    let record = f.ledger.get_dispute_status(&f.sac, &T0).unwrap();
    assert_eq!(record.disputer, watcher);
    assert_eq!(
        record.hold_until_ledger,
        1_000 + DEFAULT_DISPUTE_HOLD_LEDGERS
    );
}

// ---- sign_coverage --------------------------------------------------------

#[test]
fn sign_coverage_returns_verifiable_proof_when_covered() {
    let f = setup();
    f.ledger.list_asset(&f.sac);
    let seq = f.env.ledger().sequence();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(1_000 * UNIT), &seq, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(1_050 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    let proof = f
        .ledger
        .sign_coverage(&f.sac, &10_000, &DAY, &Tier::IssuerSigned);
    let att = plimsoll_types::attestation::verify_coverage_attestation(&f.env, &proof)
        .expect("proof should verify");

    assert_eq!(att.asset, f.sac);
    assert_eq!(att.ledger_contract, f.ledger.address);
    assert_eq!(att.min_bps, 10_000);
    assert_eq!(att.max_age, DAY);
    assert_eq!(att.min_tier, Tier::IssuerSigned);
    assert!(att.covered);
    assert_eq!(att.ledger_sequence, seq);
    assert_eq!(att.ledger_timestamp, T0);
}

#[test]
fn sign_coverage_returns_verifiable_proof_when_uncovered() {
    let f = setup();
    f.ledger.list_asset(&f.sac, &None);
    let seq = f.env.ledger().sequence();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(1_000 * UNIT), &seq, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(900 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    let proof = f
        .ledger
        .sign_coverage(&f.sac, &10_000, &DAY, &Tier::IssuerSigned);
    let att = plimsoll_types::attestation::verify_coverage_attestation(&f.env, &proof)
        .expect("proof should verify");
    assert!(!att.covered);
    assert_eq!(att.ledger_sequence, seq);
}

#[test]
fn sign_coverage_proof_rejects_tampering() {
    let f = setup();
    f.ledger.list_asset(&f.sac, &None);
    let mut proof = f
        .ledger
        .sign_coverage(&f.sac, &10_000, &DAY, &Tier::IssuerSigned);
    // Mutate the covered byte in the signed proof.
    proof.set(5, 1);
    assert_eq!(
        plimsoll_types::attestation::verify_coverage_attestation(&f.env, &proof),
        Err(plimsoll_types::attestation::AttestationError::DigestMismatch)
    );
}

// ---- reporter_last_post (#138) --------------------------------------------

fn another_asset(f: &Fixture) -> Address {
    f.env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address()
}

#[test]
fn reporter_last_post_is_none_before_the_reporter_posts() {
    let f = listed();
    assert_eq!(f.ledger.reporter_last_post(&f.auditor, &f.sac), None);
    assert_eq!(f.ledger.reporter_last_post(&f.issuer, &f.sac), None);
}

#[test]
fn reporter_last_post_returns_the_post_timestamp_not_the_as_of() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 500);
    assert_eq!(f.ledger.reporter_last_post(&f.auditor, &f.sac), Some(T0));

    f.env.ledger().set_timestamp(T0 + 60);
    post(&f, &f.auditor, UNIT, T0 - 100);
    assert_eq!(
        f.ledger.reporter_last_post(&f.auditor, &f.sac),
        Some(T0 + 60)
    );
}

#[test]
fn reporter_last_post_is_per_reporter_and_per_asset() {
    let f = listed();
    let other = another_asset(&f);
    f.ledger.list_asset(&other);
    post(&f, &f.issuer, UNIT, T0 - 10);

    assert_eq!(f.ledger.reporter_last_post(&f.issuer, &f.sac), Some(T0));
    // The transcriber never posted for this asset, and the issuer's post is
    // for this asset only.
    assert_eq!(f.ledger.reporter_last_post(&f.transcriber, &f.sac), None);
    assert_eq!(f.ledger.reporter_last_post(&f.issuer, &other), None);
}

#[test]
fn reporter_last_post_spans_every_tier_the_reporter_posted_at() {
    let f = listed();
    post(&f, &f.transcriber, UNIT, T0 - 300);
    assert_eq!(
        f.ledger.reporter_last_post(&f.transcriber, &f.sac),
        Some(T0)
    );

    // Promoted to auditor, the same reporter keeps the transcription and
    // starts a second entry at the stronger tier.
    f.registry.set_reporter(
        &f.transcriber,
        &Role::Auditor,
        &String::from_str(&f.env, "promoted"),
    );
    f.env.ledger().set_timestamp(T0 + 120);
    assert_eq!(post(&f, &f.transcriber, UNIT, T0 - 60), Tier::AuditorSigned);
    assert_eq!(
        f.ledger.reporter_last_post(&f.transcriber, &f.sac),
        Some(T0 + 120)
    );
}

#[test]
fn reporter_last_post_reads_a_legacy_report() {
    let f = listed();
    let legacy = legacy_report(&f, &f.auditor, Tier::AuditorSigned, UNIT, T0 - 50);
    write_legacy(&f, &legacy);
    assert_eq!(
        f.ledger.reporter_last_post(&f.auditor, &f.sac),
        Some(T0 - 50)
    );
}

// ---- asset_reporter_pairs (#159) ------------------------------------------

#[test]
fn asset_reporter_pairs_is_empty_before_anything_is_listed() {
    let f = setup();
    assert!(f.ledger.asset_reporter_pairs(&None, &10).is_empty());
}

#[test]
fn asset_reporter_pairs_lists_each_reporter_once_strongest_tier_first() {
    let f = listed();
    one_report_per_tier(&f);

    let pairs = f.ledger.asset_reporter_pairs(&None, &10);
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs.get(0).unwrap(), (f.sac.clone(), f.auditor.clone()));
    assert_eq!(pairs.get(1).unwrap(), (f.sac.clone(), f.issuer.clone()));
    assert_eq!(
        pairs.get(2).unwrap(),
        (f.sac.clone(), f.transcriber.clone())
    );
}

#[test]
fn asset_reporter_pairs_lists_a_reporter_once_after_a_role_change() {
    let f = listed();
    post(&f, &f.transcriber, UNIT, T0 - 300);
    f.registry.set_reporter(
        &f.transcriber,
        &Role::Auditor,
        &String::from_str(&f.env, "promoted"),
    );
    post(&f, &f.transcriber, UNIT, T0 - 200);

    let pairs = f.ledger.asset_reporter_pairs(&None, &10);
    assert_eq!(pairs.len(), 1);
    assert_eq!(
        pairs.get(0).unwrap(),
        (f.sac.clone(), f.transcriber.clone())
    );
}

#[test]
fn asset_reporter_pairs_keeps_a_report_whose_reporter_no_longer_counts() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 10);
    f.registry.revoke(&f.auditor);

    assert!(f.ledger.get_reports(&f.sac).is_empty());
    let pairs = f.ledger.asset_reporter_pairs(&None, &10);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs.get(0).unwrap(), (f.sac.clone(), f.auditor.clone()));
}

#[test]
fn asset_reporter_pairs_pages_with_a_cursor() {
    let f = listed();
    let other = another_asset(&f);
    f.ledger.list_asset(&other);
    post(&f, &f.auditor, UNIT, T0 - 300);
    post(&f, &f.issuer, UNIT, T0 - 200);
    f.ledger.post_reserve(
        &f.transcriber,
        &other,
        &UNIT,
        &(T0 - 100),
        &hash(&f.env, 4),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.auditor,
        &other,
        &UNIT,
        &(T0 - 50),
        &hash(&f.env, 4),
        &uri(&f.env),
    );

    let all = f.ledger.asset_reporter_pairs(&None, &10);
    assert_eq!(all.len(), 4);
    assert_eq!(all.get(0).unwrap(), (f.sac.clone(), f.auditor.clone()));
    assert_eq!(all.get(1).unwrap(), (f.sac.clone(), f.issuer.clone()));
    assert_eq!(all.get(2).unwrap(), (other.clone(), f.auditor.clone()));
    assert_eq!(all.get(3).unwrap(), (other.clone(), f.transcriber.clone()));

    let first = f.ledger.asset_reporter_pairs(&None, &3);
    let second = f.ledger.asset_reporter_pairs(&Some(3), &3);
    assert_eq!(first.len(), 3);
    assert_eq!(second.len(), 1);
    for i in 0..3 {
        assert_eq!(first.get(i).unwrap(), all.get(i).unwrap());
    }
    assert_eq!(second.get(0).unwrap(), all.get(3).unwrap());

    // The explicit zero cursor is the default, and a zero limit is empty.
    assert_eq!(f.ledger.asset_reporter_pairs(&Some(0), &3), first);
    assert!(f.ledger.asset_reporter_pairs(&None, &0).is_empty());
    assert!(f.ledger.asset_reporter_pairs(&Some(4), &3).is_empty());
    assert!(f.ledger.asset_reporter_pairs(&Some(99), &3).is_empty());
}

#[test]
fn asset_reporter_pairs_caps_a_page_at_fifty() {
    let f = setup();
    let auditors: std::vec::Vec<Address> =
        (0..4).map(|_| add_reporter(&f, Role::Auditor)).collect();
    let transcribers: std::vec::Vec<Address> = (0..4)
        .map(|_| add_reporter(&f, Role::Transcriber))
        .collect();

    // Six assets, each with four auditors, the issuer and four transcribers:
    // 54 pairs, more than one page may carry.
    for _ in 0..6 {
        let handle = f
            .env
            .register_stellar_asset_contract_v2(Address::generate(&f.env));
        let sac = handle.address();
        let issuer = handle.issuer().address();
        f.ledger.list_asset(&sac);
        for (i, who) in auditors.iter().enumerate() {
            f.ledger.post_reserve(
                who,
                &sac,
                &UNIT,
                &(T0 - 1_000 + i as u64),
                &hash(&f.env, 4),
                &uri(&f.env),
            );
        }
        f.ledger.post_reserve(
            &issuer,
            &sac,
            &UNIT,
            &(T0 - 900),
            &hash(&f.env, 4),
            &uri(&f.env),
        );
        for (i, who) in transcribers.iter().enumerate() {
            f.ledger.post_reserve(
                who,
                &sac,
                &UNIT,
                &(T0 - 800 + i as u64),
                &hash(&f.env, 4),
                &uri(&f.env),
            );
        }
    }

    let first = f.ledger.asset_reporter_pairs(&None, &1_000);
    assert_eq!(first.len(), MAX_PAIRS_PER_CALL);

    let mut total = 0u32;
    let mut cursor: Option<u32> = None;
    loop {
        let page = f.ledger.asset_reporter_pairs(&cursor, &1_000);
        assert!(page.len() <= MAX_PAIRS_PER_CALL);
        if page.is_empty() {
            break;
        }
        total += page.len();
        cursor = Some(total);
    }
    assert_eq!(total, 54);
}

// ---- emergency pause (#77) ------------------------------------------------

#[test]
fn pause_sets_the_flag_and_emits_the_admin() {
    let f = listed();
    assert!(!f.ledger.is_paused());

    f.ledger.pause();

    let (topics, data) = last_ledger_event(&f);
    assert!(f.ledger.is_paused());
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "paused")
    );
    assert_eq!(
        Address::try_from_val(&f.env, &data.get(Symbol::new(&f.env, "by")).unwrap()).unwrap(),
        f.admin
    );
}

// ---- resource budget ceilings (#103) --------------------------------------
// Mirrors resource-budgets.json, which carries the prose for why each number
// exists. A failure here names the call that grew; raise the ceiling in the
// commit that needs the room, never to make a red run green.

const IS_COVERED_MAX_CPU_INSTRUCTIONS: u64 = 392_000;
const IS_COVERED_MAX_MEMORY_BYTES: u64 = 166_000;
const POST_SUPPLY_MAX_CPU_INSTRUCTIONS: u64 = 446_000;
const POST_SUPPLY_MAX_MEMORY_BYTES: u64 = 189_000;
const POST_RESERVE_MAX_CPU_INSTRUCTIONS: u64 = 1_200_000;
const POST_RESERVE_MAX_MEMORY_BYTES: u64 = 413_000;

/// Run `call` and fail when it costs more than the ceiling documented for it.
fn assert_within_budget(
    f: &Fixture,
    label: &str,
    max_cpu: u64,
    max_memory: u64,
    call: impl FnOnce(),
) {
    call();
    // The host resets its budget at every top-level invocation, so what it
    // reports now is the cost of `call` alone.
    let cpu = f.env.cost_estimate().budget().cpu_instruction_cost();
    let memory = f.env.cost_estimate().budget().memory_bytes_cost();
    std::println!("budget {label}: {cpu} CPU / {memory} bytes");
    assert!(cpu <= max_cpu, "{label} used {cpu} CPU, ceiling {max_cpu}");
    assert!(
        memory <= max_memory,
        "{label} used {memory} bytes, ceiling {max_memory}"
    );
}

#[test]
fn is_covered_stays_within_its_resource_budget() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    assert_within_budget(
        &f,
        "is_covered",
        IS_COVERED_MAX_CPU_INSTRUCTIONS,
        IS_COVERED_MAX_MEMORY_BYTES,
        || {
            assert!(f
                .ledger
                .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
        },
    );
}

#[test]
fn unpause_clears_the_flag_and_emits_the_admin() {
    let f = listed();
    f.ledger.pause();

    f.ledger.unpause();

    let (topics, data) = last_ledger_event(&f);
    assert!(!f.ledger.is_paused());
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "unpaused")
    );
    assert_eq!(
        Address::try_from_val(&f.env, &data.get(Symbol::new(&f.env, "by")).unwrap()).unwrap(),
        f.admin
    );
}

#[test]
fn a_cleared_delegate_cannot_post_and_its_figures_stop_counting() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let delegate = appoint(&f);
    post(&f, &delegate, 100 * UNIT, T0 - 60);
    f.ledger.set_issuer_delegate(&f.sac, &None);

    assert_eq!(
        f.ledger.try_post_reserve(
            &delegate,
            &f.sac,
            &UNIT,
            &(T0 - 30),
            &hash(&f.env, 4),
            &uri(&f.env)
        ),
        Err(Ok(LedgerError::NotReporter.into()))
    );
    assert_eq!(f.ledger.get_report(&f.sac, &Tier::IssuerSigned), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
}

#[test]
fn a_replaced_delegates_figures_stop_counting_until_reappointed() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let first = appoint(&f);
    post(&f, &first, 100 * UNIT, T0 - 10);
    let second = appoint(&f);
    post(&f, &second, 90 * UNIT, T0 - 60);

    // The first delegate's fresher figure no longer counts.
    let r = f.ledger.get_report(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(r.reporter, second);
    assert_eq!(
        f.ledger
            .coverage(&f.sac, &Tier::IssuerSigned)
            .unwrap()
            .reserves,
        90 * UNIT
    );

    f.ledger.set_issuer_delegate(&f.sac, &Some(first.clone()));
    let r = f.ledger.get_report(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(r.reporter, first);
}

#[test]
fn the_issuers_own_figures_count_whatever_the_delegate() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 100 * UNIT, T0 - 60);
    appoint(&f);
    f.ledger.set_issuer_delegate(&f.sac, &None);
    let r = f.ledger.get_report(&f.sac, &Tier::IssuerSigned).unwrap();
    assert_eq!(r.reporter, f.issuer);
}

#[test]
fn a_former_delegates_slot_is_reclaimed_when_the_tier_is_full() {
    let f = listed();
    post(&f, &f.issuer, UNIT, T0 - 60);
    for _ in 1..MAX_REPORTERS_PER_TIER {
        let delegate = appoint(&f);
        post(&f, &delegate, UNIT, T0 - 60);
    }
    // The tier is full: the issuer and three delegates, all now former.
    let current = appoint(&f);
    assert_eq!(post(&f, &current, UNIT, T0 - 30), Tier::IssuerSigned);
    let reporters: std::vec::Vec<Address> = f
        .ledger
        .get_reports(&f.sac)
        .iter()
        .map(|r| r.reporter)
        .collect();
    assert_eq!(reporters, std::vec![f.issuer.clone(), current]);
}

// ---- version --------------------------------------------------------------

#[test]
fn version_is_the_constant() {
    let f = setup();
    assert_eq!(f.ledger.version(), VERSION);
    assert_eq!(f.ledger.version(), 2);
}

#[test]
fn post_supply_stays_within_its_resource_budget() {
    let f = listed();
    assert_within_budget(
        &f,
        "post_supply",
        POST_SUPPLY_MAX_CPU_INSTRUCTIONS,
        POST_SUPPLY_MAX_MEMORY_BYTES,
        || {
            f.ledger
                .post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1));
        },
    );
    assert_eq!(f.ledger.get_report(&f.sac, &Tier::IssuerSigned), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
}

#[test]
fn pause_is_idempotent() {
    let f = listed();
    f.ledger.pause();
    f.ledger.pause();
    assert!(f.ledger.is_paused());
}

#[test]
fn pause_requires_the_admin() {
    let f = listed();
    let stranger = Address::generate(&f.env);
    authorise_only(&f, &[(&stranger, "pause", ().into_val(&f.env))]);
    assert_eq!(f.ledger.try_pause(), Err(Ok(auth_failure())));
}

#[test]
fn unpause_requires_the_admin() {
    let f = listed();
    f.ledger.pause();
    let stranger = Address::generate(&f.env);
    authorise_only(&f, &[(&stranger, "unpause", ().into_val(&f.env))]);
    assert_eq!(f.ledger.try_unpause(), Err(Ok(auth_failure())));
}

#[test]
fn pause_blocks_post_report_from_all_callers() {
    let f = listed();
    // Post supply and reserve so the asset has data, then pause.
    let _seq = f.env.ledger().sequence();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    f.ledger.pause();

    // Admin cannot post after pause.
    assert_eq!(
        f.ledger
            .try_post_reserve(&f.admin, &f.sac, &UNIT, &T0, &hash(&f.env, 1), &uri(&f.env)),
        Err(Ok(LedgerError::Paused.into()))
    );

    // Reporter cannot post after pause.
    assert_eq!(
        f.ledger.try_post_reserve(
            &f.auditor,
            &f.sac,
            &UNIT,
            &T0,
            &hash(&f.env, 1),
            &uri(&f.env)
        ),
        Err(Ok(LedgerError::Paused.into()))
    );

    // Random address cannot post after pause.
    let random = Address::generate(&f.env);
    assert_eq!(
        f.ledger
            .try_post_reserve(&random, &f.sac, &UNIT, &T0, &hash(&f.env, 1), &uri(&f.env)),
        Err(Ok(LedgerError::Paused.into()))
    );

    // is_covered returns Paused status.
    assert_eq!(
        f.ledger
            .try_is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        Err(Ok(LedgerError::Paused.into()))
    );
}

#[test]
fn a_paused_ledger_records_neither_supply_nor_reserves() {
    let f = listed();
    f.ledger.pause();

    assert_eq!(
        f.ledger
            .try_post_supply(&f.poster, &f.sac, &UNIT, &990, &hash(&f.env, 1)),
        Err(Ok(LedgerError::Paused.into()))
    );
    assert_eq!(
        f.ledger.try_post_reserve(
            &f.issuer,
            &f.sac,
            &UNIT,
            &T0,
            &hash(&f.env, 2),
            &uri(&f.env)
        ),
        Err(Ok(LedgerError::Paused.into()))
    );
    assert_eq!(f.ledger.get_supply(&f.sac), None);
}

#[test]
fn a_paused_ledger_refuses_is_covered_but_still_answers_coverage() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 100 * UNIT, T0);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));

    f.ledger.pause();

    assert_eq!(
        f.ledger
            .try_is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        Err(Ok(LedgerError::Paused.into()))
    );
    // Views keep working so a dashboard can still show the recorded state.
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap().bps,
        10_000
    );
}

#[test]
fn unpausing_restores_posting_and_is_covered() {
    let f = listed();
    f.ledger.pause();
    f.ledger.unpause();

    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 100 * UNIT, T0);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
}

// ---- coverage_status (#98) ------------------------------------------------

fn covered() -> Fixture {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 100 * UNIT, T0);
    f
}

#[test]
fn coverage_status_covers_fresh_figures_with_the_ratio() {
    let f = covered();
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Covered(CoveredInfo { bps: 10_000 })
    );
}

#[test]
fn coverage_status_reports_fresh_shortfall_as_uncovered() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 90 * UNIT, T0);
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Uncovered
    );
    // The ratio is still a pass when the caller asks for less.
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &9_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Covered(CoveredInfo { bps: 9_000 })
    );
}

#[test]
fn coverage_status_reports_missing_figures_as_uncovered() {
    let f = listed();
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &0, &u64::MAX, &Tier::Transcribed),
        CoverageStatus::Uncovered
    );
    // Supply alone is not a coverage answer.
    supply(&f, 100 * UNIT);
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &0, &u64::MAX, &Tier::Transcribed),
        CoverageStatus::Uncovered
    );
}

#[test]
fn coverage_status_reports_stale_with_the_last_ratio_and_age() {
    let f = covered();
    let day = 86_400;
    f.env.ledger().set_timestamp(T0 + 2 * day);

    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &day, &Tier::Transcribed),
        CoverageStatus::Stale(StaleInfo {
            last_bps: 10_000,
            age_ledgers: (2 * day / SECONDS_PER_LEDGER) as u32
        })
    );
}

#[test]
fn stale_wins_over_under_backed() {
    let f = covered();
    let day = 86_400;
    f.env.ledger().set_timestamp(T0 + 2 * day);

    // Asking for more than the last ratio still reports Stale, because a
    // stale ratio is not a verdict on backing.
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_001, &day, &Tier::Transcribed),
        CoverageStatus::Stale(StaleInfo {
            last_bps: 10_000,
            age_ledgers: (2 * day / SECONDS_PER_LEDGER) as u32
        })
    );
}

#[test]
fn coverage_status_reports_the_oldest_of_supply_and_report() {
    let f = listed();
    // Supply posted now, the report describes a figure two days old.
    supply(&f, 100 * UNIT);
    post(&f, &f.issuer, 100 * UNIT, T0 - 2 * 86_400);

    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Stale(StaleInfo {
            last_bps: 10_000,
            age_ledgers: (2 * 86_400 / SECONDS_PER_LEDGER) as u32
        })
    );
}

#[test]
fn coverage_status_reports_paused_before_anything_else() {
    let f = listed();
    f.ledger.pause();
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &10_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Paused
    );

    let f = covered();
    f.ledger.pause();
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &0, &u64::MAX, &Tier::Transcribed),
        CoverageStatus::Paused
    );
}

#[test]
fn coverage_status_uses_min_tier_and_bps_like_is_covered() {
    let f = covered();
    let day = 86_400;
    for (min_bps, max_age, min_tier) in [
        (10_000u32, day, Tier::Transcribed),
        (10_001, day, Tier::Transcribed),
        (10_000, day - 1, Tier::Transcribed),
        (10_000, day, Tier::AuditorSigned),
        (0, u64::MAX, Tier::Transcribed),
    ] {
        assert_eq!(
            f.ledger
                .coverage_status(&f.sac, &min_bps, &max_age, &min_tier)
                == CoverageStatus::Covered(CoveredInfo { bps: 10_000 }),
            f.ledger.is_covered(&f.sac, &min_bps, &max_age, &min_tier),
            "disagreed for ({min_bps}, {max_age}, {min_tier:?})"
        );
    }
}

// ---- native supply source (#99) -------------------------------------------

/// A minimal SEP-41 supply source: the test host's Stellar Asset Contract
/// does not expose `total_supply`, but a Soroban token can.
#[contract]
pub struct TestSupplyToken;

#[contractimpl]
impl TestSupplyToken {
    pub fn __constructor(env: Env, supply: i128) {
        env.storage().instance().set(&0u32, &supply);
    }

    pub fn total_supply(env: Env) -> i128 {
        env.storage().instance().get(&0u32).unwrap_or(0)
    }
}

fn native_token(f: &Fixture, supply: i128) -> Address {
    f.env.register(TestSupplyToken, (supply,))
}

#[test]
fn enable_native_supply_stores_the_token_and_emits() {
    let f = listed();
    assert_eq!(f.ledger.native_supply_token(&f.sac), None);

    f.ledger.enable_native_supply(&f.sac, &f.sac);

    let (topics, data) = last_ledger_event(&f);
    assert_eq!(
        Symbol::try_from_val(&f.env, &topics.get(0).unwrap()).unwrap(),
        Symbol::new(&f.env, "native_supply_enabled")
    );
    assert_eq!(
        Address::try_from_val(&f.env, &topics.get(1).unwrap()).unwrap(),
        f.sac
    );
    assert_eq!(
        Address::try_from_val(&f.env, &data.get(Symbol::new(&f.env, "token")).unwrap()).unwrap(),
        f.sac
    );
    assert_eq!(f.ledger.native_supply_token(&f.sac), Some(f.sac));
}

#[test]
fn enable_native_supply_requires_a_listed_asset() {
    let f = setup();
    assert_eq!(
        f.ledger.try_enable_native_supply(&f.sac, &f.sac),
        Err(Ok(LedgerError::AssetNotListed.into()))
    );
}

#[test]
fn non_watcher_cannot_dispute() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    // f.auditor has Role::Auditor, not Watcher.
    let res = f.ledger.try_dispute_report(&f.auditor, &f.sac, &T0);
    assert_eq!(res, Err(Ok(LedgerError::NotAWatcher.into())));
}

#[test]
fn duplicate_dispute_fails() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    let watcher = register_watcher(&f);
    f.ledger.dispute_report(&watcher, &f.sac, &T0);
    let res = f.ledger.try_dispute_report(&watcher, &f.sac, &T0);
    assert_eq!(res, Err(Ok(LedgerError::AlreadyDisputed.into())));
}

#[test]
fn admin_resolve_clears_the_dispute() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 60);
    let watcher = register_watcher(&f);
    f.ledger.dispute_report(&watcher, &f.sac, &(T0 - 60));

    // Frozen.
    assert_eq!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned), None);

    // Admin resolves early.
    f.ledger.resolve_dispute(&f.sac, &(T0 - 60));
    assert_eq!(f.ledger.get_dispute_status(&f.sac, &(T0 - 60)), None);
    // Report counts again.
    assert!(f.ledger.coverage(&f.sac, &Tier::AuditorSigned).is_some());
}

#[test]
fn resolve_nonexistent_dispute_fails() {
    let f = listed();
    let res = f.ledger.try_resolve_dispute(&f.sac, &T0);
    assert_eq!(res, Err(Ok(LedgerError::DisputeNotFound.into())));
}

#[test]
fn dispute_on_unlisted_asset_fails() {
    let f = setup();
    let watcher = register_watcher(&f);
    let res = f.ledger.try_dispute_report(&watcher, &f.sac, &T0);
    assert_eq!(res, Err(Ok(LedgerError::AssetNotListed.into())));
}

#[test]
fn set_and_get_dispute_hold() {
    let f = setup();
    assert_eq!(f.ledger.get_dispute_hold(), DEFAULT_DISPUTE_HOLD_LEDGERS);
    f.ledger.set_dispute_hold(&500);
    assert_eq!(f.ledger.get_dispute_hold(), 500);
}

#[test]
fn custom_dispute_hold_is_applied() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0);
    let watcher = register_watcher(&f);
    f.ledger.set_dispute_hold(&100);
    f.ledger.dispute_report(&watcher, &f.sac, &T0);
    let record = f.ledger.get_dispute_status(&f.sac, &T0).unwrap();
    assert_eq!(record.hold_until_ledger, 1_000 + 100);
}

#[test]
fn dispute_emits_event() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    let watcher = register_watcher(&f);
    f.ledger.dispute_report(&watcher, &f.sac, &T0);
    assert!(!f.env.events().all().events().is_empty());
}

#[test]
fn resolve_emits_event() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0);
    let watcher = register_watcher(&f);
    f.ledger.dispute_report(&watcher, &f.sac, &T0);
    f.ledger.resolve_dispute(&f.sac, &T0);
    assert!(!f.env.events().all().events().is_empty());
}

#[test]
fn post_report_stays_within_its_resource_budget() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    assert_within_budget(
        &f,
        "post_reserve",
        POST_RESERVE_MAX_CPU_INSTRUCTIONS,
        POST_RESERVE_MAX_MEMORY_BYTES,
        || {
            f.ledger.post_reserve(
                &f.auditor,
                &f.sac,
                &(100 * UNIT),
                &T0,
                &hash(&f.env, 2),
                &uri(&f.env),
            );
        },
    );
}

#[test]
fn enable_native_supply_requires_the_admin() {
    let f = listed();
    let stranger = Address::generate(&f.env);
    authorise_only(
        &f,
        &[(
            &stranger,
            "enable_native_supply",
            (f.sac.clone(), f.sac.clone()).into_val(&f.env),
        )],
    );
    assert_eq!(
        f.ledger.try_enable_native_supply(&f.sac, &f.sac),
        Err(Ok(auth_failure()))
    );
}

#[test]
fn coverage_prefers_the_native_supply_over_the_snapshot() {
    let f = covered();
    let token = native_token(&f, 50 * UNIT);
    f.ledger.enable_native_supply(&f.sac, &token);

    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.supply, 50 * UNIT);
    assert_eq!(c.bps, 20_000);
    // The snapshot is still readable and is the fallback.
    assert_eq!(f.ledger.get_supply(&f.sac).unwrap().amount, 100 * UNIT);
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &20_000, &86_400, &Tier::Transcribed),
        CoverageStatus::Covered(CoveredInfo { bps: 20_000 })
    );
}

#[test]
fn native_supply_is_always_as_fresh_as_the_current_ledger() {
    let f = covered();
    let day = 86_400;
    let later = T0 + 10 * day;
    f.env.ledger().set_timestamp(later);
    post(&f, &f.issuer, 100 * UNIT, later);

    // The snapshot timestamp is T0, so it is stale for a one-day window...
    assert!(!f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));

    // ...but the native figure is stamped at the current ledger.
    let token = native_token(&f, 100 * UNIT);
    f.ledger.enable_native_supply(&f.sac, &token);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &day, &Tier::Transcribed));
}

#[test]
fn a_failing_native_query_falls_back_to_the_snapshot() {
    let f = covered();
    // The registry has no sep41 total_supply entry point.
    f.ledger.enable_native_supply(&f.sac, &f.registry.address);

    let c = f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap();
    assert_eq!(c.supply, 100 * UNIT);
    assert_eq!(c.bps, 10_000);
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
}

#[test]
fn a_failing_native_query_without_a_snapshot_is_uncovered() {
    let f = listed();
    f.ledger.enable_native_supply(&f.sac, &f.registry.address);

    assert_eq!(f.ledger.coverage(&f.sac, &Tier::Transcribed), None);
    assert_eq!(
        f.ledger
            .coverage_status(&f.sac, &0, &u64::MAX, &Tier::Transcribed),
        CoverageStatus::Uncovered
    );
}

// ---- the registry-level per-asset reporter cap (#109) --------------------

#[test]
fn a_new_reporter_is_refused_at_the_asset_cap() {
    let f = listed();
    f.registry.set_max_reporters(&2);
    post(&f, &f.auditor, UNIT, T0 - 100);
    post(&f, &f.transcriber, UNIT, T0 - 100);

    // Two reporters are the whole cap; a third is refused.
    let newcomer = add_reporter(&f, Role::Auditor);
    let res = f.ledger.try_post_reserve(
        &newcomer,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReportersPerAsset.into())));
}

#[test]
fn batch_delist_removes_listed_assets_skips_unlisted_and_emits_events() {
    let f = covered();
    let issuer2 = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env));
    let sac2 = issuer2.address();
    f.ledger.list_asset(&sac2, &None);

    let unlisted = Address::generate(&f.env);

    // Passing listed (with duplicate), unlisted, and second listed asset.
    let batch = soroban_sdk::vec![
        &f.env,
        f.sac.clone(),
        unlisted.clone(),
        f.sac.clone(),
        sac2.clone(),
    ];
    f.ledger.batch_delist(&batch);

    // Exactly two AssetDelisted events should have been emitted (one per removed asset).
    // Capture events before subsequent contract calls clear the environment's event log.
    let events = f.env.events().all().filter_by_contract(&f.ledger.address);
    let delist_events = events
        .events()
        .iter()
        .filter(|e| {
            let ContractEventBody::V0(body) = &e.body;
            body.topics
                .first()
                .and_then(|t| Symbol::try_from_val(&f.env, t).ok())
                .is_some_and(|s| s == Symbol::new(&f.env, "asset_delisted"))
        })
        .count();
    assert_eq!(delist_events, 2);

    assert_eq!(f.ledger.get_asset(&f.sac), None);
    assert_eq!(f.ledger.get_asset(&sac2), None);
    assert_eq!(f.ledger.get_supply(&f.sac), None);
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 0);
    assert_eq!(f.ledger.asset_reporter_pairs(&None, &50).len(), 0);
}

#[test]
fn batch_delist_requires_admin_auth() {
    let f = listed();
    f.env.mock_auths(&[]);
    let res = f
        .ledger
        .try_batch_delist(&soroban_sdk::vec![&f.env, f.sac.clone()]);
    assert!(res.is_err());
    assert!(f.ledger.get_asset(&f.sac).is_some());
}

#[test]
fn pending_reporter_cannot_post_reserve_until_confirmed() {
    let f = listed();
    let candidate = Address::generate(&f.env);
    let name = String::from_str(&f.env, "PendingAudit");
    f.registry
        .propose_registration(&candidate, &Role::Auditor, &name, &50);

    // Pending entry is not usable for post_reserve.
    let res = f.ledger.try_post_reserve(
        &candidate,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 9),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::NotReporter.into())));

    // After confirmation, posting succeeds.
    f.registry.confirm_registration(&candidate);
    let tier = f.ledger.post_reserve(
        &candidate,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 9),
        &uri(&f.env),
    );
    assert_eq!(tier, Tier::AuditorSigned);
}

#[test]
fn the_asset_cap_applies_to_the_issuer_too() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    post(&f, &f.issuer, UNIT, T0 - 100);

    let newcomer = add_reporter(&f, Role::Auditor);
    let res = f.ledger.try_post_reserve(
        &newcomer,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReportersPerAsset.into())));
}

#[test]
fn a_revoked_reporter_frees_its_slot_at_the_asset_cap() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    post(&f, &f.auditor, UNIT, T0 - 100);
    f.registry.revoke(&f.auditor);

    let newcomer = add_reporter(&f, Role::Auditor);
    post(&f, &newcomer, UNIT, T0);

    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports.get(0).unwrap().reporter, newcomer);
}

#[test]
fn the_asset_cap_is_per_asset() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    post(&f, &f.auditor, UNIT, T0 - 100);

    let other = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address();
    f.ledger.list_asset(&other);
    let second = add_reporter(&f, Role::Auditor);
    f.ledger
        .post_reserve(&second, &other, &UNIT, &T0, &hash(&f.env, 6), &uri(&f.env));
    assert_eq!(f.ledger.get_reports(&other).len(), 1);
}

#[test]
fn a_legacy_report_counts_toward_the_asset_cap() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    write_legacy(
        &f,
        &legacy_report(&f, &f.auditor, Tier::AuditorSigned, UNIT, T0 - 50),
    );

    let newcomer = add_reporter(&f, Role::Auditor);
    let res = f.ledger.try_post_reserve(
        &newcomer,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReportersPerAsset.into())));
}

#[test]
fn stress_test_ttl_bump_across_100_sequential_operations() {
    use plimsoll_types::{DAY_IN_LEDGERS, PERSISTENT_EXTEND_TO, PERSISTENT_THRESHOLD};
    use soroban_sdk::testutils::storage::Persistent as _;

    let f = listed();
    let mut seq = f.env.ledger().sequence();
    let mut ts = T0;
    let step_ledgers = 61 * DAY_IN_LEDGERS;
    let step_seconds = 60u64;

    let supply_key = DataKey::Supply(f.sac.clone());
    let report_key = DataKey::ReportBy(f.sac.clone(), Tier::AuditorSigned, f.auditor.clone());

    for i in 1..=100u32 {
        seq += step_ledgers;
        ts += step_seconds;
        f.env.ledger().set_sequence_number(seq);
        f.env.ledger().set_timestamp(ts);

        f.ledger
            .post_supply(&f.poster, &f.sac, &(100 * UNIT), &seq, &hash(&f.env, 1));
        let supply_ttl = f.env.as_contract(&f.ledger.address, || {
            f.env.storage().persistent().get_ttl(&supply_key)
        });
        assert!(
            supply_ttl >= PERSISTENT_THRESHOLD,
            "supply TTL not extended on iteration {i}: {supply_ttl}"
        );
        assert_eq!(supply_ttl, PERSISTENT_EXTEND_TO);

        f.ledger.post_reserve(
            &f.auditor,
            &f.sac,
            &(100 * UNIT),
            &ts,
            &hash(&f.env, 2),
            &uri(&f.env),
        );
        let report_ttl = f.env.as_contract(&f.ledger.address, || {
            f.env.storage().persistent().get_ttl(&report_key)
        });
        assert!(
            report_ttl >= PERSISTENT_THRESHOLD,
            "report TTL not extended on iteration {i}: {report_ttl}"
        );
        assert_eq!(report_ttl, PERSISTENT_EXTEND_TO);

        assert!(f
            .ledger
            .is_covered(&f.sac, &10_000, &3_600, &Tier::AuditorSigned));
    }
}

fn try_post_now(f: &Fixture, who: &Address) -> Result<(), LedgerError> {
    match f
        .ledger
        .try_post_reserve(who, &f.sac, &UNIT, &T0, &hash(&f.env, 6), &uri(&f.env))
    {
        Ok(_) => Ok(()),
        Err(Ok(error)) => Err(LedgerError::try_from(error).expect("a ledger error")),
        Err(Err(error)) => panic!("post_reserve failed outside the contract: {error:?}"),
    }
}

fn can_post(f: &Fixture, who: &Address) -> Result<(), LedgerError> {
    match f.ledger.try_can_post_report(who, &f.sac) {
        Ok(Ok(())) => Ok(()),
        Err(Ok(error)) => Err(error),
        other => panic!("can_post_report failed outside the contract: {other:?}"),
    }
}

#[test]
fn can_post_report_allows_every_reporting_identity() {
    let f = listed();
    for who in [&f.issuer, &f.auditor, &f.transcriber] {
        assert_eq!(can_post(&f, who), Ok(()));
        f.ledger.can_post_report(who, &f.sac);
        // And post_reserve agrees.
        assert_eq!(try_post_now(&f, who), Ok(()));
    }
}

#[test]
fn can_post_report_rejects_an_unlisted_asset() {
    let f = setup();
    assert_eq!(can_post(&f, &f.auditor), Err(LedgerError::AssetNotListed));
    assert_eq!(
        try_post_now(&f, &f.auditor),
        Err(LedgerError::AssetNotListed)
    );
}

#[test]
fn can_post_report_rejects_a_non_reporter() {
    let f = listed();
    let stranger = Address::generate(&f.env);
    for who in [&f.poster, &stranger] {
        assert_eq!(can_post(&f, who), Err(LedgerError::NotReporter));
        assert_eq!(try_post_now(&f, who), Err(LedgerError::NotReporter));
    }
}

#[test]
fn can_post_report_reports_the_pause_first() {
    let f = setup();
    f.ledger.pause();
    // Paused wins over the unlisted asset, as it does in post_reserve.
    assert_eq!(can_post(&f, &f.auditor), Err(LedgerError::Paused));
    assert_eq!(try_post_now(&f, &f.auditor), Err(LedgerError::Paused));
}

#[test]
fn can_post_report_rejects_a_full_tier_unless_a_slot_can_be_reclaimed() {
    let f = listed();
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    for (i, auditor) in auditors.iter().enumerate() {
        post(&f, auditor, UNIT, T0 - 100 + i as u64);
    }
    let one_too_many = add_reporter(&f, Role::Auditor);
    assert_eq!(
        can_post(&f, &one_too_many),
        Err(LedgerError::TooManyReporters)
    );
    assert_eq!(
        try_post_now(&f, &one_too_many),
        Err(LedgerError::TooManyReporters)
    );
    // A reporter already holding a slot is not blocked by the cap.
    assert_eq!(can_post(&f, &auditors[0]), Ok(()));

    // Revoking a holder frees a slot post_reserve would reclaim.
    f.registry.revoke(&auditors[1]);
    assert_eq!(can_post(&f, &one_too_many), Ok(()));
    assert_eq!(try_post_now(&f, &one_too_many), Ok(()));
}

#[test]
fn can_post_report_writes_no_storage() {
    use soroban_sdk::testutils::storage::Persistent as _;

    let f = listed();
    let key = DataKey::Asset(f.sac.clone());
    let ttl = |f: &Fixture| {
        f.env.as_contract(&f.ledger.address, || {
            f.env.storage().persistent().get_ttl(&key)
        })
    };
    // Move close enough to expiry that any read that extends TTL would.
    let remaining = ttl(&f);
    f.env
        .ledger()
        .set_sequence_number(f.env.ledger().sequence() + remaining - 10);
    let before = ttl(&f);
    assert!(before < PERSISTENT_THRESHOLD);

    assert_eq!(can_post(&f, &f.auditor), Ok(()));
    assert_eq!(ttl(&f), before, "can_post_report must not extend TTLs");
    assert!(f.ledger.get_reports(&f.sac).is_empty());

    // get_asset, by contrast, extends it.
    f.ledger.get_asset(&f.sac);
    assert!(ttl(&f) > before);
}

// ---- last_updated (#123) --------------------------------------------------

#[test]
fn last_updated_is_none_for_an_asset_that_is_not_listed() {
    let f = listed();
    let other = another_asset(&f);
    post(&f, &f.auditor, UNIT, T0 - 10);

    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0));
    // Unlisted, so not the asset the report was posted for, and not askable.
    assert_eq!(f.ledger.last_updated(&other), None);
}

#[test]
fn last_updated_is_none_while_only_a_supply_figure_exists() {
    let f = listed();
    supply(&f, 100 * UNIT);
    // Never reported on is a different answer from reported long ago.
    assert_eq!(f.ledger.last_updated(&f.sac), None);
}

#[test]
fn last_updated_is_the_post_timestamp_not_the_as_of() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 500);
    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0));

    f.env.ledger().set_timestamp(T0 + 60);
    post(&f, &f.auditor, UNIT, T0 - 400);
    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0 + 60));
}

#[test]
fn last_updated_spans_every_tier() {
    let f = listed();
    post(&f, &f.transcriber, UNIT, T0 - 300);
    f.env.ledger().set_timestamp(T0 + 10);
    post(&f, &f.issuer, UNIT, T0 - 200);
    f.env.ledger().set_timestamp(T0 + 20);
    post(&f, &f.auditor, UNIT, T0 - 100);

    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0 + 20));
}

#[test]
fn last_updated_includes_a_report_that_stopped_counting() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 10);
    f.env.ledger().set_timestamp(T0 + 30);
    post(&f, &f.transcriber, UNIT, T0 - 5);
    f.registry.revoke(&f.transcriber);

    // Only the auditor's figure still counts, but the revoked transcriber's
    // later post is still the most recent one.
    assert_eq!(f.ledger.get_reports(&f.sac).len(), 1);
    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0 + 30));
}

#[test]
fn last_updated_reads_a_legacy_report() {
    let f = listed();
    let legacy = legacy_report(&f, &f.auditor, Tier::AuditorSigned, UNIT, T0 - 50);
    write_legacy(&f, &legacy);

    assert_eq!(f.ledger.last_updated(&f.sac), Some(T0 - 50));
}

// ---- get_all_latest_reports (#166) ----------------------------------------

#[test]
fn get_all_latest_reports_is_empty_before_anything_is_posted() {
    let f = listed();
    assert!(f.ledger.get_all_latest_reports(&None, &10).is_empty());
}

#[test]
fn get_all_latest_reports_returns_only_the_latest_figure_per_pair() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 50 * UNIT, T0 - 300);
    f.env.ledger().set_timestamp(T0 + 10);
    post(&f, &f.auditor, 100 * UNIT, T0 - 200);

    let reports = f.ledger.get_all_latest_reports(&None, &10);
    assert_eq!(reports.len(), 1);
    let report = reports.get(0).unwrap();
    assert_eq!(report.amount, 100 * UNIT);
    assert_eq!(report.as_of, T0 - 200);
    assert_eq!(report.posted_at, T0 + 10);
}

#[test]
fn get_all_latest_reports_orders_like_asset_reporter_pairs() {
    let f = listed();
    one_report_per_tier(&f);

    let pairs = f.ledger.asset_reporter_pairs(&None, &10);
    let reports = f.ledger.get_all_latest_reports(&None, &10);
    assert_eq!(reports.len(), pairs.len());
    for i in 0..pairs.len() {
        let (asset, reporter) = pairs.get(i).unwrap();
        let report = reports.get(i).unwrap();
        assert_eq!(asset, f.sac);
        assert_eq!(report.reporter, reporter);
    }
    assert_eq!(reports.get(0).unwrap().tier, Tier::AuditorSigned);
    assert_eq!(reports.get(1).unwrap().tier, Tier::IssuerSigned);
    assert_eq!(reports.get(2).unwrap().tier, Tier::Transcribed);
}

#[test]
fn get_all_latest_reports_picks_a_reporters_freshest_tier() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.transcriber, 100 * UNIT, T0 - 300);
    f.registry.set_reporter(
        &f.transcriber,
        &Role::Auditor,
        &String::from_str(&f.env, "promoted"),
    );
    f.env.ledger().set_timestamp(T0 + 10);
    post(&f, &f.transcriber, 90 * UNIT, T0 - 200);

    let reports = f.ledger.get_all_latest_reports(&None, &10);
    assert_eq!(reports.len(), 1);
    // The transcriber has an entry at two tiers; the fresher one wins.
    let report = reports.get(0).unwrap();
    assert_eq!(report.tier, Tier::AuditorSigned);
    assert_eq!(report.as_of, T0 - 200);
}

#[test]
fn get_all_latest_reports_keeps_a_report_whose_reporter_no_longer_counts() {
    let f = listed();
    post(&f, &f.auditor, UNIT, T0 - 10);
    f.registry.revoke(&f.auditor);

    assert!(f.ledger.get_reports(&f.sac).is_empty());
    let reports = f.ledger.get_all_latest_reports(&None, &10);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports.get(0).unwrap().reporter, f.auditor);
}

#[test]
fn get_all_latest_reports_pages_with_a_cursor() {
    let f = listed();
    let other = another_asset(&f);
    f.ledger.list_asset(&other, &None);
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 300);
    post(&f, &f.issuer, 100 * UNIT, T0 - 200);
    f.ledger.post_reserve(
        &f.transcriber,
        &other,
        &UNIT,
        &(T0 - 100),
        &hash(&f.env, 4),
        &uri(&f.env),
    );
    f.ledger.post_reserve(
        &f.auditor,
        &other,
        &UNIT,
        &(T0 - 50),
        &hash(&f.env, 4),
        &uri(&f.env),
    );

    let all = f.ledger.get_all_latest_reports(&None, &10);
    assert_eq!(all.len(), 4);

    let first = f.ledger.get_all_latest_reports(&None, &3);
    let second = f.ledger.get_all_latest_reports(&Some(3), &3);
    assert_eq!(first.len(), 3);
    assert_eq!(second.len(), 1);
    for i in 0..3 {
        assert_eq!(first.get(i).unwrap(), all.get(i).unwrap());
    }
    assert_eq!(second.get(0).unwrap(), all.get(3).unwrap());

    // The explicit zero cursor is the default, and a zero limit is empty.
    assert_eq!(f.ledger.get_all_latest_reports(&Some(0), &3), first);
    assert!(f.ledger.get_all_latest_reports(&None, &0).is_empty());
    assert!(f.ledger.get_all_latest_reports(&Some(4), &3).is_empty());
    assert!(f.ledger.get_all_latest_reports(&Some(99), &3).is_empty());
}

#[test]
fn get_all_latest_reports_caps_a_page_at_fifty() {
    let f = setup();
    let auditors: std::vec::Vec<Address> =
        (0..4).map(|_| add_reporter(&f, Role::Auditor)).collect();
    let transcribers: std::vec::Vec<Address> = (0..4)
        .map(|_| add_reporter(&f, Role::Transcriber))
        .collect();

    // Six assets, each with four auditors, the issuer and four transcribers:
    // 54 pairs, more than one page may carry.
    for _ in 0..6 {
        let handle = f
            .env
            .register_stellar_asset_contract_v2(Address::generate(&f.env));
        let sac = handle.address();
        let issuer = handle.issuer().address();
        f.ledger.list_asset(&sac, &None);
        for (i, who) in auditors.iter().enumerate() {
            f.ledger.post_reserve(
                who,
                &sac,
                &UNIT,
                &(T0 - 1_000 + i as u64),
                &hash(&f.env, 4),
                &uri(&f.env),
            );
        }
        f.ledger.post_reserve(
            &issuer,
            &sac,
            &UNIT,
            &(T0 - 900),
            &hash(&f.env, 4),
            &uri(&f.env),
        );
        for (i, who) in transcribers.iter().enumerate() {
            f.ledger.post_reserve(
                who,
                &sac,
                &UNIT,
                &(T0 - 800 + i as u64),
                &hash(&f.env, 4),
                &uri(&f.env),
            );
        }
    }

    let first = f.ledger.get_all_latest_reports(&None, &1_000);
    assert_eq!(first.len(), MAX_PAIRS_PER_CALL);

    let mut total = 0u32;
    let mut cursor: Option<u32> = None;
    loop {
        let page = f.ledger.get_all_latest_reports(&cursor, &1_000);
        assert!(page.len() <= MAX_PAIRS_PER_CALL);
        if page.is_empty() {
            break;
        }
        total += page.len();
        cursor = Some(total);
    }
    assert_eq!(total, 54);
}

// ---- historical_coverage_bps (#164) ---------------------------------------

/// The ratio the ledger reports for `f.sac` at `as_of_ledger`.
fn hist(f: &Fixture, max_age: u32, as_of_ledger: u32) -> Option<u128> {
    f.ledger
        .historical_coverage_bps(&f.sac, &max_age, &as_of_ledger)
}

#[test]
fn historical_coverage_bps_is_none_until_both_sides_are_posted() {
    let f = listed();
    assert_eq!(hist(&f, u32::MAX, 1_000), None);
    supply(&f, 100 * UNIT);
    // A supply figure on its own is not coverage.
    assert_eq!(hist(&f, u32::MAX, 1_000), None);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);
    assert_eq!(hist(&f, u32::MAX, 1_000), Some(10_000));
}

#[test]
fn historical_coverage_bps_answers_a_past_ledger() {
    let f = listed();
    supply(&f, 400 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 300);
    assert_eq!(hist(&f, u32::MAX, 1_000), Some(2_500));

    f.env.ledger().set_sequence_number(1_050);
    f.env.ledger().set_timestamp(T0 + 50);
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &1_040, &hash(&f.env, 1));

    // The 400 * UNIT snapshot was replaced, and the ledger keeps only the
    // latest, so a ledger between the two posts has no supply figure to read.
    assert_eq!(hist(&f, u32::MAX, 1_049), None);
    assert_eq!(hist(&f, u32::MAX, 1_050), Some(10_000));
    // At the newest figures the replay agrees with the live answer.
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::Transcribed).unwrap().bps,
        10_000
    );
}

// ---- get_coverage_snapshot (#107) -----------------------------------------

#[test]
fn coverage_snapshot_matches_coverage_at_its_posting_ledger() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    let snapshot = f.ledger.get_coverage_snapshot(&f.sac, &1_000).unwrap();
    assert_eq!(snapshot.bps, 10_000);
    assert_eq!(snapshot.supply, 100 * UNIT);
    assert_eq!(snapshot.reserves, 100 * UNIT);
    assert_eq!(snapshot.tier, Tier::IssuerSigned);
    assert_eq!(snapshot.supply_ledger, 990);
    assert_eq!(snapshot.supply_timestamp, T0);
    assert_eq!(snapshot.report_as_of, T0);
    // The same figures `coverage` reports now, since nothing has moved since.
    assert_eq!(
        f.ledger.coverage(&f.sac, &Tier::Transcribed),
        Some(snapshot)
    );
}

#[test]
fn coverage_snapshot_is_none_before_the_figures_existed() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    // Both figures landed at ledger 1_000, so nothing was on chain at 999.
    assert_eq!(f.ledger.get_coverage_snapshot(&f.sac, &999), None);
}

#[test]
fn coverage_snapshot_ignores_a_report_posted_later() {
    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.env.ledger().set_sequence_number(1_010);
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    // Supply was on chain at 1_005 but the only report was posted at 1_010.
    assert_eq!(f.ledger.get_coverage_snapshot(&f.sac, &1_005), None);
    assert!(f.ledger.get_coverage_snapshot(&f.sac, &1_010).is_some());
}

#[test]
fn coverage_snapshot_is_none_without_a_supply_snapshot() {
    let f = listed();
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    assert_eq!(f.ledger.get_coverage_snapshot(&f.sac, &1_000), None);
}

#[test]
fn coverage_snapshot_rejects_a_future_ledger() {
    let f = listed();
    assert_eq!(
        f.ledger.try_get_coverage_snapshot(&f.sac, &1_001),
        Err(Ok(LedgerError::FutureLedger.into()))
    );
}

#[test]
fn coverage_snapshot_follows_an_asset_alias() {
    let f = listed();
    let successor = second_sac(&f);
    f.ledger.alias_asset(&f.sac, &successor);
    f.ledger
        .post_supply(&f.poster, &successor, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.auditor,
        &successor,
        &(50 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    let snapshot = f.ledger.get_coverage_snapshot(&f.sac, &1_000).unwrap();
    assert_eq!(snapshot.bps, 5_000);
    assert_eq!(snapshot.tier, Tier::AuditorSigned);
}

#[test]
fn coverage_snapshot_extends_no_ttl() {
    use soroban_sdk::testutils::storage::Persistent as _;

    let f = listed();
    f.ledger
        .post_supply(&f.poster, &f.sac, &(100 * UNIT), &990, &hash(&f.env, 1));
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &T0,
        &hash(&f.env, 2),
        &uri(&f.env),
    );

    let key = DataKey::Supply(f.sac.clone());
    let ttl = |f: &Fixture| {
        f.env.as_contract(&f.ledger.address, || {
            f.env.storage().persistent().get_ttl(&key)
        })
    };
    // Move close enough to expiry that any read that extends TTL would.
    let remaining = ttl(&f);
    f.env
        .ledger()
        .set_sequence_number(f.env.ledger().sequence() + remaining - 10);
    let before = ttl(&f);
    assert!(before < PERSISTENT_THRESHOLD);

    assert!(f.ledger.get_coverage_snapshot(&f.sac, &1_000).is_some());
    assert_eq!(
        ttl(&f),
        before,
        "get_coverage_snapshot must not extend TTLs"
    );
}

// ---- configurable minimum doc_uri length (#128) ---------------------------

#[test]
fn min_doc_uri_len_defaults_to_ten() {
    let f = listed();
    assert_eq!(f.ledger.min_doc_uri_len(), DEFAULT_MIN_DOC_URI_LEN);
    assert_eq!(f.ledger.min_doc_uri_len(), 10);
}

#[test]
fn report_rejects_a_uri_shorter_than_the_default_minimum() {
    let f = listed();
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &String::from_str(&f.env, "ipfs://x"),
    );
    assert_eq!(res, Err(Ok(LedgerError::UriTooShort.into())));
}

#[test]
fn report_accepts_a_uri_at_the_minimum_length() {
    let f = listed();
    let exactly_ten = String::from_str(&f.env, "ipfs://abc");
    assert_eq!(exactly_ten.len(), 10);
    f.ledger.post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &exactly_ten,
    );

    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .doc_uri,
        exactly_ten
    );
}

#[test]
fn historical_coverage_bps_counts_age_in_ledgers_inclusively() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);
    f.env.ledger().set_sequence_number(1_010);

    // Both figures were posted at 1_000: ten ledgers old at 1_010 is accepted,
    // nine is not, so the comparison is inclusive as in `is_covered`.
    assert_eq!(hist(&f, 10, 1_010), Some(10_000));
    assert_eq!(hist(&f, 9, 1_010), None);
    assert_eq!(hist(&f, 0, 1_000), Some(10_000));
    assert_eq!(hist(&f, 0, 1_001), None);
}

#[test]
fn historical_coverage_bps_is_none_for_a_future_ledger() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);

    // Answering about a ledger that has not happened would be a guess.
    assert_eq!(hist(&f, u32::MAX, 1_001), None);
}

#[test]
fn historical_coverage_bps_cannot_reconstruct_a_replaced_report() {
    let f = listed();
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);
    assert_eq!(hist(&f, u32::MAX, 1_000), Some(10_000));

    f.env.ledger().set_sequence_number(1_010);
    f.env.ledger().set_timestamp(T0 + 50);
    post(&f, &f.auditor, 90 * UNIT, T0 + 50);

    // The figure posted at 1_000 was replaced, so a query at 1_005 has no
    // report posted by then; the events carry the ratio it gave.
    assert_eq!(hist(&f, u32::MAX, 1_005), None);
    assert_eq!(hist(&f, u32::MAX, 1_010), Some(9_000));
}

#[test]
fn historical_coverage_bps_is_per_asset() {
    let f = listed();
    let other = another_asset(&f);
    supply(&f, 100 * UNIT);
    post(&f, &f.auditor, 100 * UNIT, T0 - 100);

    assert_eq!(hist(&f, u32::MAX, 1_000), Some(10_000));
    // `other` is not listed, so it has no figures to replay.
    assert_eq!(
        f.ledger.historical_coverage_bps(&other, &u32::MAX, &1_000),
        None
    );
}

#[test]
fn the_asset_cap_counts_reporters_not_entries() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    post(&f, &f.transcriber, UNIT, T0 - 100);
    // A role change starts a new entry at a new tier, but it is still the same
    // reporter: the slot is theirs at both tiers.
    f.registry.set_reporter(
        &f.transcriber,
        &Role::Auditor,
        &String::from_str(&f.env, "promoted"),
    );
    let tier = post(&f, &f.transcriber, 2 * UNIT, T0 - 100);
    assert_eq!(tier, Tier::AuditorSigned);
}

#[test]
fn the_default_cap_clears_the_most_reporters_the_tier_caps_allow() {
    let f = listed();
    let mut reporters = std::vec![f.auditor.clone(), f.transcriber.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        reporters.push(add_reporter(&f, Role::Auditor));
        reporters.push(add_reporter(&f, Role::Transcriber));
    }
    for (i, reporter) in reporters.iter().enumerate() {
        post(&f, reporter, UNIT, T0 - 100 + i as u64);
    }

    // Four auditors and four transcribers: eight distinct reporters, and the
    // tier caps allow at most twelve entries across the three tiers, both
    // under the default cap of 20.
    assert_eq!(
        f.ledger.get_reports(&f.sac).len(),
        2 * MAX_REPORTERS_PER_TIER,
    );
}

#[test]
fn admin_can_lower_the_minimum() {
    let f = listed();
    let eight = String::from_str(&f.env, "ipfs://x");
    assert_eq!(eight.len(), 8);
    let rejected =
        f.ledger
            .try_post_reserve(&f.auditor, &f.sac, &UNIT, &T0, &hash(&f.env, 1), &eight);
    assert_eq!(rejected, Err(Ok(LedgerError::UriTooShort.into())));

    f.ledger.set_min_doc_uri_len(&8);
    assert_eq!(f.ledger.min_doc_uri_len(), 8);
    f.ledger
        .post_reserve(&f.auditor, &f.sac, &UNIT, &T0, &hash(&f.env, 2), &eight);
    assert_eq!(
        f.ledger
            .get_report(&f.sac, &Tier::AuditorSigned)
            .unwrap()
            .doc_uri,
        eight
    );
}

#[test]
fn a_full_tier_is_refused_before_the_asset_cap() {
    let f = listed();
    let mut auditors = std::vec![f.auditor.clone()];
    for _ in 1..MAX_REPORTERS_PER_TIER {
        auditors.push(add_reporter(&f, Role::Auditor));
    }
    for (i, auditor) in auditors.iter().enumerate() {
        post(&f, auditor, UNIT, T0 - 100 + i as u64);
    }

    // The tier cap is tighter than the asset cap, so it is the one reported.
    let one_too_many = add_reporter(&f, Role::Auditor);
    let res = f.ledger.try_post_reserve(
        &one_too_many,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 5),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::TooManyReporters.into())));
}

#[test]
fn a_batch_registered_reporter_still_hits_the_asset_cap() {
    let f = listed();
    f.registry.set_max_reporters(&1);
    let first = Address::generate(&f.env);
    let second = Address::generate(&f.env);
    f.registry.batch_register(&Vec::from_array(
        &f.env,
        [
            ReporterEntry {
                reporter: first.clone(),
                role: Role::Auditor,
                name: String::from_str(&f.env, "first"),
            },
            ReporterEntry {
                reporter: second.clone(),
                role: Role::Auditor,
                name: String::from_str(&f.env, "second"),
            },
        ],
    ));
    post(&f, &first, UNIT, T0 - 100);

    let res =
        f.ledger
            .try_post_reserve(&second, &f.sac, &UNIT, &T0, &hash(&f.env, 5), &uri(&f.env));
    assert_eq!(res, Err(Ok(LedgerError::TooManyReportersPerAsset.into())));
}

#[test]
fn minimum_of_zero_still_rejects_an_empty_uri() {
    let f = listed();
    f.ledger.set_min_doc_uri_len(&0);
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &String::from_str(&f.env, ""),
    );
    assert_eq!(res, Err(Ok(LedgerError::InvalidUri.into())));
}

#[test]
fn admin_can_raise_the_minimum() {
    let f = listed();
    f.ledger.set_min_doc_uri_len(&64);
    let res = f.ledger.try_post_reserve(
        &f.auditor,
        &f.sac,
        &UNIT,
        &T0,
        &hash(&f.env, 1),
        &uri(&f.env),
    );
    assert_eq!(res, Err(Ok(LedgerError::UriTooShort.into())));
}

#[test]
fn minimum_longer_than_the_uri_cap_is_rejected() {
    let f = listed();
    assert_eq!(
        f.ledger.try_set_min_doc_uri_len(&(MAX_URI_LEN + 1)),
        Err(Ok(LedgerError::InvalidUri.into()))
    );
    assert_eq!(f.ledger.min_doc_uri_len(), 10);
}

#[test]
fn setting_the_minimum_requires_admin_auth() {
    let f = listed();
    f.env.mock_auths(&[]);
    assert!(f.ledger.try_set_min_doc_uri_len(&5).is_err());
    assert_eq!(f.ledger.min_doc_uri_len(), 10);
}

// ---- protocol version on stored reports ----------------------------------

#[test]
fn a_posted_report_carries_the_protocol_version() {
    let f = listed();
    post(&f, &f.auditor, 100 * UNIT, T0 - 10);
    let report = f.ledger.get_report(&f.sac, &Tier::AuditorSigned).unwrap();
    assert_eq!(report.protocol_version, PROTOCOL_VERSION);
}

/// Store `report` in the encoding used before `protocol_version` existed.
fn write_unversioned(f: &Fixture, key: &DataKey, report: &ReserveReport) {
    f.env.as_contract(&f.ledger.address, || {
        let encoded: Val = report.into_val(&f.env);
        let mut fields = Map::<Symbol, Val>::try_from_val(&f.env, &encoded).unwrap();
        fields.remove(Symbol::new(&f.env, "protocol_version"));
        f.env.storage().persistent().set(key, &fields);
    });
}

#[test]
fn an_unversioned_report_reads_as_version_zero() {
    let f = listed();
    supply(&f, 100 * UNIT);
    let mut old = legacy_report(&f, &f.auditor, Tier::AuditorSigned, 100 * UNIT, T0 - 50);
    old.protocol_version = 0;
    let key = DataKey::Report(f.sac.clone(), Tier::AuditorSigned);
    write_unversioned(&f, &key, &old);

    assert_eq!(
        f.ledger.get_report(&f.sac, &Tier::AuditorSigned),
        Some(old.clone())
    );
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &3_600, &Tier::AuditorSigned));

    // The next post at the tier migrates the old entry, and stamps its own.
    let second = Address::generate(&f.env);
    f.registry
        .set_reporter(&second, &Role::Auditor, &String::from_str(&f.env, "Second"));
    post(&f, &second, 100 * UNIT, T0 - 10);
    let reports = f.ledger.get_reports(&f.sac);
    assert_eq!(reports.len(), 2);
    assert_eq!(reports.get(0), Some(old));
    assert_eq!(reports.get(1).unwrap().protocol_version, PROTOCOL_VERSION);

    // A reporter can replace their own unversioned entry.
    post(&f, &f.auditor, 100 * UNIT, T0 - 5);
    let replaced = f.ledger.get_reports(&f.sac).get(0).unwrap();
    assert_eq!(replaced.protocol_version, PROTOCOL_VERSION);
}

// ---- reporter contribution -----------------------------------------------

#[test]
fn contribution_is_each_reporters_share_of_counting_reserves() {
    let f = listed();
    post(&f, &f.auditor, 75 * UNIT, T0 - 10);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.auditor),
        Some(10_000)
    );
    post(&f, &f.transcriber, 25 * UNIT, T0 - 20);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.auditor),
        Some(7_500)
    );
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.transcriber),
        Some(2_500)
    );
}

#[test]
fn contribution_rounds_down() {
    let f = listed();
    post(&f, &f.auditor, 1, T0 - 10);
    post(&f, &f.transcriber, 2, T0 - 10);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.auditor),
        Some(3_333)
    );
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.transcriber),
        Some(6_666)
    );
}

#[test]
fn contribution_is_none_when_no_share_is_defined() {
    let f = listed();
    let stranger = Address::generate(&f.env);
    let share = |who: &Address| f.ledger.reporter_contribution_bps(&f.sac, who);
    assert_eq!(share(&f.auditor), None);
    // A zero figure is a real statement, but a share of zero is not.
    post(&f, &f.auditor, 0, T0 - 10);
    assert_eq!(share(&f.auditor), None);
    post(&f, &f.transcriber, i128::MAX, T0 - 10);
    assert_eq!(share(&f.auditor), Some(0));
    assert_eq!(share(&f.transcriber), Some(10_000));
    assert_eq!(share(&stranger), None);
    // The total no longer fits in `i128`.
    post(&f, &f.auditor, 1, T0 - 5);
    assert_eq!(share(&f.transcriber), None);
}

#[test]
fn contribution_ignores_revoked_reporters() {
    let f = listed();
    post(&f, &f.auditor, 50 * UNIT, T0 - 10);
    post(&f, &f.transcriber, 50 * UNIT, T0 - 10);
    f.registry.revoke(&f.transcriber);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.auditor),
        Some(10_000)
    );
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.transcriber),
        None
    );
}

#[test]
fn contribution_counts_an_issuer_who_is_also_an_auditor_once() {
    let f = listed();
    // The issuer always posts at `IssuerSigned`, so write the second, older
    // entry directly, as a legacy report at the auditor tier.
    f.registry.set_reporter(
        &f.issuer,
        &Role::Auditor,
        &String::from_str(&f.env, "Issuer"),
    );
    let older = legacy_report(&f, &f.issuer, Tier::AuditorSigned, 900 * UNIT, T0 - 50);
    write_legacy(&f, &older);
    post(&f, &f.issuer, 50 * UNIT, T0 - 10);
    post(&f, &f.transcriber, 50 * UNIT, T0 - 10);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&f.sac, &f.issuer),
        Some(5_000)
    );
}

#[test]
fn contribution_follows_an_alias() {
    let f = listed();
    post(&f, &f.auditor, 50 * UNIT, T0 - 10);
    let old = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env))
        .address();
    f.ledger.list_asset(&old);
    f.ledger.alias_asset(&old, &f.sac);
    assert_eq!(
        f.ledger.reporter_contribution_bps(&old, &f.auditor),
        Some(10_000)
    );
}

#[test]
fn contribution_ignores_disputed_figures() {
    let f = listed();
    let watcher = Address::generate(&f.env);
    f.registry.set_reporter(
        &watcher,
        &Role::Watcher,
        &String::from_str(&f.env, "watcher"),
    );
    post(&f, &f.auditor, 50 * UNIT, T0 - 10);
    post(&f, &f.transcriber, 50 * UNIT, T0 - 20);
    f.ledger.dispute_report(&watcher, &f.sac, &(T0 - 20));
    let share = |who: &Address| f.ledger.reporter_contribution_bps(&f.sac, who);
    assert_eq!(share(&f.auditor), Some(10_000));
    assert_eq!(share(&f.transcriber), None);

    f.ledger.resolve_dispute(&f.sac, &(T0 - 20));
    assert_eq!(share(&f.transcriber), Some(5_000));
}

// ---- batch_list_assets (#255) --------------------------------------------

fn make_sacs(f: &Fixture, count: u32) -> Vec<Address> {
    let mut out = Vec::new(&f.env);
    for _ in 0..count {
        let admin = Address::generate(&f.env);
        let sac = f.env.register_stellar_asset_contract_v2(admin).address();
        out.push_back(sac);
    }
    out
}

#[test]
fn batch_list_assets_registers_every_asset_in_one_call() {
    let f = setup();
    let list = make_sacs(&f, 3);
    let records = f.ledger.batch_list_assets(&list);
    assert_eq!(records.len(), 3);
    assert_eq!(f.ledger.asset_count(), 3);
    for sac in list.iter() {
        assert!(f.ledger.get_asset(&sac).is_some());
    }
}

#[test]
fn batch_list_assets_accepts_the_maximum_of_twenty() {
    let f = setup();
    let list = make_sacs(&f, 20);
    let records = f.ledger.batch_list_assets(&list);
    assert_eq!(records.len(), 20);
    assert_eq!(f.ledger.asset_count(), 20);
}

#[test]
fn batch_list_assets_rejects_an_empty_batch() {
    let f = setup();
    let empty: Vec<Address> = Vec::new(&f.env);
    assert_eq!(
        f.ledger.try_batch_list_assets(&empty),
        Err(Ok(LedgerError::EmptyBatch.into()))
    );
}

#[test]
fn batch_list_assets_rejects_more_than_twenty() {
    let f = setup();
    let list = make_sacs(&f, 21);
    assert_eq!(
        f.ledger.try_batch_list_assets(&list),
        Err(Ok(LedgerError::TooManyAssets.into()))
    );
    assert_eq!(f.ledger.asset_count(), 0);
}

#[test]
fn batch_list_assets_rejects_an_already_listed_asset() {
    let f = listed();
    let mut list = Vec::new(&f.env);
    list.push_back(f.sac.clone());
    assert_eq!(
        f.ledger.try_batch_list_assets(&list),
        Err(Ok(LedgerError::AlreadyListed.into()))
    );
}

#[test]
fn batch_list_assets_requires_admin_auth() {
    let f = setup();
    let list = make_sacs(&f, 1);
    f.env.mock_auths(&[]);
    assert!(f.ledger.try_batch_list_assets(&list).is_err());
    assert_eq!(f.ledger.asset_count(), 0);
}

// ---- asset succession (#257) ---------------------------------------------

fn two_listed(f: &Fixture) -> (Address, Address) {
    let old = f.sac.clone();
    if f.ledger.get_asset(&old).is_none() {
        f.ledger.list_asset(&old);
    }
    let admin = Address::generate(&f.env);
    let replacement = f.env.register_stellar_asset_contract_v2(admin).address();
    f.ledger.list_asset(&replacement);
    (old, replacement)
}

#[test]
fn retire_asset_points_the_old_asset_at_its_replacement() {
    let f = setup();
    let (old, replacement) = two_listed(&f);
    f.ledger.retire_asset(&old, &replacement);

    assert!(f.ledger.is_retired(&old));
    assert_eq!(f.ledger.successor_of(&old), Some(replacement.clone()));
    assert_eq!(f.ledger.retired_at(&old), Some(T0));
    assert_eq!(f.ledger.get_alias(&old), Some(replacement.clone()));
    assert!(!f.ledger.is_retired(&replacement));
}

#[test]
fn retire_asset_emits_its_event() {
    let f = setup();
    let (old, replacement) = two_listed(&f);
    f.ledger.retire_asset(&old, &replacement);
    let topics = last_ledger_topics(&f);
    let expected: Vec<Val> = (Symbol::new(&f.env, "asset_retired"), old.clone()).into_val(&f.env);
    assert_eq!(topics, expected);
}

#[test]
fn retire_asset_rejects_an_unlisted_asset() {
    let f = setup();
    let (old, replacement) = two_listed(&f);
    let unlisted = Address::generate(&f.env);
    assert_eq!(
        f.ledger.try_retire_asset(&unlisted, &replacement),
        Err(Ok(LedgerError::AssetNotListed.into()))
    );
    assert_eq!(
        f.ledger.try_retire_asset(&old, &unlisted),
        Err(Ok(LedgerError::AssetNotListed.into()))
    );
}

#[test]
fn retire_asset_rejects_self_succession() {
    let f = setup();
    let (old, _) = two_listed(&f);
    assert_eq!(
        f.ledger.try_retire_asset(&old, &old),
        Err(Ok(LedgerError::SelfAlias.into()))
    );
}

#[test]
fn retire_asset_rejects_a_second_retirement() {
    let f = setup();
    let (old, replacement) = two_listed(&f);
    f.ledger.retire_asset(&old, &replacement);
    assert_eq!(
        f.ledger.try_retire_asset(&old, &replacement),
        Err(Ok(LedgerError::AlreadyRetired.into()))
    );
}

#[test]
fn retire_asset_requires_admin_auth() {
    let f = setup();
    let (old, replacement) = two_listed(&f);
    f.env.mock_auths(&[]);
    assert!(f.ledger.try_retire_asset(&old, &replacement).is_err());
    assert!(!f.ledger.is_retired(&old));
}
