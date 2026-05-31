const state = {
  overview: null,
  category: "",
  marketCategory: "",
  marketSearch: "",
  signalResponse: null,
  autoRefreshHandle: null,
  navFloating:
    localStorage.getItem("satearn-nav-floating-v2") === null
      ? true
      : localStorage.getItem("satearn-nav-floating-v2") === "true",
  navCollapsed: localStorage.getItem("satearn-nav-collapsed") === "true",
};

const fmt = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
const pct = new Intl.NumberFormat("en-US", {
  style: "percent",
  maximumFractionDigits: 1,
});
const money = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  maximumFractionDigits: 0,
});

const $ = (selector) => document.querySelector(selector);

function qs(params) {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== "") {
      search.set(key, value);
    }
  }
  return search.toString();
}

async function fetchJson(path, params = {}) {
  const query = qs(params);
  const response = await fetch(query ? `${path}?${query}` : path);
  if (!response.ok) {
    const text = await response.text();
    throw new Error(text || `HTTP ${response.status}`);
  }
  return response.json();
}

function setLoading(selector, text = "Loading") {
  const node = $(selector);
  if (node) node.innerHTML = `<div class="loading">${text}</div>`;
}

function renderError(selector, error) {
  const node = $(selector);
  if (node) node.innerHTML = `<div class="error">${escapeHtml(error.message)}</div>`;
}

function escapeHtml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#039;");
}

function number(value) {
  return fmt.format(value ?? 0);
}

function compact(value) {
  const absolute = Math.abs(value ?? 0);
  if (absolute >= 1_000_000) return `${fmt.format(value / 1_000_000)}M`;
  if (absolute >= 1_000) return `${fmt.format(value / 1_000)}K`;
  return fmt.format(value ?? 0);
}

function edge(value) {
  const sign = value > 0 ? "+" : "";
  return `${sign}${(value ?? 0).toFixed(3)}`;
}

function actionClass(action) {
  return String(action).toLowerCase().replace("_", "-");
}

function shortReason(value, max = 140) {
  const text = String(value || "");
  if (text.length <= max) return text;
  return `${text.slice(0, max - 3)}...`;
}

function metric(label, value, subtext) {
  return `
    <article class="metric-card">
      <p class="eyebrow">${escapeHtml(label)}</p>
      <strong>${escapeHtml(value)}</strong>
      <span>${escapeHtml(subtext)}</span>
    </article>
  `;
}

async function loadOverview() {
  try {
    const overview = await fetchJson("/api/overview");
    state.overview = overview;
    if (state.signalResponse) renderSignalCoverage(state.signalResponse);
    $("#runtime-status").textContent = `${overview.market_count} markets loaded`;
    $("#runtime-paths").textContent = `${overview.data_path} | ${overview.signals_path || "no signals"}`;
    $("#overview-metrics").innerHTML = [
      metric("Markets", compact(overview.market_count), `${compact(overview.valid_quote_count)} valid books`),
      metric("Signals", compact(overview.signal_count), "Combined external signal book"),
      metric("Best edge", overview.top_edge === null ? "n/a" : edge(overview.top_edge), "After buffer and calibration"),
      metric("Resolved", compact(overview.resolved_count), "Markets with known outcome"),
    ].join("");
    renderBars("#category-bars", overview.category_counts);
    renderActionMix(overview.action_counts);
  } catch (error) {
    $("#runtime-status").textContent = "Dashboard error";
    $("#runtime-paths").textContent = error.message;
    renderError("#overview-metrics", error);
  }
}

function renderBars(selector, rows) {
  const node = $(selector);
  if (!rows || rows.length === 0) {
    node.innerHTML = `<div class="empty">No data available.</div>`;
    return;
  }
  const max = Math.max(...rows.map((row) => row.count), 1);
  node.innerHTML = rows
    .map((row) => {
      const width = Math.max(4, (row.count / max) * 100);
      return `
        <div class="bar-row">
          <span class="bar-label">${escapeHtml(row.label)}</span>
          <span class="bar-track"><span class="bar-fill" style="width:${width}%"></span></span>
          <span class="bar-count">${compact(row.count)}</span>
        </div>
      `;
    })
    .join("");
}

