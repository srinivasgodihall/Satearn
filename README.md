# Satearn

`satearn` is a Rust-first Polymarket-style event trading scaffold built for general event markets, not a single BTC strategy. It is paper-trading only and keeps execution adapters separate from the core decision engine.

## What V1 implements

- Normalized Polymarket-style market schema with metadata, pricing, liquidity, timing, and settlement fields.
- JSON and CSV ingestion from local sample data.
- Live Polymarket market syncing via the public Gamma and CLOB APIs.
- Live Kalshi market syncing via the public market data API.
- Timestamped JSON snapshot storage for synced markets.
- Resolution syncing for saved snapshots using closed Polymarket Gamma market outcome prices.
- Quote-quality metadata for live CLOB books, including spread and combined bid/ask sanity checks.
- Category-specific feature extraction and calibrated baseline predictors with longshot guardrails.
- Predictor evaluation with Brier score, hit rate, ROI, edge-bucket replay, and category-level calibration views.
- Deterministic capstone demo dataset generation for offline dashboard/backtest demos.
- Markdown capstone report export for grading and review.
- Strategy comparison and risk stress-test modes for evaluator-facing model/risk analysis.
- Optional external signal ingestion for crypto prices, macro series, sports odds, polling CSV feeds, and news/event verification.
- SQLite snapshot storage for local research and auditability.
- Scheduled snapshot collection from the CLI, with optional resolution syncing and SQLite persistence.
- Execution adapter scaffold with safe preview-only order routing.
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
- Multi-snapshot historical backtesting with chronological replay, mark-to-market equity, drawdown, category performance, resolved-position PnL, and predictor evaluation metrics.
- CLI commands for inspection, classification, decision generation, and paper simulation/backtesting.
- Local web dashboard for market inspection, signal coverage, decision telemetry, and backtest visualization.
- Sample JSON and CSV data so the project runs immediately.
- Basic tests.
- GitHub Actions CI for formatting and tests.

## Project structure

```text
Cargo.toml
src/
  main.rs
  lib.rs
  cli.rs
  competition.rs
  dashboard.rs
  demo.rs
  evaluation.rs
  report.rs
  adapters/
    mod.rs
    external.rs
    kalshi.rs
    polymarket.rs
  backtest.rs
  calibration.rs
  execution.rs
  features.rs
  schema.rs
  signals.rs
  ingestion.rs
  snapshots.rs
  store.rs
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
  sample_signals.json
ui/
  index.html
  styles.css
  app.js
tests/
  integration.rs
```

## Architecture

- `ingestion`: reads local market snapshots from JSON or CSV and converts them into the normalized `Market` schema.
- `adapters/polymarket`: fetches live Polymarket market discovery data from Gamma and tradable quotes from the CLOB.
- `adapters/kalshi`: fetches public Kalshi market data and normalizes it into the same internal `Market` schema.
- `adapters/external`: fetches or parses external reference data such as CoinGecko prices, BLS macro series, sportsbook odds, polling CSVs, and news articles into normalized signals.
- `snapshots`: stores and reads timestamped snapshot envelopes while keeping compatibility with plain `Vec<Market>` JSON files.
- `schema`: holds the shared market model, categories, binary sides, and outcomes.
- `signals`: defines normalized external signal snapshots and market-aware signal matching/impact logic.
- `classify`: assigns markets to broad categories using keyword heuristics.
- `rules`: extracts settlement summaries, source types, and review flags from market metadata and rules text.
- `predictors`: defines the `Predictor` trait and registry. Each category-specific predictor implements the same interface.
- `features`: extracts category-specific market features for crypto, politics, sports, macro, and misc markets.
- `calibration`: anchors forecasts to market-implied probabilities, penalizes bad quotes, and caps longshot overconfidence.
- `evaluation`: scores resolved paper trades with Brier score, hit rate, ROI, edge buckets, and category calibration rows.
- `strategy`: turns predicted probabilities into `BUY_YES`, `BUY_NO`, or `NO_TRADE`.
- `portfolio`: enforces shared risk controls, longshot probability/confidence checks, and keeps open and closed position state.
- `paper`: simulates entries, expiry resolution, payouts, and portfolio metrics.
- `backtest`: replays timestamped snapshots in chronological order, marks open positions to market, closes resolved positions, and reports equity/drawdown/category performance plus evaluation metrics.
- `store`: persists snapshot envelopes and normalized market rows into SQLite.
- `execution`: defines a safe execution adapter interface and preview-only implementation.
- `dashboard`: serves a local read-only web UI and JSON APIs over the existing Rust engine.
- `competition`: compares strategy variants and runs stress-test scenarios over the same snapshots.
- `demo`: generates deterministic offline capstone snapshots and signals.
- `report`: exports a markdown capstone report from snapshots, signals, backtests, and evaluation metrics.
- `cli`: provides a runnable operator surface without adding live execution.

