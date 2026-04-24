# Satearn

`satearn` is a Rust-first Polymarket-style event trading scaffold built for general event markets, not a single BTC strategy. It is paper-trading only and keeps execution adapters separate from the core decision engine.

## What V1 implements

- Normalized Polymarket-style market schema with metadata, pricing, liquidity, timing, and settlement fields.
- JSON and CSV ingestion from local sample data.
- Live Polymarket market syncing via the public Gamma and CLOB APIs.
- Timestamped JSON snapshot storage for synced markets.
- Heuristic market classification into `crypto`, `politics`, `sports`, `macro`, and `misc`.
- Rule and metadata parsing for settlement summaries, source typing, and manual-review flags.
- Pluggable predictor interface with lightweight baseline predictors per category.
- Common strategy engine that computes:
  - `P(YES)`
  - `P(NO)`
  - `YES edge = P(YES) - yes_ask - execution_buffer`
  - `NO edge = P(NO) - no_ask - execution_buffer`
  - `BUY_YES`, `BUY_NO`, or `NO_TRADE`
- Portfolio and risk controls for max position per market, max category exposure, max total open positions, minimum liquidity, and minimum edge.
- Paper-trading simulator with bankroll, position entry, expiry resolution, payout, realized PnL, win rate, and open exposure tracking.
- CLI commands for inspection, classification, decision generation, and paper simulation/backtesting.
- Sample JSON and CSV data so the project runs immediately.
- Basic tests.

## Project structure

```text
Cargo.toml
src/
  main.rs
  lib.rs
  cli.rs
  schema.rs
  ingestion.rs
  classify.rs
  rules.rs
  strategy.rs
  portfolio.rs
  paper.rs
  predictors/
    mod.rs
    baseline.rs
data/
  sample_markets.json
  sample_markets.csv
tests/
  integration.rs
```

## Architecture

- `ingestion`: reads local market snapshots from JSON or CSV and converts them into the normalized `Market` schema.
- `adapters/polymarket`: fetches live Polymarket market discovery data from Gamma and tradable quotes from the CLOB.
- `snapshots`: stores and reads timestamped snapshot envelopes while keeping compatibility with plain `Vec<Market>` JSON files.
- `schema`: holds the shared market model, categories, binary sides, and outcomes.
- `classify`: assigns markets to broad categories using keyword heuristics.
- `rules`: extracts settlement summaries, source types, and review flags from market metadata and rules text.
- `predictors`: defines the `Predictor` trait and registry. Each category-specific predictor implements the same interface.
- `strategy`: turns predicted probabilities into `BUY_YES`, `BUY_NO`, or `NO_TRADE`.
- `portfolio`: enforces shared risk controls and keeps open and closed position state.
- `paper`: simulates entries, expiry resolution, payouts, and portfolio metrics.
- `cli`: provides a runnable operator surface without adding live APIs yet.

This keeps the system modular enough to later add live ingestion, storage, services, and execution without mixing those concerns into the core decision logic.

## Run commands

Sync live Polymarket markets into a snapshot file:

```bash
cargo run -- sync-markets --out data/snapshots/latest.json
```

Sync a bounded live sample for a quick smoke test:

```bash
cargo run -- sync-markets --limit 50 --out data/snapshots/live_test.json
```

Write both a timestamped snapshot and `latest.json` into a directory:

```bash
cargo run -- sync-markets --out-dir data/snapshots
```

Inspect sample markets:

```bash
cargo run -- inspect --data data/sample_markets.json
```

Classify markets:

```bash
cargo run -- classify --data data/sample_markets.json
```

Generate trading decisions:

```bash
cargo run -- decide --data data/sample_markets.json
```

Generate decisions for one market:

```bash
cargo run -- decide --data data/sample_markets.json --market-id mkt-macro-001
```

Run the paper-trading simulation:

```bash
cargo run -- simulate --data data/sample_markets.json
```

Use the CSV sample instead:

```bash
cargo run -- simulate --data data/sample_markets.csv
```

Use a synced live snapshot instead of the bundled sample file:

```bash
cargo run -- inspect --data data/snapshots/live_test.json --limit 10
cargo run -- classify --data data/snapshots/live_test.json
cargo run -- decide --data data/snapshots/live_test.json
cargo run -- simulate --data data/snapshots/live_test.json
```

Run tests:

```bash
cargo test
```

## Adding a new category-specific predictor

1. Add a new predictor implementation under `src/predictors/`.
2. Implement the `Predictor` trait from `src/predictors/mod.rs`.
3. Register it inside `default_registry()` in `src/predictors/baseline.rs` or build a custom registry later.
4. Update `src/classify.rs` if the new category needs distinct routing rules.
5. Keep the predictor focused on its own category. The strategy, risk, and paper layers stay shared.

The predictor contract is intentionally small:

```rust
pub trait Predictor: Send + Sync {
    fn name(&self) -> &'static str;
    fn category(&self) -> MarketCategory;
    fn predict(&self, market: &Market, rules: &ParsedRuleMetadata) -> Prediction;
}
```

That design keeps category models pluggable and prevents the rest of the engine from hard-coding event-specific logic.

## Snapshot format

Synced live snapshots are written as a JSON envelope:

```json
{
  "fetched_at": "2026-04-24T12:00:00Z",
  "source": "polymarket_gamma_clob",
  "market_count": 50,
  "markets": [ ... ]
}
```

The ingestion layer accepts either:

- a plain `Vec<Market>` JSON file
- a snapshot envelope containing `markets`
- a CSV file with the normalized market columns

That means the existing `inspect`, `classify`, `decide`, and `simulate` commands work against both the original sample files and newly synced Polymarket snapshots.

## Reasonable next upgrades

- Store market history, fills, and portfolio state with `sqlx` and Postgres.
- Expose decisions and portfolio state with `axum`.
- Add richer event-specific predictors for crypto thresholds, politics calendars, sports odds, and macro release setups.
- Add a separate execution adapter layer for live order routing later.
- Add relative-value modules for paired market trades, cross-market inconsistency detection, and correlation-aware exposure controls.
- Add mark-to-market and multi-snapshot backtesting instead of single-snapshot expiry simulation.

## Notes

- `sync-markets` uses `https://gamma-api.polymarket.com/markets/keyset` for market discovery and `https://clob.polymarket.com/books` for top-of-book tradable yes/no quotes.
- The live Polymarket API does not expose a perfect one-to-one mapping for every settlement field used by the normalized schema. This implementation maps the documented metadata conservatively:
  - `description` comes from market/event descriptions.
  - `resolution_source` comes from the market or nested event.
  - `rules_text` and `settlement_notes` are derived from the best available documented metadata rather than an explicit dedicated rules endpoint.
- V1 does **not** place live orders.
- V1 does **not** use Anchor.
- If onchain or API execution is added later, it should live in a separate adapter layer rather than the strategy core.