function renderActionMix(rows) {
  const node = $("#action-mix");
  if (!rows || rows.length === 0) {
    node.innerHTML = `<div class="empty">No decisions available.</div>`;
    return;
  }
  node.innerHTML = rows
    .map(
      (row) => `
        <div class="action-pill">
          <p class="eyebrow">${escapeHtml(row.action)}</p>
          <strong>${compact(row.count)}</strong>
          <span>markets</span>
        </div>
      `,
    )
    .join("");
}

async function loadDecisions() {
  setLoading("#decision-rows", "Scoring markets");
  try {
    const data = await fetchJson("/api/decisions", {
      top: 80,
      category: $("#decision-category").value,
      min_liquidity: $("#min-liquidity").value,
      min_edge: $("#decision-min-edge").value,
      max_spread: $("#max-spread").value,
      require_valid_quote: $("#valid-quote").checked,
      only_trades: $("#only-trades").checked,
    });
    const rows = data.decisions;
    renderExplainability(rows);
    if (rows.length === 0) {
      $("#decision-rows").innerHTML = `
        <tr>
          <td colspan="10">
            <div class="empty">
              No decisions matched these filters. Lower min edge, set min liquidity to 0, relax max spread,
              or turn off trades-only to inspect live markets.
            </div>
          </td>
        </tr>
      `;
      return;
    }
    $("#decision-rows").innerHTML = rows
      .map(
        (row) => `
          <tr>
            <td>
              <div class="market-title">${escapeHtml(row.title)}</div>
              <span class="subtext">${escapeHtml(row.market_id)} | ${escapeHtml(row.predictor)}</span>
            </td>
            <td>${escapeHtml(row.category)}</td>
            <td><span class="tag ${actionClass(row.action)}">${escapeHtml(row.action)}</span></td>
            <td>${edge(row.selected_edge)}<span class="subtext">Y ${edge(row.yes_edge)} / N ${edge(row.no_edge)}</span></td>
            <td>${pct.format(row.p_yes)}<span class="subtext">conf ${pct.format(row.confidence)}</span></td>
            <td>${row.yes_ask.toFixed(3)}<span class="subtext">NO ${row.no_ask.toFixed(3)}</span></td>
            <td>${money.format(row.liquidity)}</td>
            <td>
              ${row.signal_matches ? `${row.signal_matches} match` : "none"}
              <span class="subtext">${edge(row.signal_delta)} signal delta</span>
            </td>
            <td>
              <span class="risk-badge ${row.risk_approved ? "approved" : "rejected"}">
                ${row.risk_approved ? "approved" : "blocked"}
              </span>
              <span class="subtext">${escapeHtml(shortReason(row.risk_reason, 72))}</span>
            </td>
            <td>
              <details class="why-box">
                <summary>details</summary>
                <p><strong>Strategy:</strong> ${escapeHtml(row.rationale)}</p>
                <p><strong>Rules:</strong> ${escapeHtml(row.rules_summary)}</p>
                ${
                  row.signal_notes.length
                    ? `<p><strong>Signals:</strong> ${escapeHtml(row.signal_notes.join(" | "))}</p>`
                    : `<p><strong>Signals:</strong> no matched signal notes</p>`
                }
              </details>
            </td>
          </tr>
        `,
      )
      .join("");
  } catch (error) {
    renderError("#decision-rows", error);
  }
}