This keeps the system modular enough to extend ingestion, storage, services, and execution without mixing those concerns into the core decision logic.

## Run commands

Generate deterministic capstone demo data:

```bash
cargo run -- demo-data
```

Run the capstone dashboard in one command:

```bash
cargo run -- demo
```

Then open:

```text
http://127.0.0.1:8787
```

Generate a markdown capstone report:

```bash
cargo run -- report --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json --out reports/capstone_report.md
```

Compare strategy variants:

```bash
cargo run -- compare-strategies --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json
```

Run risk stress tests:

```bash
cargo run -- stress-test --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json
```

Capstone demo workflow:

```bash
cargo run -- demo-data
cargo run -- backtest --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json --show-trades 20
cargo run -- compare-strategies --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json
cargo run -- stress-test --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json
cargo run -- report --snapshots data/demo/snapshots --signals data/demo/signals/combined_latest.json --out reports/capstone_report.md
cargo run -- demo
```

The demo dataset is synthetic and deterministic. It is designed to prove the full system works offline: multiple snapshots, external signals, opened trades, resolved outcomes, realized PnL, Brier score, ROI, edge buckets, category performance, and dashboard visualization.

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

Sync live Kalshi markets into a separate snapshot directory:

```bash
cargo run -- sync-kalshi --limit 100 --out-dir data/kalshi_snapshots
```

Inspect or decide against the Kalshi snapshot using the same core engine:

```bash
cargo run -- inspect --data data/kalshi_snapshots/latest.json --limit 10
cargo run -- decide --data data/kalshi_snapshots/latest.json --table --top 20 --min-liquidity 10000 --max-spread 0.25 --require-valid-quote
```

If Kalshi returns `0` liquidity for the selected markets, inspect/decide without a liquidity floor first:

```bash
cargo run -- decide --data data/kalshi_snapshots/latest.json --table --top 20 --max-spread 0.25 --require-valid-quote
```

Filter Kalshi syncs by status or series ticker:

```bash
cargo run -- sync-kalshi --status settled --limit 100 --out-dir data/kalshi_snapshots
cargo run -- sync-kalshi --series-ticker KXBTC --limit 50 --out-dir data/kalshi_snapshots
```

Sync and store the snapshot in SQLite:

```bash
cargo run -- sync-markets --limit 100 --out-dir data/snapshots --db data/satearn.sqlite
```

Sync and store Kalshi snapshots in SQLite:

```bash
cargo run -- sync-kalshi --limit 100 --out-dir data/kalshi_snapshots --db data/satearn.sqlite
```

Collect snapshots repeatedly:

```bash
cargo run -- collect-snapshots --out-dir data/snapshots --limit 100 --iterations 12 --interval-seconds 300 --db data/satearn.sqlite
```

Collect snapshots repeatedly and sync resolutions after each iteration:

```bash
cargo run -- collect-snapshots --out-dir data/snapshots --limit 100 --iterations 12 --interval-seconds 300 --db data/satearn.sqlite --sync-resolutions --resolution-limit 500
```

Inspect bundled sample external signals:

```bash
cargo run -- signals --data data/sample_signals.json
```

Sync live crypto signals from CoinGecko:

```bash
cargo run -- sync-signals --source crypto --ids bitcoin,ethereum,solana --out-dir data/signals --db data/satearn.sqlite
```

Sync macro signals from BLS CPI data:

```bash
cargo run -- sync-signals --source macro --ids CUUR0000SA0 --out-dir data/signals --db data/satearn.sqlite
```

Import polling signals from a local or remote CSV:

```bash
cargo run -- sync-signals --source politics --csv data/polls.csv --out-dir data/signals
cargo run -- sync-signals --source politics --url https://example.com/polls.csv --out-dir data/signals
```

Sync sportsbook odds or news signals when API keys are available:

