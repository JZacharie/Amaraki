use axum::response::Html;

pub async fn model_selector_html_handler() -> Html<&'static str> {
    Html(MODEL_SELECTOR_HTML)
}

pub const MODEL_SELECTOR_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Togusa / Amaraki — Agent Model Selector</title>
  <style>
    :root {
      --bg: #0b1020;
      --surface: #131b31;
      --surface-elevated: #1a2440;
      --border: #2a375c;
      --text: #e6edf7;
      --muted: #94a3b8;
      --accent: #38bdf8;
      --accent-strong: #0ea5e9;
      --success: #22c55e;
      --warning: #f59e0b;
      --danger: #ef4444;
      --radius: 12px;
      --font: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Inter, sans-serif;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      font-family: var(--font);
      background: radial-gradient(circle at top right, #132247 0%, var(--bg) 55%);
      color: var(--text);
      min-height: 100vh;
      line-height: 1.5;
    }
    a { color: var(--accent); text-decoration: none; }
    a:hover { text-decoration: underline; }
    .container {
      max-width: 1120px;
      margin: 0 auto;
      padding: 24px 16px 48px;
    }
    header {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 12px;
      margin-bottom: 24px;
      padding-bottom: 16px;
      border-bottom: 1px solid var(--border);
    }
    header h1 {
      margin: 0;
      font-size: 1.45rem;
      letter-spacing: -0.01em;
    }
    .subtitle {
      margin: 4px 0 0;
      color: var(--muted);
      font-size: 0.92rem;
    }
    .card {
      background: var(--surface);
      border: 1px solid var(--border);
      border-radius: var(--radius);
      padding: 20px;
      margin-bottom: 20px;
      box-shadow: 0 8px 24px rgba(0, 0, 0, 0.25);
    }
    .form-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
      gap: 12px;
      align-items: end;
    }
    label {
      display: block;
      font-size: 0.82rem;
      color: var(--muted);
      margin-bottom: 6px;
      font-weight: 600;
    }
    input[type="text"] {
      width: 100%;
      padding: 10px 12px;
      border-radius: 8px;
      border: 1px solid var(--border);
      background: var(--bg);
      color: var(--text);
      font-size: 0.95rem;
    }
    input[type="text"]:focus,
    button:focus-visible,
    .radio-row:focus-within {
      outline: 2px solid var(--accent);
      outline-offset: 2px;
    }
    button {
      padding: 10px 16px;
      border-radius: 8px;
      border: 1px solid transparent;
      font-weight: 600;
      font-size: 0.92rem;
      cursor: pointer;
      transition: background 0.15s ease, transform 0.08s ease;
    }
    button:disabled {
      opacity: 0.5;
      cursor: not-allowed;
    }
    .btn-primary {
      background: var(--accent-strong);
      color: #fff;
    }
    .btn-primary:hover:not(:disabled) {
      background: #0284c7;
    }
    .btn-secondary {
      background: var(--surface-elevated);
      border-color: var(--border);
      color: var(--text);
    }
    .btn-secondary:hover:not(:disabled) {
      border-color: var(--accent);
    }
    .meta-bar {
      display: flex;
      flex-wrap: wrap;
      gap: 10px;
      margin-bottom: 16px;
      font-size: 0.84rem;
      color: var(--muted);
    }
    .badge {
      display: inline-flex;
      align-items: center;
      padding: 2px 10px;
      border-radius: 999px;
      font-size: 0.78rem;
      font-weight: 600;
      border: 1px solid var(--border);
      background: var(--surface-elevated);
      color: var(--text);
    }
    .badge-low { border-color: rgba(34,197,94,0.45); color: #86efac; }
    .badge-medium { border-color: rgba(245,158,11,0.45); color: #fcd34d; }
    .badge-high { border-color: rgba(239,68,68,0.45); color: #fca5a5; }
    .table-wrap {
      overflow-x: auto;
    }
    table {
      width: 100%;
      border-collapse: collapse;
      min-width: 680px;
    }
    th, td {
      text-align: left;
      padding: 14px 12px;
      border-bottom: 1px solid var(--border);
      vertical-align: middle;
    }
    th {
      color: var(--muted);
      font-size: 0.78rem;
      text-transform: uppercase;
      letter-spacing: 0.05em;
    }
    tr.radio-row {
      cursor: pointer;
      transition: background 0.12s ease;
    }
    tr.radio-row:hover {
      background: rgba(56, 189, 248, 0.06);
    }
    tr.radio-row.selected {
      background: rgba(56, 189, 248, 0.14);
    }
    .model-cell {
      display: flex;
      align-items: flex-start;
      gap: 10px;
    }
    .model-cell input[type="radio"] {
      margin-top: 4px;
      accent-color: var(--accent);
      width: 16px;
      height: 16px;
    }
    .model-name {
      font-weight: 700;
      font-size: 0.96rem;
    }
    .model-desc {
      color: var(--muted);
      font-size: 0.8rem;
      margin-top: 2px;
    }
    .status-box {
      padding: 14px 16px;
      border-radius: 10px;
      margin-top: 16px;
      font-size: 0.9rem;
      border: 1px solid var(--border);
      background: var(--bg);
    }
    .status-error {
      border-color: rgba(239,68,68,0.6);
      background: rgba(127,29,29,0.25);
      color: #fecaca;
    }
    .status-success {
      border-color: rgba(34,197,94,0.6);
      background: rgba(20,83,45,0.25);
      color: #bbf7d0;
    }
    .actions-bar {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 12px;
      margin-top: 18px;
    }
    .empty-state {
      text-align: center;
      padding: 36px 16px;
      color: var(--muted);
    }
    .sr-only {
      position: absolute;
      width: 1px;
      height: 1px;
      padding: 0;
      margin: -1px;
      overflow: hidden;
      clip: rect(0,0,0,0);
      border: 0;
    }
    @media (max-width: 640px) {
      .actions-bar { flex-direction: column; align-items: stretch; }
    }
  </style>
</head>
<body>
  <div class="container">
    <header>
      <div>
        <h1>Agent Model Selector &amp; Cost Table</h1>
        <p class="subtitle">Togusa × Amaraki — Choose the optimal failure-handling agent model with pre-computed cost, time, complexity, and capacity metrics.</p>
      </div>
      <nav aria-label="Primary">
        <a href="/dashboard">← Back to Dashboard</a>
      </nav>
    </header>

    <section class="card" aria-labelledby="issue-form-heading">
      <h2 id="issue-form-heading" class="sr-only">Issue selection</h2>
      <form id="issue-form" class="form-grid">
        <div>
          <label for="issue-id">Issue ID</label>
          <input id="issue-id" name="issue_id" type="text" placeholder="e.g. 92" required aria-required="true" />
        </div>
        <div>
          <label for="issue-repo">Repository (optional)</label>
          <input id="issue-repo" name="repo" type="text" placeholder="JZacharie/Amaraki" />
        </div>
        <div>
          <label for="issue-title">Issue Title (optional)</label>
          <input id="issue-title" name="title" type="text" placeholder="Short issue summary" />
        </div>
        <div>
          <label for="issue-labels">Labels (comma-separated)</label>
          <input id="issue-labels" name="labels" type="text" placeholder="feature, priority/P1" />
        </div>
        <div style="display:flex; gap:8px;">
          <button type="submit" id="load-btn" class="btn-primary">Load Pre-calc</button>
          <button type="button" id="refresh-btn" class="btn-secondary">Recalculate</button>
        </div>
      </form>
    </section>

    <section class="card" aria-labelledby="cost-table-heading" aria-live="polite">
      <div style="display:flex; flex-wrap:wrap; justify-content:space-between; align-items:center; gap:8px; margin-bottom:12px;">
        <h2 id="cost-table-heading" style="margin:0; font-size:1.1rem;">Pre-computed Model Comparison</h2>
        <div id="meta-bar" class="meta-bar"></div>
      </div>

      <div id="loading-state" class="empty-state" hidden>Computing pre-calculated cost metrics…</div>
      <div id="empty-state" class="empty-state">Enter an issue ID above and click <strong>Load Pre-calc</strong> to compare agent models.</div>
      <div id="error-state" class="status-box status-error" role="alert" hidden></div>

      <div id="table-container" hidden>
        <div class="table-wrap" role="radiogroup" aria-label="Select agent model">
          <table>
            <thead>
              <tr>
                <th scope="col">Model</th>
                <th scope="col">Token Cost</th>
                <th scope="col">Estimated Time</th>
                <th scope="col">Complexity</th>
                <th scope="col">Capacity</th>
              </tr>
            </thead>
            <tbody id="models-tbody"></tbody>
          </table>
        </div>

        <div class="actions-bar">
          <div id="selection-summary" style="color:var(--muted); font-size:0.9rem;">No model selected yet.</div>
          <button type="button" id="launch-btn" class="btn-primary" disabled>Confirm &amp; Launch Agent</button>
        </div>
      </div>

      <div id="launch-feedback" class="status-box" role="status" hidden></div>
    </section>

    <section class="card" aria-labelledby="audit-heading">
      <h2 id="audit-heading" style="margin:0 0 12px; font-size:1.05rem;">Audit &amp; Selection Trace</h2>
      <div id="audit-empty" class="subtitle">No audit events loaded for this issue yet.</div>
      <div id="audit-table-wrap" class="table-wrap" hidden>
        <table>
          <thead>
            <tr>
              <th scope="col">Timestamp</th>
              <th scope="col">Event</th>
              <th scope="col">Model</th>
              <th scope="col">Agent</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody id="audit-tbody"></tbody>
        </table>
      </div>
    </section>
  </div>

  <script>
    (function () {
      const state = {
        issueId: '',
        selectedModelId: null,
        models: [],
      };

      const els = {
        form: document.getElementById('issue-form'),
        issueId: document.getElementById('issue-id'),
        repo: document.getElementById('issue-repo'),
        title: document.getElementById('issue-title'),
        labels: document.getElementById('issue-labels'),
        loadBtn: document.getElementById('load-btn'),
        refreshBtn: document.getElementById('refresh-btn'),
        loading: document.getElementById('loading-state'),
        empty: document.getElementById('empty-state'),
        error: document.getElementById('error-state'),
        tableContainer: document.getElementById('table-container'),
        tbody: document.getElementById('models-tbody'),
        metaBar: document.getElementById('meta-bar'),
        summary: document.getElementById('selection-summary'),
        launchBtn: document.getElementById('launch-btn'),
        feedback: document.getElementById('launch-feedback'),
        auditEmpty: document.getElementById('audit-empty'),
        auditWrap: document.getElementById('audit-table-wrap'),
        auditTbody: document.getElementById('audit-tbody'),
      };

      function formatDuration(secs) {
        const m = Math.floor(secs / 60);
        const s = secs % 60;
        return m > 0 ? `${m}m ${s}s` : `${s}s`;
      }

      function complexityClass(level) {
        const v = String(level || '').toLowerCase();
        if (v === 'high') return 'badge badge-high';
        if (v === 'medium') return 'badge badge-medium';
        return 'badge badge-low';
      }

      function clearNode(node) {
        while (node.firstChild) node.removeChild(node.firstChild);
      }

      function setViewState(mode, errorMsg) {
        els.loading.hidden = mode !== 'loading';
        els.empty.hidden = mode !== 'empty';
        els.error.hidden = mode !== 'error';
        els.tableContainer.hidden = mode !== 'ready';
        if (mode === 'error') {
          els.error.textContent = errorMsg || 'Unable to load pre-calculated metrics. Please try again.';
        }
      }

      function updateSelection(modelId) {
        state.selectedModelId = modelId;
        const rows = els.tbody.querySelectorAll('tr.radio-row');
        rows.forEach((row) => {
          const isSelected = row.dataset.modelId === modelId;
          row.classList.toggle('selected', isSelected);
          const input = row.querySelector('input[type="radio"]');
          if (input) input.checked = isSelected;
        });
        const chosen = state.models.find((m) => m.id === modelId);
        if (chosen) {
          els.summary.textContent = `Selected: ${chosen.model} (${chosen.token_cost.toLocaleString()} tokens · ~${formatDuration(chosen.est_time_secs)})`;
          els.launchBtn.disabled = false;
        } else {
          els.summary.textContent = 'No model selected yet.';
          els.launchBtn.disabled = true;
        }
      }

      function renderModels(data) {
        state.models = Array.isArray(data.models) ? data.models : [];
        clearNode(els.metaBar);
        const badges = [
          `Issue #${data.issue_id}`,
          `Complexity: ${data.complexity_level} (${data.complexity_factor}×)`,
          `Source: ${data.source}`,
          `Catalog v${data.catalog_version}`,
        ];
        badges.forEach((txt) => {
          const b = document.createElement('span');
          b.className = 'badge';
          b.textContent = txt;
          els.metaBar.appendChild(b);
        });

        clearNode(els.tbody);
        if (!state.models.length) {
          setViewState('empty');
          return;
        }

        state.models.forEach((m, idx) => {
          const tr = document.createElement('tr');
          tr.className = 'radio-row';
          tr.dataset.modelId = m.id;

          const tdModel = document.createElement('td');
          const cell = document.createElement('div');
          cell.className = 'model-cell';

          const radio = document.createElement('input');
          radio.type = 'radio';
          radio.name = 'agent-model';
          radio.id = `model-${m.id}`;
          radio.value = m.id;
          radio.setAttribute('aria-label', `Select ${m.model}`);
          radio.addEventListener('change', () => updateSelection(m.id));

          const info = document.createElement('div');
          const nameEl = document.createElement('div');
          nameEl.className = 'model-name';
          nameEl.textContent = m.model;
          const descEl = document.createElement('div');
          descEl.className = 'model-desc';
          descEl.textContent = `${m.provider} · ${m.model_id} — ${m.description}`;
          info.appendChild(nameEl);
          info.appendChild(descEl);

          cell.appendChild(radio);
          cell.appendChild(info);
          tdModel.appendChild(cell);

          const tdTokens = document.createElement('td');
          tdTokens.textContent = m.estimated_cost_usd > 0
            ? `${m.token_cost.toLocaleString()} tokens ($${m.estimated_cost_usd.toFixed(3)})`
            : `${m.token_cost.toLocaleString()} tokens (local $0.00)`;

          const tdTime = document.createElement('td');
          tdTime.textContent = formatDuration(m.est_time_secs);

          const tdComp = document.createElement('td');
          const compBadge = document.createElement('span');
          compBadge.className = complexityClass(m.complexity);
          compBadge.textContent = m.complexity;
          tdComp.appendChild(compBadge);

          const tdCap = document.createElement('td');
          tdCap.textContent = m.capacity;

          tr.appendChild(tdModel);
          tr.appendChild(tdTokens);
          tr.appendChild(tdTime);
          tr.appendChild(tdComp);
          tr.appendChild(tdCap);

          tr.addEventListener('click', (ev) => {
            if (ev.target.tagName !== 'INPUT') {
              radio.checked = true;
              radio.focus();
            }
            updateSelection(m.id);
          });

          els.tbody.appendChild(tr);
          if (idx === 0 && !state.selectedModelId) {
            state.selectedModelId = m.id;
          }
        });

        setViewState('ready');
        updateSelection(state.selectedModelId || state.models[0].id);
      }

      async function loadAudit(issueId) {
        try {
          const resp = await fetch(`/api/v1/issue/${encodeURIComponent(issueId)}/precalc/audit`);
          if (!resp.ok) return;
          const data = await resp.json();
          const entries = Array.isArray(data.entries) ? data.entries : [];
          if (!entries.length) {
            els.auditEmpty.hidden = false;
            els.auditWrap.hidden = true;
            return;
          }
          clearNode(els.auditTbody);
          entries.slice().reverse().forEach((e) => {
            const tr = document.createElement('tr');
            [
              new Date(e.timestamp).toLocaleString(),
              e.event,
              e.model_name || e.model_id || '—',
              e.agent || '—',
              e.status || '—',
            ].forEach((val) => {
              const td = document.createElement('td');
              td.textContent = val;
              tr.appendChild(td);
            });
            els.auditTbody.appendChild(tr);
          });
          els.auditEmpty.hidden = true;
          els.auditWrap.hidden = false;
        } catch (_) {
          // Non-fatal audit fetch error
        }
      }

      async function fetchPrecalc(refresh = false) {
        const issueId = els.issueId.value.trim();
        if (!issueId) return;
        state.issueId = issueId;
        els.feedback.hidden = true;
        setViewState('loading');

        try {
          const labels = els.labels.value
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean);

          const url = `/api/v1/issue/${encodeURIComponent(issueId)}/precalc`;
          const resp = refresh
            ? await fetch(url, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                  repo: els.repo.value.trim() || null,
                  title: els.title.value.trim() || null,
                  labels,
                  refresh: true,
                }),
              })
            : await fetch(
                `${url}?${new URLSearchParams({
                  ...(els.repo.value.trim() ? { repo: els.repo.value.trim() } : {}),
                  ...(els.title.value.trim() ? { title: els.title.value.trim() } : {}),
                  ...(labels.length ? { labels: labels.join(',') } : {}),
                })}`
              );

          const data = await resp.json().catch(() => ({}));
          if (!resp.ok) {
            throw new Error(data.message || data.error || `HTTP ${resp.status}`);
          }
          renderModels(data);
          loadAudit(issueId);
        } catch (err) {
          setViewState(
            'error',
            `Fallback: pre-calculation service failed (${err.message}). Verify the issue ID and retry.`
          );
        }
      }

      async function launchAgent() {
        if (!state.issueId || !state.selectedModelId) return;
        els.launchBtn.disabled = true;
        els.feedback.hidden = true;

        try {
          const resp = await fetch(`/api/v1/issue/${encodeURIComponent(state.issueId)}/launch`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
              model: state.selectedModelId,
              repo: els.repo.value.trim() || null,
              title: els.title.value.trim() || null,
            }),
          });
          const data = await resp.json().catch(() => ({}));
          if (!resp.ok || !data.ok) {
            throw new Error(data.message || data.raw?.message || data.raw?.error || `HTTP ${resp.status}`);
          }
          els.feedback.className = 'status-box status-success';
          els.feedback.textContent = `Agent launched successfully with ${data.model} (agent: ${data.agent_selected}, job: ${data.job_id || 'pending'}).`;
          els.feedback.hidden = false;
          loadAudit(state.issueId);
        } catch (err) {
          els.feedback.className = 'status-box status-error';
          els.feedback.textContent = `Launch failed: ${err.message}`;
          els.feedback.hidden = false;
        } finally {
          els.launchBtn.disabled = !state.selectedModelId;
        }
      }

      els.form.addEventListener('submit', (e) => {
        e.preventDefault();
        fetchPrecalc(false);
      });
      els.refreshBtn.addEventListener('click', () => fetchPrecalc(true));
      els.launchBtn.addEventListener('click', launchAgent);

      // Hydrate from URL path (/issues/:id/model-selector) or query string
      const pathMatch = window.location.pathname.match(/^\/issues\/([^/]+)\/model-selector/);
      const params = new URLSearchParams(window.location.search);
      const initialId = (pathMatch && decodeURIComponent(pathMatch[1])) || params.get('issue') || '';
      if (params.get('repo')) els.repo.value = params.get('repo');
      if (params.get('title')) els.title.value = params.get('title');
      if (params.get('labels')) els.labels.value = params.get('labels');
      if (initialId) {
        els.issueId.value = initialId;
        fetchPrecalc(false);
      }
    })();
  </script>
</body>
</html>
"#;
