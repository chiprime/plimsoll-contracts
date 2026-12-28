//! Wall-clock benchmarks for the coverage calculation hot paths.
//!
//! The contract tests already pin CPU and memory ceilings through Soroban's
//! cost estimate (`resource-budgets.json`). This binary complements them with
//! native wall-clock timings for the paths another contract pays for on every
//! call: the basis-point calculation, `is_covered`, `coverage`, `post_supply`
//! and `post_reserve`.
//!
//! Run with:
//!
//!     cargo run --release -p plimsoll-bench
//!     cargo run --release -p plimsoll-bench -- --json target/benchmarks.json
//!     PLIMSOLL_BENCH_ITERS=2000 cargo run --release -p plimsoll-bench
//!
//! No external benchmark library is used: the suite has no new dependencies
//! and runs on the pinned toolchain.

use std::hint::black_box;
use std::time::{Duration, Instant};

use coverage_ledger::{CoverageLedger, CoverageLedgerClient};
use plimsoll_types::{coverage_bps, Role, Tier};
use reporter_registry::{ReporterRegistry, ReporterRegistryClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    Address, BytesN, Env, String as SorobanString,
};

const T0: u64 = 1_700_000_000;
const UNIT: i128 = 10_000_000;
const START_LEDGER: u32 = 1_000;
const DEFAULT_CONTRACT_ITERATIONS: u32 = 500;
const BPS_ITERATIONS: u32 = 1_000_000;

struct BenchResult {
    name: &'static str,
    iterations: u32,
    total: Duration,
}

impl BenchResult {
    fn ns_per_op(&self) -> f64 {
        self.total.as_nanos() as f64 / self.iterations as f64
    }

    fn ops_per_sec(&self) -> f64 {
        self.iterations as f64 / self.total.as_secs_f64()
    }
}

fn measure(name: &'static str, iterations: u32, mut call: impl FnMut()) -> BenchResult {
    let start = Instant::now();
    for _ in 0..iterations {
        call();
    }
    BenchResult {
        name,
        iterations,
        total: start.elapsed(),
    }
}

fn hash(env: &Env, byte: u8) -> BytesN<32> {
    BytesN::from_array(env, &[byte; 32])
}

fn uri(env: &Env) -> SorobanString {
    SorobanString::from_str(env, "https://example.org/attestation-2026-09.pdf")
}

struct Fixture {
    env: Env,
    ledger: CoverageLedgerClient<'static>,
    sac: Address,
    issuer: Address,
    poster: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(T0);
    env.ledger().set_sequence_number(START_LEDGER);

    let admin = Address::generate(&env);
    let registry_id = env.register(ReporterRegistry, (admin.clone(),));
    let registry = ReporterRegistryClient::new(&env, &registry_id);
    let ledger_id = env.register(CoverageLedger, (admin.clone(), registry_id.clone()));
    let ledger = CoverageLedgerClient::new(&env, &ledger_id);

    let sac_admin = Address::generate(&env);
    let handle = env.register_stellar_asset_contract_v2(sac_admin);
    let sac = handle.address();
    let issuer = handle.issuer().address();

    let poster = Address::generate(&env);
    registry.set_reporter(
        &poster,
        &Role::SupplyPoster,
        &SorobanString::from_str(&env, "indexer"),
    );
    registry.set_reporter(
        &issuer,
        &Role::Auditor,
        &SorobanString::from_str(&env, "issuer"),
    );
    registry.set_ledger(&ledger_id);

    Fixture {
        env,
        ledger,
        sac,
        issuer,
        poster,
    }
}

fn listed() -> Fixture {
    let f = setup();
    f.ledger.list_asset(&f.sac, &None);
    f
}

/// An asset with a fresh supply snapshot and reserve report, ready for reads.
fn covered() -> Fixture {
    let f = listed();
    f.ledger.post_supply(
        &f.poster,
        &f.sac,
        &(100 * UNIT),
        &START_LEDGER,
        &hash(&f.env, 1),
    );
    f.ledger.post_reserve(
        &f.issuer,
        &f.sac,
        &(100 * UNIT),
        &(T0 - 60),
        &hash(&f.env, 2),
        &uri(&f.env),
    );
    f
}

fn benchmark_coverage_bps(iterations: u32) -> Vec<BenchResult> {
    let mut results = Vec::new();
    let mut reserves = 1_i128;
    let supply = 100 * UNIT;
    results.push(measure("coverage_bps/typical", iterations, || {
        reserves = black_box((reserves % supply) + 1);
        black_box(coverage_bps(black_box(reserves), black_box(supply)));
    }));

    let mut reserves = 1_i128;
    results.push(measure("coverage_bps/zero_supply", iterations, || {
        reserves = black_box((reserves % supply) + 1);
        black_box(coverage_bps(black_box(reserves), black_box(0)));
    }));
    results
}