```bash
THE_ODDS_API_KEY=... cargo run -- sync-signals --source sports --sport upcoming --out-dir data/signals
NEWS_API_KEY=... cargo run -- sync-signals --source news --query "federal court merger" --out-dir data/signals
NEWS_API_KEY=... cargo run -- sync-signals --source politics-news --query "2028 Democratic presidential nomination" --out-dir data/signals
NEWS_API_KEY=... cargo run -- sync-signals --source business-news --query "merger acquisition antitrust IPO earnings" --out-dir data/signals
```

You can also keep keys in a local ignored `.env` file:

```text
THE_ODDS_API_KEY=your_odds_api_key
NEWS_API_KEY=your_news_api_key
```

Then run the same commands without exporting variables:

```bash
cargo run -- sync-signals --source sports --sport upcoming --out-dir data/signals
cargo run -- sync-signals --source news --query "federal court merger" --out-dir data/signals
cargo run -- sync-signals --source politics-news --query "2028 Democratic presidential nomination" --out-dir data/signals
cargo run -- sync-signals --source business-news --query "merger acquisition antitrust IPO earnings" --out-dir data/signals
cargo run -- combine-signals --signals data/signals --out data/signals/combined_latest.json
```

Sync resolved outcomes into saved snapshots:

```bash
cargo run -- sync-resolutions --snapshots data/snapshots
```

Preview resolution updates without writing files:

```bash
cargo run -- sync-resolutions --snapshots data/snapshots --dry-run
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

Generate trading decisions with external signals:

```bash
cargo run -- decide --data data/sample_markets.json --signals data/sample_signals.json --table --top 10
```

For live synced sources, prefer the combined file so `latest.json` from one source does not overwrite the previously synced source:

```bash
cargo run -- combine-signals --signals data/signals --out data/signals/combined_latest.json
cargo run -- decide --data data/snapshots/latest.json --signals data/signals/combined_latest.json --table --top 20
```

Generate a compact table of the top live opportunities after quote and liquidity filters:

```bash
cargo run -- decide --data data/snapshots/live_test.json --table --top 10 --min-liquidity 10000 --max-spread 0.25 --require-valid-quote
```

Show only actionable BUY decisions:

```bash
cargo run -- decide --data data/snapshots/live_test.json --only-trades --table
```

Generate decisions for one market:

```bash
cargo run -- decide --data data/sample_markets.json --market-id mkt-macro-001
```

Filter decisions by category:

```bash
cargo run -- decide --data data/snapshots/live_test.json --category sports --table --top 20
```

Preview execution orders without placing live trades:

```bash
cargo run -- execution-preview --data data/snapshots/latest.json --signals data/signals/latest.json --top 10 --min-liquidity 25000 --max-spread 0.10
```

List locally stored snapshots:

```bash
cargo run -- snapshots --dir data/snapshots
cargo run -- snapshots --dir data/kalshi_snapshots
```

Persist existing snapshots into SQLite:

```bash
cargo run -- store-snapshots --snapshots data/snapshots --db data/satearn.sqlite
```

Persist external signals into SQLite:

```bash
cargo run -- store-signals --signals data/signals --db data/satearn.sqlite
```

Combine the latest snapshot from each external signal source into one stable file:

```bash
cargo run -- combine-signals --signals data/signals --out data/signals/combined_latest.json --db data/satearn.sqlite
```

Run a historical backtest over saved snapshots:

```bash
cargo run -- backtest --snapshots data/snapshots
```

Run a historical backtest using an external signal book:

```bash
cargo run -- backtest --snapshots data/snapshots --signals data/signals/combined_latest.json --show-trades 20
```

Backtest only the newest 20 snapshots and show the last 25 opened trades:

```bash
cargo run -- backtest --snapshots data/snapshots --limit 20 --show-trades 25
```

Backtest with stricter live-trading-style quote/liquidity filters:

```bash
cargo run -- backtest --snapshots data/snapshots --min-liquidity 25000 --max-spread 0.10 --max-open-positions 8
```

Run the paper-trading simulation:

```bash
cargo run -- simulate --data data/sample_markets.json
```

Run the paper-trading simulation with external signals:

```bash
cargo run -- simulate --data data/sample_markets.json --signals data/sample_signals.json
```

Use the CSV sample instead:

```bash
cargo run -- simulate --data data/sample_markets.csv
```

Use a synced live snapshot instead of the bundled sample file:

```bash
cargo run -- inspect --data data/snapshots/live_test.json --limit 10
cargo run -- classify --data data/snapshots/live_test.json
cargo run -- decide --data data/snapshots/live_test.json --table --top 10
cargo run -- simulate --data data/snapshots/live_test.json
cargo run -- backtest --snapshots data/snapshots
```

Use a Kalshi snapshot instead:

```bash
cargo run -- sync-kalshi --limit 100 --out-dir data/kalshi_snapshots
cargo run -- inspect --data data/kalshi_snapshots/latest.json --limit 10
cargo run -- decide --data data/kalshi_snapshots/latest.json --table --top 20
cargo run -- simulate --data data/kalshi_snapshots/latest.json
```

Run tests:

```bash
cargo test
```

Serve the local dashboard:

```bash
cargo run -- serve-ui --data data/snapshots/latest.json --signals data/signals/combined_latest.json --snapshots data/snapshots
```

Serve the dashboard with background live market refresh:

```bash
cargo run -- serve-ui --data data/kalshi_snapshots/latest.json --snapshots data/kalshi_snapshots --live-source kalshi --live-limit 100 --live-refresh-seconds 60
cargo run -- serve-ui --data data/snapshots/latest.json --snapshots data/snapshots --live-source polymarket --live-limit 100 --live-refresh-seconds 60
```

Then open:

```text
http://127.0.0.1:8787
```

The dashboard is read-only. It visualizes local snapshots, combined external signals, strategy decisions, market universe data, risk approval/rejection reasons, signal-match notes, backtest telemetry, equity curves, predictor evaluation, and edge-bucket replay; it does not place orders. With `--live-source`, the server periodically writes a fresh `latest.json` snapshot and the browser refreshes the main live panels every 30 seconds.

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
    fn predict_with_signals(
        &self,
        market: &Market,
        rules: &ParsedRuleMetadata,
        signals: Option<&SignalBook>,
    ) -> Prediction;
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
  "markets": [
    {
      "market_id": "123",
      "quote": {
        "source": "clob_book",
        "has_valid_book": true,
        "yes_spread": 0.02,
        "no_spread": 0.03,
        "combined_ask": 1.05,
        "combined_bid": 0.98,
        "warning": null
      }
    }
  ]
}
```