function renderExplainability(rows) {
  const node = $("#explainability-cards");
  if (!node) return;

  const candidates = rows
    .filter((row) => row.action !== "NO_TRADE" || row.signal_matches > 0)
    .slice(0, 4);

  if (candidates.length === 0) {
    node.innerHTML = `<div class="empty">No explainable candidates under the current filters.</div>`;
    return;
  }

  node.innerHTML = candidates
    .map((row) => {
      const isNoTrade = row.action === "NO_TRADE";
      const side = row.action === "BUY_NO" ? "NO" : row.action === "BUY_YES" ? "YES" : "NONE";
      const ask = row.action === "BUY_NO" ? row.no_ask : row.yes_ask;
      const probability = row.action === "BUY_NO" ? row.p_no : row.p_yes;
      return `
        <article class="explain-card">
          <div class="explain-topline">
            <span class="tag ${actionClass(row.action)}">${escapeHtml(row.action)}</span>
            <span class="risk-badge ${row.risk_approved ? "approved" : "rejected"}">${row.risk_approved ? "risk ok" : "risk blocked"}</span>
          </div>
          <strong>${escapeHtml(row.title)}</strong>
          <div class="explain-steps">
            <div><span>Side</span><b>${escapeHtml(side)}</b></div>
            <div><span>${isNoTrade ? "Reference ask" : "Tradable ask"}</span><b>${ask.toFixed(3)}</b></div>
            <div><span>Predicted probability</span><b>${pct.format(probability)}</b></div>
            <div><span>Edge after buffer</span><b>${edge(row.selected_edge)}</b></div>
            <div><span>Signals matched</span><b>${row.signal_matches}</b></div>
            <div><span>Confidence</span><b>${pct.format(row.confidence)}</b></div>
          </div>
          <p>${escapeHtml(shortReason(row.rationale, 260))}</p>
          <small>${escapeHtml(shortReason(row.risk_reason, 150))}</small>
        </article>
      `;
    })
    .join("");
}

async function loadMarkets() {
  setLoading("#market-cards", "Loading market universe");
  try {
    const data = await fetchJson("/api/markets", {
      limit: 60,
      category: $("#market-category").value,
      query: $("#market-search").value,
    });
    const rows = data.markets;
    if (rows.length === 0) {
      $("#market-cards").innerHTML = `<div class="empty">No markets matched the current filters.</div>`;
      return;
    }
    $("#market-cards").innerHTML = rows
      .map(
        (row) => `
          <article class="market-card">
            <strong>${escapeHtml(row.title)}</strong>
            <div class="market-meta">
              <span>${escapeHtml(row.category)}</span>
              <span>${money.format(row.liquidity)} liquidity</span>
              <span>${row.quote_valid ? "valid quote" : "quote warning"}</span>
            </div>
            <div class="price-line">
              <div class="price-box">
                <p class="eyebrow">YES ask</p>
                <strong>${row.yes_ask.toFixed(3)}</strong>
              </div>
              <div class="price-box">
                <p class="eyebrow">NO ask</p>
                <strong>${row.no_ask.toFixed(3)}</strong>
              </div>
            </div>
            <span class="subtext">Ends ${new Date(row.end_time).toLocaleString()}</span>
          </article>
        `,
      )
      .join("");
  } catch (error) {
    renderError("#market-cards", error);
  }
}

async function loadSignals() {
  setLoading("#signal-list", "Loading signals");
  setLoading("#signal-coverage", "Checking signal book");
  try {
    const data = await fetchJson("/api/signals", { limit: 18 });
    state.signalResponse = data;
    renderSignalCoverage(data);
    renderBars("#signal-bars", data.counts);
    if (data.signals.length === 0) {
      $("#signal-list").innerHTML = `
        <div class="empty">
          No external signals loaded. Start the dashboard with <strong>--signals data/demo/signals/combined_latest.json</strong>
          or run <strong>demo-data</strong> first.
        </div>
      `;
      return;
    }
    $("#signal-list").innerHTML = data.signals
      .map(
        (row) => `
          <article class="signal-item">
            <strong>${escapeHtml(row.label)}</strong>
            <div class="signal-meta">
              <span>${escapeHtml(row.source)}</span>
              <span>${escapeHtml(row.category)}</span>
              <span>${escapeHtml(row.key)}</span>
              <span>${edge(row.probability_delta)} magnitude</span>
              <span>${pct.format(row.confidence)} confidence</span>
            </div>
          </article>
        `,
      )
      .join("");
  } catch (error) {
    renderError("#signal-coverage", error);
    renderError("#signal-bars", error);
    renderError("#signal-list", error);
  }
}

