//! Enrich on the `noise` scenario (spec 10.8).

use criterion::{Criterion, criterion_group, criterion_main};
use whosgot_core::config::Config;
use whosgot_core::enrich::{self, Caches, EnrichContext};
use whosgot_core::ledger::Ledger;
use whosgot_core::probe::{Probe, Want};
use whosgot_core::rules::Rules;
use whosgot_core::testing::{FakeClock, FakeProbe};

fn enrich_noise(c: &mut Criterion) {
    let path = format!(
        "{}/../../fixtures/scenarios/noise.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    // A missing or broken fixture fails the bench: a silent return would report nothing.
    let mut probe = FakeProbe::from_scenario(&path)
        .unwrap_or_else(|e| panic!("bench fixture {path} cannot be loaded: {e}"));
    let raw = probe
        .observe(&Want::all())
        .unwrap_or_else(|e| panic!("bench fixture {path} cannot be observed: {e}"));
    let (rules, config) = (Rules::builtin(), Config::default());
    let clock = FakeClock::new(raw.taken_at);
    c.bench_function("enrich_noise", |b| {
        b.iter(|| {
            let mut caches = Caches::default();
            let mut ledger = Ledger::default();
            let mut ctx = EnrichContext {
                config: &config,
                rules: &rules,
                clock: &clock,
                caches: &mut caches,
                ledger: &mut ledger,
                home: None,
            };
            enrich::run(&raw, &mut ctx)
        })
    });
}

criterion_group!(benches, enrich_noise);
criterion_main!(benches);