The ingestion layer accepts either:

- a plain `Vec<Market>` JSON file
- a snapshot envelope containing `markets`
- a CSV file with the normalized market columns

That means the existing `inspect`, `classify`, `decide`, and `simulate` commands work against both the original sample files and newly synced Polymarket snapshots.

## Historical backtesting

The `backtest` command replays snapshot JSON files by `fetched_at` time. At each snapshot it:

- classifies every market
- runs the category-specific predictor
- evaluates strategy edge against tradable ask prices
- applies portfolio/risk limits
- opens at most one paper position per market
- marks open positions to market using the current bid for the held side
- closes positions when a later snapshot contains `resolved_outcome`
- reports cash, realized PnL, unrealized PnL, final equity, max drawdown, open exposure, win rate, and category-level performance
- evaluates predictor quality with Brier score, hit rate, average edge, ROI, and edge-bucket performance

This is different from `simulate`: `simulate` evaluates one file as a single point-in-time paper run, while `backtest` replays multiple saved snapshots over time.

Realized PnL requires snapshots with `resolved_outcome`. The `sync-resolutions` command scans saved snapshots, fetches each unresolved market from Gamma by ID, and writes `resolved_outcome` only when the market is closed and its binary `outcomePrices` conservatively indicate a YES or NO winner. Ambiguous legacy responses such as `[0, 0]` are skipped instead of guessed.

Typical historical workflow:

```bash
cargo run -- sync-markets --limit 100 --out-dir data/snapshots
cargo run -- sync-resolutions --snapshots data/snapshots
cargo run -- backtest --snapshots data/snapshots --min-liquidity 25000 --max-spread 0.10 --show-trades 20
```

Evaluation metrics are only meaningful once trades close against real resolved outcomes. Open positions still appear in edge buckets, but Brier score, hit rate, and realized ROI are computed from closed non-invalid outcomes.

## Predictor calibration

The default predictors now use explicit feature extraction and calibration:

- category-specific feature builders identify crypto catalysts, politics election/certification language, sports finals/season language, macro CPI/rates wording, and misc legal/rumor wording
- forecasts are anchored back toward market-implied probabilities instead of freely drifting from text heuristics
- cheap longshots are capped by category so a 1-cent market does not become a large BUY merely because the baseline model shrank extreme odds upward
- the risk engine also requires minimum predicted probability and confidence for longshots, then caps longshot stake size
- invalid quotes, wide spreads, and manual-review rules reduce confidence and pull forecasts back toward the market