function renderSignalCoverage(data) {
  const node = $("#signal-coverage");
  if (!node) return;

  const total = data.total ?? data.signals?.length ?? 0;
  const source = state.overview?.signals_path || "no signal path supplied";
  if (!total) {
    node.innerHTML = `
      <article class="coverage-card warning">
        <strong>No signal book loaded</strong>
        <span>Signal coverage depends on the <code>--signals</code> file passed to <code>serve-ui</code>.</span>
        <span>Current source: ${escapeHtml(source)}</span>
      </article>
    `;
    return;
  }

  const categoryText = data.counts?.length
    ? data.counts.map((row) => `${row.label}: ${compact(row.count)}`).join(" | ")
    : "No category counts returned";

  node.innerHTML = `
    <article class="coverage-card">
      <strong>${compact(total)} external signals loaded</strong>
      <span>${escapeHtml(categoryText)}</span>
      <span>Source: ${escapeHtml(source)}</span>
    </article>
  `;
}

async function loadBacktest() {
  setLoading("#backtest-summary", "Running replay");
  try {
    const data = await fetchJson("/api/backtest", {
      min_edge: $("#bt-min-edge").value,
      min_liquidity: $("#bt-min-liquidity").value,
      max_spread: $("#bt-max-spread").value,
      max_open_positions: 8,
    });
    const s = data.summary;
    const d = data.diagnostics;
    $("#backtest-summary").innerHTML = [
      metric("Final equity", money.format(s.final_equity), `${edge(s.unrealized_pnl)} unrealized PnL`),
      metric("Opened", compact(s.trades_opened), `${compact(s.trades_closed)} closed`),
      metric("Evaluated", compact(s.decisions_evaluated), `${compact(d.trade_candidates)} strategy candidates`),
      metric("Drawdown", pct.format(s.max_drawdown), "Peak-to-trough replay"),
      metric("Exposure", money.format(s.open_exposure), `${compact(s.unique_markets_seen)} markets seen`),
    ].join("");
    renderBacktestDiagnostics(data);
    renderEquityChart(data.checkpoints);
    renderBacktestTrades(data.trades);
    renderEvaluation(data);
  } catch (error) {
    renderError("#backtest-summary", error);
    renderError("#backtest-diagnostics", error);
    $("#equity-chart").innerHTML = "";
    renderError("#evaluation-summary", error);
  }
}

async function loadComparison() {
  setLoading("#strategy-comparison", "Comparing strategies");
  try {
    const data = await fetchJson("/api/compare");
    if (!data.rows.length) {
      $("#strategy-comparison").innerHTML = `<div class="empty">No comparison rows available.</div>`;
      return;
    }

    const bestEquity = Math.max(...data.rows.map((row) => row.final_equity));
    $("#strategy-comparison").innerHTML = data.rows
      .map((row) => {
        const isBest = row.final_equity === bestEquity;
        return `
          <article class="strategy-card ${isBest ? "best" : ""}">
            <div class="strategy-card-head">
              <div>
                <p class="eyebrow">${isBest ? "Best equity" : "Strategy variant"}</p>
                <h4>${escapeHtml(row.name)}</h4>
              </div>
              <span class="strategy-chip">${compact(row.trades_opened)} opened</span>
            </div>
            <p>${escapeHtml(row.description)}</p>
            <div class="strategy-metrics">
              <div>
                <span>Final equity</span>
                <strong>${money.format(row.final_equity)}</strong>
              </div>
              <div>
                <span>Realized PnL</span>
                <strong>${money.format(row.realized_pnl)}</strong>
              </div>
              <div>
                <span>ROI</span>
                <strong>${pct.format(row.roi)}</strong>
              </div>
              <div>
                <span>Brier</span>
                <strong>${row.brier_score.toFixed(4)}</strong>
              </div>
              <div>
                <span>Drawdown</span>
                <strong>${pct.format(row.max_drawdown)}</strong>
              </div>
              <div>
                <span>Risk rejected</span>
                <strong>${compact(row.risk_rejected)}</strong>
              </div>
            </div>
            <div class="strategy-footnote">
              ${compact(row.trades_closed)} closed | ${compact(row.trade_candidates)} candidates | hit ${pct.format(row.hit_rate)}
            </div>
          </article>
        `;
      })
      .join("");
  } catch (error) {
    renderError("#strategy-comparison", error);
  }
}