fn benchmark_is_covered(iterations: u32) -> Vec<BenchResult> {
    let f = covered();
    // Warm the storage cache and auth machinery before timing.
    assert!(f
        .ledger
        .is_covered(&f.sac, &10_000, &86_400, &Tier::Transcribed));
    vec![measure("coverage_ledger/is_covered", iterations, || {
        black_box(
            f.ledger
                .is_covered(black_box(&f.sac), &10_000, &86_400, &Tier::Transcribed),
        );
    })]
}

fn benchmark_coverage(iterations: u32) -> Vec<BenchResult> {
    let f = covered();
    assert!(f.ledger.coverage(&f.sac, &Tier::Transcribed).is_some());
    vec![measure("coverage_ledger/coverage", iterations, || {
        black_box(f.ledger.coverage(black_box(&f.sac), &Tier::Transcribed));
    })]
}

fn benchmark_post_supply(iterations: u32) -> Vec<BenchResult> {
    let f = listed();
    // Seed one snapshot so every timed call takes the update path.
    f.ledger.post_supply(
        &f.poster,
        &f.sac,
        &(100 * UNIT),
        &START_LEDGER,
        &hash(&f.env, 1),
    );
    let mut sequence = START_LEDGER;
    vec![measure("coverage_ledger/post_supply", iterations, || {
        sequence += 1;
        f.env.ledger().set_sequence_number(sequence);
        f.ledger.post_supply(
            &f.poster,
            &f.sac,
            &(100 * UNIT),
            &sequence,
            &hash(&f.env, 1),
        );
    })]
}

fn benchmark_post_reserve(iterations: u32) -> Vec<BenchResult> {
    let f = listed();
    f.ledger.post_supply(
        &f.poster,
        &f.sac,
        &(100 * UNIT),
        &START_LEDGER,
        &hash(&f.env, 1),
    );
    let mut as_of = T0 - 2_000_000;
    vec![measure("coverage_ledger/post_reserve", iterations, || {
        as_of += 1;
        f.ledger.post_reserve(
            &f.issuer,
            &f.sac,
            &(100 * UNIT),
            &as_of,
            &hash(&f.env, 2),
            &uri(&f.env),
        );
    })]
}

fn print_table(results: &[BenchResult]) {
    println!(
        "{:<36}{:>12}{:>14}{:>14}",
        "BENCHMARK", "ITERATIONS", "NS/OP", "OPS/SEC"
    );
    println!("{}", "-".repeat(76));
    for row in results {
        println!(
            "{:<36}{:>12}{:>14.1}{:>14.0}",
            row.name,
            row.iterations,
            row.ns_per_op(),
            row.ops_per_sec()
        );
    }
}

fn write_json(path: &str, results: &[BenchResult]) -> std::io::Result<()> {
    let path = std::path::Path::new(path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut out = String::from("{\n  \"benchmarks\": [\n");
    for (index, row) in results.iter().enumerate() {
        let comma = if index + 1 == results.len() { "" } else { "," };
        out.push_str(&format!(
            "    {{\"name\": \"{}\", \"iterations\": {}, \"total_ns\": {}, \
\"ns_per_op\": {:.3}, \"ops_per_sec\": {:.1}}}{}\n",
            row.name,
            row.iterations,
            row.total.as_nanos(),
            row.ns_per_op(),
            row.ops_per_sec(),
            comma
        ));
    }
    out.push_str("  ]\n}\n");
    std::fs::write(path, out)
}

fn main() {
    let mut json_out: Option<String> = None;
    let mut contract_iterations = std::env::var("PLIMSOLL_BENCH_ITERS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(DEFAULT_CONTRACT_ITERATIONS);

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => {
                json_out = args.next();
                if json_out.is_none() {
                    eprintln!("error: --json needs a path");
                    std::process::exit(2);
                }
            }
            "--iterations" => {
                contract_iterations = args
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                if contract_iterations == 0 {
                    eprintln!("error: --iterations needs a positive integer");
                    std::process::exit(2);
                }
            }
            "-h" | "--help" => {
                println!(
                    "usage: coverage-bench [--json <path>] [--iterations <n>]\n\n\
                     Runs the coverage hot-path benchmarks. Contract-path iterations \
                     default to {} (or PLIMSOLL_BENCH_ITERS); the pure bps math uses {}.",
                    DEFAULT_CONTRACT_ITERATIONS, BPS_ITERATIONS
                );
                return;
            }
            other => {
                eprintln!("error: unknown argument '{other}'");
                std::process::exit(2);
            }
        }
    }

    let mut results = Vec::new();
    results.extend(benchmark_coverage_bps(BPS_ITERATIONS));
    results.extend(benchmark_is_covered(contract_iterations));
    results.extend(benchmark_coverage(contract_iterations));
    results.extend(benchmark_post_supply(contract_iterations));
    results.extend(benchmark_post_reserve(contract_iterations));

    print_table(&results);

    if let Some(path) = json_out {
        if let Err(error) = write_json(&path, &results) {
            eprintln!("error: could not write {path}: {error}");
            std::process::exit(1);
        }
        println!("wrote {path}");
    }
}