This is still not a trained ML model. It is a safer calibrated baseline that makes the current engine less prone to obvious longshot overbetting.

## External signals

External data is normalized into signal snapshots:

```json
{
  "fetched_at": "2026-05-06T10:00:00Z",
  "source": "coingecko_crypto_prices",
  "signal_count": 3,
  "signals": [
    {
      "source": "coingecko",
      "category": "crypto",
      "key": "bitcoin",
      "label": "bitcoin USD spot and 24h momentum",
      "observed_at": "2026-05-06T10:00:00Z",
      "value": 92000.0,
      "unit": "usd",
      "direction": "supports_yes",
      "probability_delta": 0.018,
      "confidence": 0.7,
      "keywords": ["btc", "bitcoin"],
      "metadata": {
        "usd_24h_change_percent": 4.5
      }
    }
  ]
}
```

Predictors use signals only when `--signals` is supplied. The signal book matches by category, exact phrases, token overlap, and source keywords, then down-weights weak matches. It applies market-aware logic for crypto momentum, macro thresholds, sportsbook consensus probabilities, polling CSVs, and news/event verification before adding a capped probability adjustment and final calibration.

Current source support:

- `crypto`: CoinGecko simple price API, no API key required.
- `macro`: BLS public time-series API, default CPI series `CUUR0000SA0`.
- `sports`: The Odds API, requires `THE_ODDS_API_KEY` or `--api-key`.
- `politics`: local or remote polling CSV ingestion via `--csv` or `--url`.
- `politics-news`: NewsAPI political event/news verification, emits `politics` signals.
- `business-news`: NewsAPI business/event verification, emits `misc` signals because the current normalized market categories do not include a dedicated business category.
- `news`: NewsAPI event/news verification, requires `NEWS_API_KEY` or `--api-key`.

Tests do not depend on live network access; external adapters have fixture/parser tests and the bundled `data/sample_signals.json` supports offline runs.

## Storage

SQLite storage is optional and local:

```bash
cargo run -- store-snapshots --snapshots data/snapshots --db data/satearn.sqlite
```

The database currently stores snapshot envelope metadata, raw snapshot JSON, one normalized row per market per snapshot, and raw market JSON for later feature/model replay.

Signal snapshots can also be stored locally:

```bash
cargo run -- store-signals --signals data/signals --db data/satearn.sqlite
```

## Execution

`execution-preview` creates order intents from approved strategy/risk decisions and sends them to a preview adapter. It does not place live orders. Real execution should be implemented as a separate authenticated adapter after database-backed audit logs, risk limits, and kill switches are stable.

## Reasonable next upgrades

- Add trained category-specific models once there is enough stored historical data and resolved outcome labels.
- Add richer entity resolution for sports teams, election candidates, public companies, and macro releases.
- Add real authenticated Polymarket execution adapter with explicit kill switch, order logging, and small-size staged rollout.
- Add relative-value modules for paired market trades, cross-market inconsistency detection, and correlation-aware exposure controls.

## Notes

- `sync-markets` uses `https://gamma-api.polymarket.com/markets/keyset` for market discovery and `https://clob.polymarket.com/books` for top-of-book tradable yes/no quotes.
- CLOB quote normalization chooses the highest valid bid and lowest valid ask for each side, then records quote-quality metadata. Wide, crossed, missing, or economically inconsistent books can be filtered with `--require-valid-quote` and `--max-spread`.
- The live Polymarket API does not expose a perfect one-to-one mapping for every settlement field used by the normalized schema. This implementation maps the documented metadata conservatively:
  - `description` comes from market/event descriptions.
  - `resolution_source` comes from the market or nested event.
  - `rules_text` and `settlement_notes` are derived from the best available documented metadata rather than an explicit dedicated rules endpoint.
- V1 does **not** place live orders.
- V1 does **not** use Anchor.
- If onchain or API execution is added later, it should live in a separate adapter layer rather than the strategy core.
- `sync-kalshi` uses `https://external-api.kalshi.com/trade-api/v2/markets`. Kalshi top-of-book fields are already dollar probabilities like `0.5600`; when a side is missing, the adapter uses binary complement math only when the opposite bid/ask is available and marks incomplete quotes in `quote.warning`.