async function loadStressTest() {
  setLoading("#stress-test", "Running stress scenarios");
  try {
    const data = await fetchJson("/api/stress");
    if (!data.rows.length) {
      $("#stress-test").innerHTML = `<div class="empty">No stress rows available.</div>`;
      return;
    }

    $("#stress-test").innerHTML = data.rows
      .map(
        (row) => `
          <article class="bucket-card stress-card">
            <p class="eyebrow">${escapeHtml(row.name)}</p>
            <strong>${money.format(row.final_equity)}</strong>
            <span>${escapeHtml(row.shock)}</span>
            <span>Equity delta ${money.format(row.equity_delta)} | PnL delta ${money.format(row.pnl_delta)}</span>
            <span>${compact(row.trades_opened)} opened / ${compact(row.trades_closed)} closed | DD ${pct.format(row.max_drawdown)}</span>
          </article>
        `,
      )
      .join("");
  } catch (error) {
    renderError("#stress-test", error);
  }
}

function renderBacktestDiagnostics(data) {
  const node = $("#backtest-diagnostics");
  const s = data.summary;
  const d = data.diagnostics;

  if (s.trades_opened > 0) {
    node.innerHTML = `
      <article class="diagnostic-card good">
        <strong>${compact(s.trades_opened)} trades opened</strong>
        <span>${compact(d.risk_rejected)} candidates were blocked by risk filters.</span>
      </article>
    `;
    return;
  }

  const reasons = d.rejection_reasons || [];
  const reasonHtml = reasons.length
    ? reasons
        .map((row) => `<li><strong>${compact(row.count)}</strong> ${escapeHtml(row.reason)}</li>`)
        .join("")
    : `<li><strong>${compact(d.strategy_no_trade)}</strong> did not clear strategy edge threshold</li>`;

  node.innerHTML = `
    <article class="diagnostic-card warning">
      <p class="eyebrow">Why this chart is flat</p>
      <strong>No trades opened in this replay</strong>
      <span>The engine evaluated ${compact(s.decisions_evaluated)} market snapshots. ${compact(d.trade_candidates)} became strategy candidates, and ${compact(d.risk_rejected)} were blocked by risk.</span>
      <ul>${reasonHtml}</ul>
    </article>
  `;
}

function renderEvaluation(data) {
  const e = data.evaluation;
  $("#evaluation-summary").innerHTML = [
    metric("Brier score", e.brier_score.toFixed(4), "Lower is better"),
    metric("Hit rate", pct.format(e.hit_rate), `${compact(e.closed_trades)} closed trades`),
    metric("Evaluation ROI", pct.format(e.roi), `${money.format(e.realized_pnl)} realized`),
    metric("Avg edge", edge(e.average_edge), `${money.format(e.staked)} evaluated stake`),
    metric("Open", compact(e.open_trades), `${compact(e.invalid_trades)} invalid outcomes`),
  ].join("");

  if (!data.evaluation_categories || data.evaluation_categories.length === 0) {
    $("#evaluation-categories").innerHTML = `<div class="empty">No resolved category performance yet.</div>`;
  } else {
    $("#evaluation-categories").innerHTML = `
      <table>
        <thead>
          <tr>
            <th>Category</th>
            <th>Closed</th>
            <th>Brier</th>
            <th>Hit</th>
            <th>ROI</th>
          </tr>
        </thead>
        <tbody>
          ${data.evaluation_categories
            .map(
              (row) => `
                <tr>
                  <td>${escapeHtml(row.category)}</td>
                  <td>${compact(row.closed_trades)}<span class="subtext">${compact(row.open_trades)} open</span></td>
                  <td>${row.brier_score.toFixed(4)}</td>
                  <td>${pct.format(row.hit_rate)}</td>
                  <td>${pct.format(row.roi)}</td>
                </tr>
              `,
            )
            .join("")}
        </tbody>
      </table>
    `;
  }

  if (!data.edge_buckets || data.edge_buckets.length === 0) {
    $("#edge-buckets").innerHTML = `<div class="empty">No edge buckets yet.</div>`;
    return;
  }

  $("#edge-buckets").innerHTML = data.edge_buckets
    .map(
      (row) => `
        <article class="bucket-card">
          <p class="eyebrow">${escapeHtml(row.bucket)} edge</p>
          <strong>${pct.format(row.roi)}</strong>
          <span>${compact(row.closed_trades)} closed / ${compact(row.open_trades)} open</span>
          <span>Brier ${row.brier_score.toFixed(4)} | hit ${pct.format(row.hit_rate)}</span>
        </article>
      `,
    )
    .join("");
}

function renderEquityChart(points) {
  const svg = $("#equity-chart");
  if (!points || points.length < 2) {
    svg.innerHTML = `<text x="24" y="44" fill="#6f6a5a">Not enough checkpoints to draw equity.</text>`;
    return;
  }
  const width = 900;
  const height = 240;
  const pad = 28;
  const values = points.map((point) => point.equity);
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = Math.max(max - min, 1);
  const coords = values.map((value, index) => {
    const x = pad + (index / (values.length - 1)) * (width - pad * 2);
    const y = height - pad - ((value - min) / span) * (height - pad * 2);
    return [x, y];
  });
  const path = coords.map(([x, y], index) => `${index === 0 ? "M" : "L"} ${x.toFixed(1)} ${y.toFixed(1)}`).join(" ");
  const area = `${path} L ${width - pad} ${height - pad} L ${pad} ${height - pad} Z`;
  svg.innerHTML = `
    <defs>
      <linearGradient id="equityFill" x1="0" y1="0" x2="0" y2="1">
        <stop offset="0%" stop-color="#78f08c" stop-opacity="0.42" />
        <stop offset="100%" stop-color="#78f08c" stop-opacity="0.02" />
      </linearGradient>
    </defs>
    <path d="${area}" fill="url(#equityFill)"></path>
    <path d="${path}" fill="none" stroke="#106b3b" stroke-width="4" stroke-linecap="round"></path>
    <text x="${pad}" y="24" fill="#6f6a5a">Equity ${money.format(min)} - ${money.format(max)}</text>
  `;
}

function renderBacktestTrades(trades) {
  const node = $("#backtest-trades");
  if (!trades || trades.length === 0) {
    node.innerHTML = `<div class="empty">No trades opened in this replay.</div>`;
    return;
  }
  node.innerHTML = trades
    .map(
      (row) => `
        <article class="trade-item">
          <strong>${escapeHtml(row.title)}</strong>
          <div class="signal-meta">
            <span>${escapeHtml(row.category)}</span>
            <span>${escapeHtml(row.side)}</span>
            <span>entry ${row.entry_price.toFixed(3)}</span>
            <span>${money.format(row.stake)} stake</span>
            <span>${edge(row.edge)} edge</span>
            <span>${row.pnl === null ? "open" : `${money.format(row.pnl)} PnL`}</span>
          </div>
        </article>
      `,
    )
    .join("");
}

function bindControls() {
  initSidebarControls();
  $("#refresh-all").addEventListener("click", init);
  $("#refresh-backtest").addEventListener("click", loadBacktest);
  $("#refresh-comparison").addEventListener("click", () => {
    loadComparison();
    loadStressTest();
  });
  ["#decision-category", "#min-liquidity", "#decision-min-edge", "#max-spread", "#valid-quote", "#only-trades"].forEach((selector) => {
    $(selector).addEventListener("change", loadDecisions);
  });
  ["#market-category", "#market-search"].forEach((selector) => {
    $(selector).addEventListener("input", debounce(loadMarkets, 220));
  });
  ["#bt-min-edge", "#bt-min-liquidity", "#bt-max-spread"].forEach((selector) => {
    $(selector).addEventListener("change", loadBacktest);
  });
}

function initSidebarControls() {
  const shell = document.querySelector(".shell");
  const sidebar = document.querySelector(".sidebar");
  const collapseButton = $("#sidebar-collapse");
  const modeButton = $("#sidebar-mode");
  const grip = $("#sidebar-grip");
  if (!shell || !sidebar || !collapseButton || !modeButton || !grip) return;

  const apply = () => {
    shell.classList.toggle("nav-collapsed", state.navCollapsed);
    shell.classList.toggle("nav-floating", state.navFloating);
    collapseButton.textContent = state.navCollapsed ? "Expand" : "Collapse";
    modeButton.textContent = state.navFloating ? "Dock nav" : "Float nav";
    collapseButton.setAttribute("aria-pressed", String(state.navCollapsed));
    modeButton.setAttribute("aria-pressed", String(state.navFloating));
    localStorage.setItem("satearn-nav-collapsed", String(state.navCollapsed));
    localStorage.setItem("satearn-nav-floating-v2", String(state.navFloating));
  };

  const savedLeft = localStorage.getItem("satearn-nav-left");
  const savedTop = localStorage.getItem("satearn-nav-top");
  if (savedLeft) sidebar.style.setProperty("--nav-left", savedLeft);
  if (savedTop) sidebar.style.setProperty("--nav-top", savedTop);

  collapseButton.addEventListener("click", () => {
    state.navCollapsed = !state.navCollapsed;
    apply();
  });

  modeButton.addEventListener("click", () => {
    state.navFloating = !state.navFloating;
    apply();
  });

  grip.addEventListener("pointerdown", (event) => {
    state.navFloating = true;
    apply();
    grip.setPointerCapture(event.pointerId);

    const rect = sidebar.getBoundingClientRect();
    const offsetX = event.clientX - rect.left;
    const offsetY = event.clientY - rect.top;

    const move = (moveEvent) => {
      const doc = document.documentElement;
      const maxLeft = Math.max(12, doc.scrollWidth - sidebar.offsetWidth - 12);
      const maxTop = Math.max(12, doc.scrollHeight - sidebar.offsetHeight - 12);
      const left = Math.min(Math.max(12, moveEvent.pageX - offsetX), maxLeft);
      const top = Math.min(Math.max(12, moveEvent.pageY - offsetY), maxTop);
      const leftValue = `${Math.round(left)}px`;
      const topValue = `${Math.round(top)}px`;
      sidebar.style.setProperty("--nav-left", leftValue);
      sidebar.style.setProperty("--nav-top", topValue);
      localStorage.setItem("satearn-nav-left", leftValue);
      localStorage.setItem("satearn-nav-top", topValue);
    };

    const stop = () => {
      grip.removeEventListener("pointermove", move);
      grip.removeEventListener("pointerup", stop);
      grip.removeEventListener("pointercancel", stop);
    };

    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", stop);
    grip.addEventListener("pointercancel", stop);
  });

  apply();
}

function debounce(fn, delay) {
  let handle;
  return (...args) => {
    clearTimeout(handle);
    handle = setTimeout(() => fn(...args), delay);
  };
}

async function init() {
  await Promise.allSettled([
    loadOverview(),
    loadDecisions(),
    loadMarkets(),
    loadSignals(),
    loadBacktest(),
    loadComparison(),
    loadStressTest(),
  ]);
}

bindControls();
init();

state.autoRefreshHandle = setInterval(() => {
  Promise.allSettled([
    loadOverview(),
    loadDecisions(),
    loadMarkets(),
    loadSignals(),
  ]);
}, 30_000);
