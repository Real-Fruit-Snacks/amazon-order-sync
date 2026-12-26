'use strict';
// ---------------------------------------------------------------------------
// State and helpers. All order data is scraped from web pages, so every value
// is inserted via textContent (never innerHTML) and URLs are validated before
// being used as href/src.
// ---------------------------------------------------------------------------

const state = {
  data: null,
  query: '',
  tab: 'overview',
  collapsed: new Set(),
  selected: new Set(),   // order and product keys selected for review; cleared on refresh
  // v1.8.7 (§25.2): Needs Review pagination — how many matching items are
  // rendered. Reset to REVIEW_BATCH on every full render (tab open, search,
  // load); LOAD MORE raises it and appends nodes in place.
  reviewLimit: 50,
  bannerDismissed: false, // v1.4.0: stale-sync banner, per-session dismissal
  guidanceDismissed: false, // v1.8.8 (§26.3): SYNC guidance box, per-session dismissal
  // v1.8.8 (§26.2): Needs Review — reveal beyond-cutoff ("older") items.
  // Default OFF; reset by every load(), never persisted.
  showOlder: false,
  toneChoice: { bulk: null, cards: {} }, // v1.4.0: explicit tone picks stick for the session
  // v1.7.2 (§20.6): unsaved Review Studio edits keyed by asin
  // ({title, text, rating}); override server data on EVERY render, cleared
  // for an asin only on successful save/regenerate/mark-posted for it.
  edits: Object.create(null),
  bulkBusy: false,
  syncNowBusy: false, // v1.5.0: a /api/sync-now request is in flight
  reviewCheckBusy: false, // v1.7.0: a /api/review-check-now request is in flight
  // v1.7.0 (§18.6): SYNC tab form state — survives re-renders for the
  // session; initialized from headless.lastOptions when first available.
  syncForm: null,
  syncFormInit: false,
  // v1.7.0 (§18.6): LIVE LOG buffer + poller (runs only on the SYNC tab).
  logLines: [],      // [{i,t,text}], capped
  logCursor: null,   // /api/logs ?after= cursor (null → last 100 first)
  logPaused: false,  // PAUSE toggle (fetching pauses; cursor resumes cleanly)
  logPinned: true,   // auto-scroll to bottom unless the user scrolled up
  logTimer: null,
  // v1.7.2 (§20.6): log-poller generation counter — bumped on every
  // start/stop; a tick only reschedules while its captured generation still
  // matches, so exactly one chain is ever alive.
  logPollGen: 0,
  logPollBusy: false // a fetch is in flight — a new chain defers instead of overlapping
};

// v1.5.0: headless auto-sync meta from /api/orders (absent on older servers).
function confirmDestructive(title, copy, confirmLabel) {
  const dlg = document.getElementById('confirmDialog');
  if (!dlg || typeof dlg.showModal !== 'function' || dlg.open) {
    showError('The confirmation window is unavailable. No changes were made.');
    return Promise.resolve(false);
  }
  document.getElementById('confirmDialogTitle').textContent = title;
  document.getElementById('confirmDialogCopy').textContent = copy;
  document.getElementById('confirmDialogOk').textContent = confirmLabel;
  dlg.returnValue = '';
  return new Promise((resolve) => {
    dlg.addEventListener('close', () => {
      const choice = dlg.returnValue;
      dlg.returnValue = '';
      resolve(choice === 'ok');
    }, { once: true });
    dlg.showModal();
    const cancelBtn = document.getElementById('confirmDialogCancel');
    if (cancelBtn) cancelBtn.focus();
  });
}

function headlessMeta() {
  const h = state.data && state.data.headless;
  return (h && typeof h === 'object') ? h : null;
}

// lastRunAt may be an ISO string or epoch ms; returns ms or null.
function headlessLastRunMs(h) {
  if (!h || !h.lastRunAt) return null;
  const t = (typeof h.lastRunAt === 'number') ? h.lastRunAt : Date.parse(h.lastRunAt);
  return isNaN(t) ? null : t;
}

// v1.5.0: SYNC NOW — fire-and-wait trigger; the server responds when the
// headless run FINISHES, so the button stays busy (possibly for minutes).
// v1.7.0 (§18.1/§18.6): optional run-options body. The Overview button calls
// this with no argument (no body — server-side defaults), the SYNC tab's
// START SYNC passes the gathered form.
async function syncNow(options) {
  if (state.syncNowBusy) return;
  state.syncNowBusy = true;
  renderAll();
  try {
    const init = { method: 'POST' };
    if (options) {
      init.headers = { 'Content-Type': 'application/json' };
      init.body = JSON.stringify(options);
    }
    const res = await fetch('/api/sync-now', init);
    if (res.status === 409) {
      // v1.9.0 (§27.2): show the server's error verbatim — a 409 can be a
      // login block (§22.2), a setup-browser collision, or a real running
      // sync; none may masquerade as a generic "already running". Generic
      // fallback only when the body carries no error string.
      let err409 = '';
      try { const b = await res.json(); err409 = (b && typeof b.error === 'string') ? b.error : ''; } catch (e) {}
      showNotice(err409 || 'Sync already running');
    } else if (!res.ok) {
      showNotice('Sync failed (HTTP ' + res.status + ')');
    } else {
      const r = await res.json();
      const result = r && r.result ? r.result : {};
      if (result.lastResult === 'ok') {
        showNotice('Synced ' + (Number(result.ordersSynced) || 0) + ' orders');
      } else if (result.lastResult === 'cancelled') {
        // v1.6.1 (§17.3): cancelled runs resolve amber, not red.
        showNotice('Sync cancelled');
      } else {
        showNotice('Sync failed: ' + (result.lastError || 'unknown error'));
      }
    }
  } catch (e) {
    // v1.9.0 (§27.2): reset the busy flag in BOTH catch and finally — an
    // aborted/failed in-flight request can never wedge the button.
    state.syncNowBusy = false;
    showNotice('Sync failed (' + e.message + ')');
  } finally {
    state.syncNowBusy = false;
    await load(); // refresh headless meta + orders after the run
  }
}

// v1.5.0: SETUP LOGIN — opens a visible browser window on Amazon so the user
// can capture a session into the headless profile.
async function setupLogin() {
  try {
    const res = await fetch('/api/headless-setup', { method: 'POST' });
    if (res.status === 409) {
      showNotice('No browser found — install chromium first.');
    } else if (!res.ok) {
      showNotice('Could not open browser (HTTP ' + res.status + ')');
    } else {
      showNotice('Browser opened — log into Amazon, then close the window');
      // v1.8.2 (§22.2): the server cleared the login-block gate on the 200 —
      // reload state so the locked buttons unlock.
      await load();
    }
  } catch (e) {
    showNotice('Could not open browser (' + e.message + ')');
  }
}

// v1.7.0 (§18.6): REVIEW CHECK NOW — existing §16.7 endpoint; the response
// resolves when the run finishes (like sync-now).
async function reviewCheckNow() {
  if (state.reviewCheckBusy) return;
  const fromButton = document.activeElement?.id === 'reviewCheckBtn';
  state.reviewCheckBusy = true;
  renderAll();
  try {
    const res = await fetch('/api/review-check-now', { method: 'POST' });
    if (res.status === 409) {
      // v1.9.0 (§27.2): server error verbatim (same honest-409 rule as
      // sync-now); generic "already running" only when the body has none.
      let err409 = '';
      try { const b = await res.json(); err409 = (b && typeof b.error === 'string') ? b.error : ''; } catch (e) {}
      showNotice(err409 || 'Review check already running'); // v1.7.2 (§20.6): fallback was "Sync already running"
    } else if (!res.ok) {
      showNotice('Review check failed (HTTP ' + res.status + ')');
    } else {
      const r = await res.json();
      const result = r && r.result ? r.result : {};
      if (result.lastResult === 'ok') {
        showNotice('Review check done (' + (Number(result.ordersSynced) || 0) + ' checked)');
      } else if (result.lastResult === 'cancelled') {
        showNotice('Review check cancelled');
      } else {
        showNotice('Review check failed: ' + (result.lastError || 'unknown error'));
      }
    }
  } catch (e) {
    // v1.9.0 (§27.2): busy flag resets in BOTH catch and finally.
    state.reviewCheckBusy = false;
    showNotice('Review check failed (' + e.message + ')');
  } finally {
    state.reviewCheckBusy = false;
    // Both renders replace the button. Restore the keyboard position unless
    // the user moved away. A failed refresh must also clear the busy label.
    const restore = fromButton && state.tab === 'sync' && document.activeElement === document.body;
    const refreshed = await load();
    if (!refreshed && state.tab === 'sync') renderAll();
    if (restore && state.tab === 'sync' && document.activeElement === document.body) {
      document.querySelector(refreshed ? '#reviewCheckBtn' : '#error button')?.focus();
    }
  }
}

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined && text !== null) e.textContent = text;
  return e;
}

function icon(id, edge = 18) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('class', 'rfs-icon');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('width', edge);
  svg.setAttribute('height', edge);
  const use = document.createElementNS(ns, 'use');
  use.setAttribute('href', '/ui/rfs-icons.svg#rfs-i-' + id);
  svg.appendChild(use);
  return svg;
}

function heading(root, title, sub) {
  const block = el('div', 'section-heading');
  block.appendChild(el('h1', null, title));
  if (sub) block.appendChild(el('p', null, sub));
  root.appendChild(block);
  return block;
}

// Totals can be localized. Only combine amounts sharing a currency label.
function money(raw) {
  const value = String(raw || '').trim().replace(/[\s\u00a0\u202f]/g, '');
  const match = value.match(/^([^\d]*?)(-?[\d.,']+)([^\d]*)$/);
  if (!match) return null;
  const symbol = (match[1] + match[3]).replace(/-/g, '');
  const digits = match[2].replace(/'/g, '');
  if (!/\d/.test(digits)) return null;
  const mark = /[.,]\d{1,2}$/.exec(digits);
  const amount = mark
    ? Number(digits.slice(0, mark.index).replace(/[.,]/g, '') + '.' + digits.slice(mark.index + 1))
    : Number(digits.replace(/[.,]/g, ''));
  if (!Number.isFinite(amount)) return null;
  return { symbol, amount: match[1].includes('-') ? -amount : amount };
}

function formatCurrency(n, symbol = '$') {
  const precision = /^(¥|￥|JPY)$/.test(symbol) ? 0 : 2;
  const prefix = symbol + (/[A-Za-z]$/.test(symbol) ? ' ' : '');
  return prefix + n.toLocaleString('en-US', { minimumFractionDigits: precision, maximumFractionDigits: precision });
}

function summarize(orders) {
  const totals = new Map();
  for (const order of orders) {
    const part = money(order.total);
    if (part) totals.set(part.symbol, (totals.get(part.symbol) || 0) + part.amount);
  }
  return totals;
}

function totalText(totals) {
  return Array.from(totals, ([currency, n]) => formatCurrency(n, currency)).join(' · ') || '—';
}

function parseOrderDate(str) {
  const value = String(str || '').replace(/^Ordered on /, '');
  const d = new Date(/^\d{4}-\d{2}-\d{2}$/.test(value) ? value + 'T00:00:00' : value);
  return isNaN(d.getTime()) ? null : d;
}

function relTime(ms) {
  const s = Math.max(0, (Date.now() - ms) / 1000);
  if (s < 60) return 'just now';
  const m = Math.floor(s / 60);
  if (m < 60) return m + 'm ago';
  const h = Math.floor(m / 60);
  if (h < 24) return h + 'h ago';
  const d = Math.floor(h / 24);
  if (d < 30) return d + 'd ago';
  const mo = Math.floor(d / 30);
  if (mo < 12) return mo + 'mo ago';
  return Math.floor(mo / 12) + 'y ago';
}

function safeUrl(u) {
  try {
    const x = new URL(String(u));
    return (x.protocol === 'https:' || x.protocol === 'http:') ? String(u) : null;
  } catch {
    return null;
  }
}

function statusPillClass(status) {
  const s = String(status || '').toLowerCase();
  if (s.includes('delivered')) return 'green';
  if (s.includes('cancel') || s.includes('return')) return 'red';
  if (s.includes('ship') || s.includes('arriv') || s.includes('out for')) return 'amber';
  return 'grey';
}

function itemBadge(item) {
  if (item.posted) return { cls: 'posted', label: 'Posted' };
  if (item.hasDraft) return { cls: 'draft', label: 'Draft ready' };
  return { cls: 'todo', label: 'Needs review' };
}

// Express purchase age without implying there is a deadline. Omit it when
// the order date is missing/unparseable or the item is fresh/posted.
function purchaseAge(item, order) {
  if (!item || item.posted) return null;
  const d = parseOrderDate(order && order.date);
  if (!d) return null;
  const days = Math.floor((Date.now() - d.getTime()) / 86400000);
  if (days <= 30) return null;
  return el('span', 'badge age', days + ' days ago');
}

// v1.3.0: tone presets (session state only, default balanced).
const TONES = [['balanced', 'Balanced'], ['concise', 'Concise'],
  ['enthusiastic', 'Enthusiastic'], ['critical', 'Critical']];

function toneLabel(v) {
  for (const [key, label] of TONES) if (key === v) return label;
  return v;
}

// v1.4.0: posted reviews with helpfulVotes > 0, plus best tone/rating by
// mean votes per bucket (ties broken by larger sample). Buckets need >=1
// review each by construction. '' tone counts as balanced.
function voteStats() {
  const list = [];
  if (state.data) {
    for (const o of state.data.orders) {
      for (const it of o.items) {
        const v = Number(it.helpfulVotes) || 0;
        if (it.posted && v > 0) list.push({ order: o, item: it, votes: v });
      }
    }
  }
  const bestOf = (keyFn) => {
    const m = new Map();
    for (const { item, votes } of list) {
      const k = keyFn(item);
      if (!k) continue;
      const e = m.get(k) || { sum: 0, n: 0 };
      e.sum += votes;
      e.n++;
      m.set(k, e);
    }
    let best = null;
    for (const [k, e] of m) {
      const avg = e.sum / e.n;
      if (!best || avg > best.avg || (avg === best.avg && e.n > best.n)) {
        best = { key: k, avg, n: e.n };
      }
    }
    return best;
  };
  return {
    list,
    bestTone: bestOf(it => it.tone || 'balanced'),
    bestRating: bestOf(it => clampRating(it.rating))
  };
}

// v1.4.0 smart default: best-performing tone when >=3 voted reviews exist.
function defaultTone() {
  const stats = voteStats();
  if (stats.list.length >= 3 && stats.bestTone) return stats.bestTone.key;
  return 'balanced';
}

// context: {kind:'bulk'} or {kind:'card', key} — an explicit user change is
// remembered for the session and wins over the smart default on re-render.
function makeToneSelect(context) {
  const s = el('select', 'tone-select');
  s.setAttribute('aria-label', 'Review tone');
  for (const [v, label] of TONES) {
    const o = el('option', null, label);
    o.value = v;
    s.appendChild(o);
  }
  let initial = state.data ? defaultTone() : 'balanced';
  if (context) {
    const saved = context.kind === 'bulk'
      ? state.toneChoice.bulk
      : state.toneChoice.cards[context.key];
    if (saved) initial = saved;
    s.addEventListener('change', () => {
      if (context.kind === 'bulk') state.toneChoice.bulk = s.value;
      else state.toneChoice.cards[context.key] = s.value;
    });
  }
  s.value = initial;
  return s;
}

// A product can appear in several orders. Pin every draft and mutation to
// its source note. Never let a later purchase steal an earlier review.
function reviewKey(order, item) {
  return JSON.stringify({ orderId: order.orderId || '', asin: item.asin });
}

function findReview(key) {
  const { orderId, asin } = JSON.parse(key);
  return state.data.orders.find(o => o.orderId === orderId)?.items.find(it => it.asin === asin);
}

function blankThumb() {
  const box = el('span', 'thumb-blank');
  box.setAttribute('aria-hidden', 'true');
  box.appendChild(icon('package', 26));
  return box;
}

function makeThumb(item, cls) {
  if (item.image) {
    const img = el('img', 'thumb' + (cls ? ' ' + cls : ''));
    img.src = '/' + encodeURI(item.image).replace(/#/g, '%23').replace(/\?/g, '%3F');
    img.alt = '';
    img.loading = 'lazy';
    img.addEventListener('error', () => {
      const blank = blankThumb();
      img.replaceWith(blank);
    });
    return img;
  }
  return blankThumb();
}

function showError(message) {
  const box = document.getElementById('error');
  box.textContent = message;
  box.hidden = false;
  box.scrollIntoView({ block: 'nearest' });
}

function hideError() {
  document.getElementById('error').hidden = true;
}

// v1.3.0: dismissible summary notice (bulk-action + import results).
function showNotice(message) {
  const box = document.getElementById('notice');
  box.textContent = '';
  box.appendChild(el('span', null, message));
  const dismiss = el('button', 'linkbtn dismiss', 'Dismiss');
  dismiss.type = 'button';
  dismiss.addEventListener('click', () => { box.hidden = true; box.textContent = ''; });
  box.appendChild(dismiss);
  box.hidden = false;
  box.scrollIntoView({ block: 'nearest' });
}

// ---------------------------------------------------------------------------
// Data loading
// ---------------------------------------------------------------------------

async function load() {
  const loading = document.getElementById('loading');
  if (!state.data) loading.hidden = false;
  try {
    const res = await fetch('/api/orders');
    if (!res.ok) throw new Error('HTTP ' + res.status);
    state.data = await res.json();
    state.selected.clear();
    state.showOlder = false;
    hideError();
    renderAll();
    return true;
  } catch (e) {
    showError('Could not read the notes. Start Amazon Order Sync on this computer and try again.');
    const retry = el('button', 'btn', 'Try again');
    retry.addEventListener('click', () => { retry.disabled = true; load(); });
    document.getElementById('error').appendChild(retry);
    return false;
  } finally {
    loading.hidden = true;
  }
}

// Raw variant (no refresh) so bulk actions can loop and refresh once.
async function markPostedRaw(key, posted) {
  const res = await fetch('/api/mark-posted', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ ...JSON.parse(key), posted })
  });
  if (!res.ok) throw new Error('HTTP ' + res.status);
}

async function markPosted(key, posted) {
  try {
    await markPostedRaw(key, posted);
    delete state.edits[key];
    await load();
  } catch (e) {
    showError('Could not update the note. Check the connection to the app and try again.');
  }
}

// v1.8.0 (§21.1): dismiss a confirmed missing-review flag, then reload so
// the badge/notice clear. 404 (unknown ASIN) surfaces as an error too.
async function dismissMissing(asin) {
  try {
    const res = await fetch('/api/dismiss-missing', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ asin })
    });
    if (!res.ok) throw new Error('HTTP ' + res.status);
    await load();
  } catch (e) {
    showError('Failed to dismiss the missing-review flag (' + e.message + '). ' +
      'Check that Amazon Order Sync is running and try again.');
  }
}

// v1.8.0 (§21.1): red REVIEW MISSING badge carrying a small dismiss (×)
// control. All text via textContent; the click never bubbles to card/row
// handlers.
function missingBadge(item) {
  const b = el('span', 'badge missing', 'Review missing');
  if (item.asin) {
    const x = el('button', 'dismiss-x', '×');
    x.type = 'button';
    x.title = 'Dismiss — stop flagging this review as missing';
    x.setAttribute('aria-label', 'Dismiss missing-review flag for ' + item.asin);
    x.addEventListener('click', (e) => {
      e.stopPropagation();
      dismissMissing(item.asin);
    });
    b.appendChild(x);
  }
  return b;
}

// Review Studio: persist an edited draft. Throws on non-2xx.
async function saveReview(key, title, text, rating) {
  const res = await fetch('/api/save-review', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ ...JSON.parse(key), title, text, rating })
  });
  if (!res.ok) throw new Error('HTTP ' + res.status);
  return res.json();
}

// Review Studio: regenerate a draft via Gemini at the chosen rating and
// (v1.3.0) tone. `tone` is only sent when non-default so older servers
// (which 400 on unknown fields' values) keep working. Throws on non-2xx.
async function regenerateReview(key, rating, tone) {
  const body = { ...JSON.parse(key), rating };
  if (tone && tone !== 'balanced') body.tone = tone;
  const res = await fetch('/api/regenerate-review', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  });
  if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || 'HTTP ' + res.status);
  return res.json();
}

function clampRating(value) {
  const n = parseInt(value, 10);
  if (isNaN(n)) return null;
  return Math.min(5, Math.max(1, n));
}

// Auto-grow a textarea to fit its content (no scrollbar while typing).
function autoGrow(ta) {
  ta.style.height = 'auto';
  ta.style.height = ta.scrollHeight + 'px';
}

function enableCopy(btn, readText) {
  const label = btn.textContent;
  let attempt = 0, timer;
  btn.setAttribute('aria-live', 'polite');
  btn.addEventListener('click', async () => {
    const current = ++attempt;
    clearTimeout(timer);
    let copied = false;
    try {
      const text = readText();
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
        copied = true;
      } else {
        const ta = el('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        try {
          ta.select();
          copied = document.execCommand('copy');
        } finally {
          ta.remove();
          btn.focus({ preventScroll: true });
        }
      }
    } catch { /* Permission denied or clipboard unavailable. */ }
    if (current !== attempt) return;
    btn.textContent = copied ? 'Copied' : 'Copy failed';
    timer = setTimeout(() => { btn.textContent = label; }, 1500);
  });
}

// v1.6.1 (§17.3): STOP SYNC — abort the active headless run (either mode).
// Shared by the Overview export-bar button and the SYNC tab controls (§18.6).
// v1.9.0 (§27.2): ALWAYS POSTs and then reloads — even when only the local
// busy flag says "running" — so it doubles as the stuck-state recovery:
// the server force-clears a stuck run flag (200 {recovered:true}) and a
// successful stop also drops any stale local busy flags.
async function stopSync() {
  try {
    const res = await fetch('/api/sync-stop', { method: 'POST' });
    if (res.status === 409) {
      // v1.9.0 (§27.2): server error verbatim when present.
      let err409 = '';
      try { const b = await res.json(); err409 = (b && typeof b.error === 'string') ? b.error : ''; } catch (e) {}
      showNotice(err409 || 'No run in progress');
    } else if (!res.ok) {
      showNotice('Could not stop sync (HTTP ' + res.status + ')');
    } else {
      let body = null;
      try { body = await res.json(); } catch (e) {}
      // The server says nothing is running now — any local busy flag still
      // claiming a run is stale; drop it so the buttons unwedge at once.
      state.syncNowBusy = false;
      state.reviewCheckBusy = false;
      showNotice(body && body.recovered ? 'Recovered a stuck sync flag' : 'Sync stopped');
    }
  } catch (e) {
    showNotice('Could not stop sync (' + e.message + ')');
  } finally {
    await load(); // refresh headless meta + button state
  }
}

// ---------------------------------------------------------------------------
// Overview tab
// ---------------------------------------------------------------------------

function renderOverview(root) {
  const orders = state.data.orders;
  const allItems = [];
  for (const o of orders) for (const it of o.items) allItems.push(it);

  const totalOrders = orders.length;
  const totals = summarize(orders);
  // v1.8.8 (§26.2): "items pending review" counts only within-cutoff items.
  const pending = allItems.filter(i => !i.posted && !i.beyondCutoff).length;
  const draftsReady = allItems.filter(i => !i.posted && i.hasDraft).length;
  const postedCount = allItems.filter(i => i.posted).length;

  // Export strip: plain links; the server sets Content-Disposition so the
  // browser downloads the files directly.
  const exportBar = el('div', 'export-bar');
  exportBar.setAttribute('role', 'group');
  exportBar.setAttribute('aria-label', 'Order files');
  const csvLink = el('a', 'quiet-link', 'CSV');
  csvLink.setAttribute('aria-label', 'Export orders as CSV');
  csvLink.prepend(icon('download'));
  csvLink.href = '/api/export.csv';
  exportBar.appendChild(csvLink);
  const jsonLink = el('a', 'quiet-link', 'JSON');
  jsonLink.setAttribute('aria-label', 'Export orders as JSON');
  jsonLink.prepend(icon('download'));
  jsonLink.href = '/api/export.json';
  exportBar.appendChild(jsonLink);

  // v1.3.0: backfill import — hidden multi-file CSV picker, JSON POST,
  // dismissible result notice, then refresh.
  const importBtn = el('button', 'quiet-link', 'Import CSV');
  importBtn.prepend(icon('upload'));
  importBtn.type = 'button';
  const fileInput = el('input');
  fileInput.type = 'file';
  fileInput.multiple = true;
  fileInput.accept = '.csv';
  fileInput.hidden = true;
  importBtn.addEventListener('click', () => fileInput.click());
  fileInput.addEventListener('change', async () => {
    const files = Array.from(fileInput.files || []);
    if (!files.length) return;
    importBtn.disabled = true;
    importBtn.replaceChildren(icon('upload'), 'Importing…');
    try {
      const payload = [];
      for (const f of files) payload.push({ name: f.name, content: await f.text() });
      const res = await fetch('/api/import-backfill', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ files: payload })
      });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const r = await res.json();
      let msg = 'Import finished: ' + (r.imported_orders || 0) + ' orders, ' +
        (r.imported_items || 0) + ' items imported · ' +
        (r.skipped_existing || 0) + ' existing skipped · ' +
        (r.skipped_rows || 0) + ' rows skipped';
      if (Array.isArray(r.errors) && r.errors.length) {
        msg += ' · errors: ' + r.errors.slice(0, 3).join('; ');
      }
      showNotice(msg);
      await load();
    } catch (e) {
      showNotice('Import failed (' + e.message + ')');
    } finally {
      importBtn.disabled = false;
      importBtn.replaceChildren(icon('upload'), 'Import CSV');
      fileInput.value = '';
    }
  });
  exportBar.appendChild(importBtn);
  exportBar.appendChild(fileInput);

  // v1.5.0: SYNC NOW — headless auto-sync trigger. v1.6.1 (§17.3): while a
  // run is active server-side OR a request is locally in flight, the button
  // becomes STOP SYNC (amber/red emphasis) and aborts the run instead.
  // v1.8.2 (§22.2): while the login-block gate is active, SYNC NOW is
  // disabled with an explaining title; STOP SYNC is unaffected (no run can
  // be active while blocked).
  const hMeta = headlessMeta();
  const runActive = state.syncNowBusy || !!(hMeta && hMeta.running);
  const loginBlocked = !runActive && !!(hMeta && hMeta.loginBlocked);
  const hero = el('div', 'overview-hero');
  const text = el('div', 'hero-copy');
  const last = state.data.lastSyncAt;
  const summary = last ? 'Updated ' + relTime(last) : 'No orders recorded yet';
  const stamp = el('p', 'hero-meta', summary);
  stamp.prepend(icon('clock', 16));
  text.append(stamp, el('h1', null, 'Order archive'));
  const group = el('div', 'hero-actions');
  const syncBtn = el('button', 'quiet-link' + (runActive ? ' danger' : ''),
    runActive ? 'Stop sync' : 'Sync now');
  syncBtn.type = 'button';
  syncBtn.id = 'syncNowBtn';
  syncBtn.disabled = loginBlocked;
  if (loginBlocked) syncBtn.title = 'Choose Set up login on Overview first';
  syncBtn.addEventListener('click', runActive ? stopSync : () => syncNow());
  syncBtn.prepend(icon(runActive ? 'pause' : 'refresh'));
  group.appendChild(syncBtn);
  const ordersBtn = el('button', 'quiet-link', 'View orders');
  ordersBtn.appendChild(icon('arrow-right'));
  ordersBtn.addEventListener('click', () => navigate('orders', ''));
  group.appendChild(ordersBtn);

// v1.5.0: SETUP LOGIN — quiet, always available when a browser was found;
  // opens a visible window so the user can log into Amazon once.
  // v1.8.2 (§22.2): amber emphasis while the login-block gate is active —
  // this is the required action.
  if (hMeta && hMeta.browserFound) {
    const setupBtn = el('button', 'quiet-link' + (loginBlocked ? ' amber' : ''), 'Set up login');
    setupBtn.type = 'button';
    setupBtn.id = 'setupLoginBtn';
    if (loginBlocked) setupBtn.title = 'Required — your Amazon session expired';
    setupBtn.addEventListener('click', setupLogin);
    group.appendChild(setupBtn);
  }
  text.appendChild(group);
  const scene = el('div', 'hero-art');
  scene.setAttribute('aria-hidden', 'true');
  const parcel = el('img');
  parcel.src = '/ui/parcel.svg';
  parcel.alt = '';
  scene.appendChild(parcel);
  hero.append(text, scene);
  root.appendChild(hero);

  const actions = el('div', 'archive-tools');
  actions.append(el('h2', null, 'Overview'), exportBar);
  root.appendChild(actions);

  const cards = el('div', 'cards');
  const stats = [
    [totalOrders, 'Orders', 'package'],
    [totalText(totals), 'Order total', 'archive'],
    [pending, 'To review', 'clock'],
    [draftsReady, 'Drafts', 'edit'],
    [postedCount, 'Posted', 'check-circle']
  ];
  for (const [num, lbl, glyph] of stats) {
    const card = el('div', 'stat');
    const label = el('div', 'lbl', lbl);
    label.prepend(icon(glyph));
    const value = el('div', 'num', String(num));
    if (String(num).length > 11) value.classList.add('long');
    card.append(label, value);
    cards.appendChild(card);
  }
  root.appendChild(cards);

  // v1.5.0: AUTO SYNC status line. Hidden entirely when the feature is off
  // and no run has ever happened. Error guidance is appended inline.
  if (hMeta && (hMeta.enabled || headlessLastRunMs(hMeta))) {
    const lastMs = headlessLastRunMs(hMeta);
    let line = 'Auto sync ' + (hMeta.enabled ? 'on' : 'off') +
      ' · Last run ' + (lastMs ? relTime(lastMs) : 'never');
    if (hMeta.running) {
      line += ' · Running';
    } else if (hMeta.lastResult === 'ok') {
      line += ' · OK';
    } else if (hMeta.lastResult === 'cancelled') {
      line += ' · Cancelled';
    } else if (hMeta.lastResult === 'error' || hMeta.lastError) {
      line += ' · Error from sync · ' + (hMeta.lastError || 'unknown');
      const errText = String(hMeta.lastError || '');
      if (errText === 'no-browser') {
        line += ' — install chromium to enable auto sync';
      } else if (/login/i.test(errText)) {
        line += '. Choose Set up login to reconnect.';
      }
    }
    const statusLine = el('div', 'manifest', line);
    statusLine.id = 'autoSyncLine';
    root.appendChild(statusLine);
  }

  // v1.6.0: SYNC HEALTH panel (SPEC §16.6) — recent headless run history,
  // placed right next to the AUTO SYNC status line; hidden when no history.
  const hHistory = hMeta && Array.isArray(hMeta.history) ? hMeta.history : [];
  if (hHistory.length) {
    const shPanel = el('div', 'panel');
    shPanel.id = 'syncHealthPanel';
    const shHead = el('div', 'panel-head');
    shHead.appendChild(el('h2', null, 'Sync health'));
    // v1.9.0: wipe the run history (server keeps lastRunAt and any active
    // login block; stale error guidance clears with it).
    const shClear = el('button', 'quiet-link', 'Clear');
    shClear.title = 'Clear the run history';
    shClear.addEventListener('click', async () => {
      const ok = await confirmDestructive(
        'Clear run history?',
        'This clears the recent headless sync runs from the dashboard history. Your synced orders and any active login notice are kept.',
        'Clear history'
      );
      if (!ok) return;
      shClear.disabled = true;
      try {
        const result = await fetch('/api/sync-history/clear', { method: 'POST' });
        if (!result.ok) throw new Error('HTTP ' + result.status);
      } catch (e) { showError('Could not clear sync history. ' + e.message); shClear.disabled = false; return; }
      await load();
    });
    shHead.appendChild(shClear);
    shPanel.appendChild(shHead);
    for (const run of hHistory.slice(0, 10)) {
      const ok = run && run.result === 'ok';
      const cancelled = run && run.result === 'cancelled';
      let line = (run && run.t ? relTime(run.t) : 'unknown') + ' · ';
      if (ok) {
        line += 'OK · ' + (Number(run.ordersSynced) || 0) + ' orders · ' +
          Math.round((Number(run.durationMs) || 0) / 1000) + 's';
      } else if (cancelled) {
        // v1.6.1 (§17.3): cancelled runs render CANCELLED in amber.
        // v1.9.2: with the orders that landed before the stop.
        line += 'CANCELLED · ' + (Number(run.ordersSynced) || 0) + ' orders';
      } else {
        line += 'ERROR: ' + String((run && run.error) || 'unknown');
        if (Number(run && run.ordersSynced) > 0) line += ' · ' + Number(run.ordersSynced) + ' orders';
      }
      shPanel.appendChild(el('div', 'sh-row' + (ok ? '' : cancelled ? ' cancelled' : ' error'), line));
    }
    root.appendChild(shPanel);
  }

  // v1.6.0: PRICE WATCH panel (SPEC §16.2) — items whose live listing price
  // dropped below what was paid; hidden when there are no drops.
  const priceDrops = state.data && Array.isArray(state.data.priceDrops) ? state.data.priceDrops : [];
  if (priceDrops.length) {
    const fmtPrice = (v) => typeof v === 'number' ? formatCurrency(v) : String(v);
    const pwPanel = el('div', 'panel');
    pwPanel.id = 'priceWatchPanel';
    pwPanel.appendChild(el('h2', null, 'Price watch'));
    for (const d of priceDrops.slice(0, 10)) {
      const row = el('div', 'pw-row');
      row.appendChild(el('span', 'pw-name', d.name || d.asin || '(unnamed item)'));
      row.appendChild(el('span', 'pw-prices', 'Paid ' + fmtPrice(d.paid) + ' → Now ' + fmtPrice(d.listing)));
      row.appendChild(el('span', 'badge savings', '−' + (Number(d.pct) || 0) + '%'));
      pwPanel.appendChild(row);
    }
    root.appendChild(pwPanel);
  }

  // v1.3.0: most-helpful-reviews leaderboard — top 5 posted items with
  // helpfulVotes > 0, pure-CSS horizontal bars proportional to the max.
  // Hidden entirely when nothing has votes.
  const helpful = [];
  for (const o of orders) {
    for (const it of o.items) {
      const v = Number(it.helpfulVotes) || 0;
      if (it.posted && v > 0) helpful.push({ item: it, order: o, votes: v });
    }
  }
  if (helpful.length) {
    helpful.sort((a, b) => b.votes - a.votes);
    const top = helpful.slice(0, 5);
    const maxVotes = top[0].votes;
    const helpPanel = el('div', 'panel');
    helpPanel.appendChild(el('h2', null, 'Most helpful reviews'));
    for (const { item, order, votes } of top) {
      const row = el('div', 'helpful-row');
      row.appendChild(el('span', 'h-name', item.name || item.asin || '(unnamed item)'));
      const track = el('div', 'h-track');
      const fill = el('div', 'h-fill');
      fill.style.width = Math.max((votes / maxVotes) * 100, 2).toFixed(1) + '%';
      track.appendChild(fill);
      row.appendChild(track);
      row.appendChild(el('span', 'h-meta',
        votes + (votes === 1 ? ' vote' : ' votes') + ' · ' + (order.orderId || '(unknown order)')));
      helpPanel.appendChild(row);
    }
    root.appendChild(helpPanel);
  }

  // v1.4.0: REVIEW PERFORMANCE — one bar per posted review with votes,
  // ordered by order date, tinted by tone; hidden until >=1 voted review.
  const perf = voteStats();
  if (perf.list.length) {
    const perfPanel = el('div', 'panel');
    perfPanel.appendChild(el('h2', null, 'Review performance'));
    const byDate = [...perf.list].sort((a, b) => {
      const da = parseOrderDate(a.order.date);
      const db = parseOrderDate(b.order.date);
      return (da ? da.getTime() : 0) - (db ? db.getTime() : 0);
    });
    const maxVotes = Math.max(...byDate.map(r => r.votes));
    const pchart = el('div', 'perf-chart');
    for (const { item, votes } of byDate) {
      const col = el('div', 'perf-col');
      col.appendChild(el('div', 'perf-votes', String(votes)));
      const bar = el('div', 'perf-bar tone-' + (item.tone || 'balanced') + '-bg');
      // Min sliver so a 1-vote bar stays visible next to tall bars.
      bar.style.height = Math.max((votes / maxVotes) * 100, 2).toFixed(1) + '%';
      col.appendChild(bar);
      const name = item.name || item.asin || '(unnamed item)';
      const lbl = el('div', 'perf-lbl', name.length > 20 ? name.slice(0, 19) + '…' : name);
      lbl.title = name;
      col.appendChild(lbl);
      pchart.appendChild(col);
    }
    perfPanel.appendChild(pchart);

    const legend = el('div', 'perf-legend');
    for (const [tone, label] of TONES) {
      const entry = el('span');
      entry.appendChild(el('span', 'perf-swatch tone-' + tone + '-bg'));
      entry.appendChild(document.createTextNode(label));
      legend.appendChild(entry);
    }
    perfPanel.appendChild(legend);

    if (perf.list.length >= 3 && perf.bestTone && perf.bestRating) {
      perfPanel.appendChild(el('div', 'perf-insight',
        'Most helpful tone: ' + toneLabel(perf.bestTone.key) +
        ' (avg ' + perf.bestTone.avg.toFixed(1) + ' votes)'));
      perfPanel.appendChild(el('div', 'perf-insight',
        'Most helpful rating: ' + perf.bestRating.key + '★' +
        ' (avg ' + perf.bestRating.avg.toFixed(1) + ' votes)'));
    }
    root.appendChild(perfPanel);
  }

  const insights = el('div', 'insights');
  cards.after(insights);
  if (!orders.length) {
    const help = el('div', 'panel first-run');
    help.append(el('h2', null, 'Add an order'),
      el('p', null, 'Open your order history and start a sync with the browser extension. You can also import an order history CSV from Amazon.'));
    const setup = el('button', 'btn', 'Open sync controls');
    setup.addEventListener('click', () => navigate('sync'));
    help.appendChild(setup);
    insights.appendChild(help);
    return;
  }

  // Keep currencies separate. The chart covers twelve local calendar months.
  const spend = el('div', 'panel spend');
  const headingRow = el('div', 'panel-head');
  headingRow.appendChild(el('h2', null, 'Monthly spend'));
  const currency = el('select');
  currency.setAttribute('aria-label', 'Chart currency');
  for (const symbol of totals.keys()) {
    currency.add(new Option(symbol || 'Unspecified', symbol));
  }
  if (totals.size > 1) headingRow.appendChild(currency);
  const info = el('p', 'chart-amount');
  info.setAttribute('aria-live', 'polite');
  const chart = el('div', 'chart');
  const now = new Date();
  const months = Array.from({ length: 12 }, (_, i) => {
    const date = new Date(now.getFullYear(), now.getMonth() - 11 + i, 1);
    return { label: date.toLocaleString('en-US', { month: 'short' }),
      year: date.getFullYear(), orders: [] };
  });
  for (const order of orders) {
    const date = parseOrderDate(order.date);
    if (!date) continue;
    const offset = (now.getFullYear() - date.getFullYear()) * 12 + now.getMonth() - date.getMonth();
    if (months[11 - offset]) months[11 - offset].orders.push(order);
  }
  const values = months.map(month => summarize(month.orders));
  let selected = values.findLastIndex(bucket => bucket.has(currency.value));
  if (selected < 0) selected = 11;
  function drawChart() {
    const amounts = values.map(bucket => bucket.get(currency.value) || 0);
    const peak = Math.max(...amounts.map(Math.abs), 0.01);
    // Reserve the tallest label/value pair. Selection changes neither the
    // chart position nor the size of its buttons.
    const readings = months.map((month, i) => {
      const row = el('span', 'chart-reading');
      row.append(el('span', null, month.label + ' ' + month.year),
        el('strong', null, formatCurrency(amounts[i], currency.value)));
      row.inert = true;
      return row;
    });
    info.replaceChildren(...readings);
    const choose = i => {
      selected = i;
      Array.from(chart.children).forEach((col, j) => {
        col.setAttribute('aria-pressed', String(i === j));
        col.tabIndex = i === j ? 0 : -1;
      });
      readings.forEach((row, j) => { row.inert = i !== j; });
    };
    chart.replaceChildren();
    months.forEach((m, i) => {
      const col = el('button', 'bar-col');
      col.title = m.label + ' ' + m.year + ' · ' + formatCurrency(amounts[i], currency.value);
      col.setAttribute('aria-label', col.title);
      const track = el('span', 'bar-track');
      const bar = el('span', 'bar' + (amounts[i] < 0 ? ' credit' : ''));
      bar.style.height = Math.abs(amounts[i]) / peak * 100 + '%';
      track.appendChild(bar);
      col.append(track, el('span', 'bar-lbl', m.label), el('span', 'bar-short', m.label[0]));
      col.addEventListener('click', () => choose(i));
      col.addEventListener('keydown', event => {
        const target = { ArrowLeft: (i + 11) % 12, ArrowRight: (i + 1) % 12, Home: 0, End: 11 }[event.key];
        if (!Number.isInteger(target)) return;
        event.preventDefault();
        choose(target);
        chart.children[target].focus();
      });
      chart.appendChild(col);
    });
    choose(selected);
  }
  currency.addEventListener('change', drawChart);
  drawChart();
  spend.append(headingRow, info, chart);

  const activity = el('div', 'panel activity');
  const top = el('div', 'panel-head');
  const more = el('button', 'linkbtn', 'All orders');
  more.addEventListener('click', () => navigate('orders', ''));
  top.append(el('h2', null, 'Recent activity'), more);
  activity.appendChild(top);
  for (const order of [...orders].sort((a, b) => b.modified - a.modified).slice(0, 8)) {
    const row = el('button', 'act-row');
    const product = order.items[0] || {};
    const label = el('span', 'act-label');
    row.title = product.name || product.asin || order.orderId || 'Order';
    const detail = [order.date, order.orderId].filter(Boolean).join(' · ');
    label.append(el('strong', null, product.name || product.asin || order.orderId || 'Order'),
      el('span', null, detail || relTime(order.modified)));
    row.append(makeThumb(product), label, el('span', 'act-price', order.total || '—'));
    row.addEventListener('click', () => navigate('orders', order.orderId || ''));
    activity.appendChild(row);
  }
  insights.append(spend, activity);
}

function orderMatches(o, q) {
  if (!q) return true;
  if ((o.orderId || '').toLowerCase().includes(q)) return true;
  if ((o.status || '').toLowerCase().includes(q)) return true;
  for (const it of o.items) {
    if ((it.name || '').toLowerCase().includes(q)) return true;
    if ((it.brand || '').toLowerCase().includes(q)) return true;
    if ((it.asin || '').toLowerCase().includes(q)) return true;
  }
  return false;
}

function renderItemRow(it, order) {
  const row = el('div', 'item-row');
  row.appendChild(makeThumb(it));

  const mid = el('div');
  const nameDiv = el('div', 'item-name');
  const href = safeUrl(it.url);
  if (href) {
    const a = el('a', null, it.name || it.asin || '(unnamed item)');
    a.href = href;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    nameDiv.appendChild(a);
  } else {
    nameDiv.textContent = it.name || it.asin || '(unnamed item)';
  }
  mid.appendChild(nameDiv);
  const subParts = [];
  if (it.brand) subParts.push(it.brand);
  if (it.asin) subParts.push(it.asin);
  if (it.rating) subParts.push('★ ' + it.rating);
  if (subParts.length) mid.appendChild(el('div', 'item-sub', subParts.join(' · ')));
  row.appendChild(mid);

  const right = el('div', 'item-right');
  if (it.price) right.appendChild(el('span', 'price', it.price));
  // v1.6.0: repeat-purchase flag (SPEC §16.5) — muted badge when N>1.
  if ((Number(it.repeatCount) || 0) > 1) right.appendChild(el('span', 'badge repeat', 'Repeat ×' + Number(it.repeatCount)));
  const age = purchaseAge(it, order);
  if (age) right.appendChild(age);
  // v1.8.0 (§21.1): posted review confirmed missing on Amazon.
  if (it.reviewMissing) right.appendChild(missingBadge(it));
  const badge = itemBadge(it);
  right.appendChild(el('span', 'badge ' + badge.cls, badge.label));
  if (it.posted && it.asin) {
    const un = el('button', 'linkbtn', 'Mark not posted');
    un.type = 'button';
    un.addEventListener('click', () => markPosted(reviewKey(order, it), false));
    right.appendChild(un);
  }
  row.appendChild(right);
  return row;
}

function renderOrders(root) {
  const q = state.query.trim().toLowerCase();
  // Search-only filtering (v2.0.1): a card survives when any of its items
  // matches the query.
  const orders = state.data.orders.filter(o => orderMatches(o, q));

  heading(root, 'Orders', orders.length + ' of ' + state.data.orders.length +
    (state.data.orders.length === 1 ? ' order' : ' orders') + (q ? ' match your search.' : ' in your archive.'));
  if (state.data.orders.length === 0) {
    root.appendChild(el('p', 'empty',
      'Open Amazon order history and start a sync with the extension, or import a CSV from Overview.'));
    return;
  }
  if (orders.length === 0) {
    const clear = el('button', 'btn', 'Clear search');
    clear.addEventListener('click', () => { navigate('orders', ''); searchInput.focus(); });
    root.append(el('p', 'empty', 'Try a product name, order number, status or ASIN.'), clear);
    return;
  }

  // Group by year, then month (newest first).
  const byYear = new Map();
  for (const o of orders) {
    const d = parseOrderDate(o.date);
    const year = d ? String(d.getFullYear()) : 'Unknown';
    const monthNum = d ? d.getMonth() + 1 : 0;
    const monthName = d ? d.toLocaleString('en-US', { month: 'long' }) : 'Unknown date';
    if (!byYear.has(year)) byYear.set(year, new Map());
    const byMonth = byYear.get(year);
    if (!byMonth.has(monthNum)) byMonth.set(monthNum, { name: monthName, orders: [] });
    byMonth.get(monthNum).orders.push(o);
  }
  const years = [...byYear.keys()].sort((a, b) =>
    a === 'Unknown' ? 1 : b === 'Unknown' ? -1 : Number(b) - Number(a));

  for (const year of years) {
    root.appendChild(el('div', 'year-h', year));
    const byMonth = byYear.get(year);
    const monthNums = [...byMonth.keys()].sort((a, b) => b - a);
    for (const mn of monthNums) {
      const bucket = byMonth.get(mn);
      const key = year + '-' + mn;
      const subtotal = totalText(summarize(bucket.orders));
      const isCollapsed = !q && state.collapsed.has(key);

      const head = el('button', 'month-head');
      head.type = 'button';
      head.setAttribute('aria-expanded', String(!isCollapsed));
      head.setAttribute('aria-controls', 'orders-' + key);
      head.appendChild(icon('chevron-down'));
      head.appendChild(el('span', null, bucket.name + (year !== 'Unknown' ? ' ' + year : '')));
      head.appendChild(el('span', 'meta',
        bucket.orders.length + (bucket.orders.length === 1 ? ' order' : ' orders') +
        ' · ' + subtotal));
      root.appendChild(head);

      const body = el('div', 'month-body' + (isCollapsed ? ' collapsed' : ''));
      body.id = 'orders-' + key;
      for (const o of bucket.orders) {
        body.appendChild(renderOrderCard(o));
      }
      root.appendChild(body);

      head.addEventListener('click', () => {
        const collapsed = body.classList.toggle('collapsed');
        head.setAttribute('aria-expanded', String(!collapsed));
        if (collapsed) state.collapsed.add(key);
        else state.collapsed.delete(key);
      });
    }
  }
}

function renderOrderCard(o) {
  const card = el('div', 'order-card');

  const head = el('div', 'order-head');
  head.appendChild(el('span', 'mono', o.orderId || '(unknown order)'));
  if (o.date) head.appendChild(el('span', 'date', o.date));
  if (o.status) head.appendChild(el('span', 'pill ' + statusPillClass(o.status), o.status));
  if (o.shipTo) head.appendChild(el('span', 'shipto', 'Ship to: ' + o.shipTo));
  if (o.total) head.appendChild(el('span', 'total', o.total));
  card.appendChild(head);

  for (const it of o.items) {
    card.appendChild(renderItemRow(it, o));
  }
  return card;
}

// ---------------------------------------------------------------------------
// Needs Review tab
// ---------------------------------------------------------------------------

// v1.8.7 (§25.2): batch size for Needs Review pagination.
const REVIEW_BATCH = 50;

function renderReview(root) {
  heading(root, 'Review drafts', 'Edit your notes here. You choose what to post on Amazon.');
  if (state.bulkBusy) {
    root.appendChild(el('p', 'hint', 'Updating the selected notes…'));
    return;
  }
  const q = state.query.trim().toLowerCase();

  // v1.8.0 (§21.1): amber one-liner while any posted review is confirmed
  // missing on Amazon (meta.missingReviews, confirmed sightings only).
  const missing = Array.isArray(state.data.missingReviews) ? state.data.missingReviews : [];
  if (missing.length > 0) {
    root.appendChild(el('div', 'missing-notice',
      missing.length + (missing.length === 1 ? ' posted review was' : ' posted reviews were') + ' missing on Amazon. Your saved text is still available in the order notes.'));
  }

  // The app's record of its drafts cannot be read or written.
  if (state.data.draftProblem) root.appendChild(el('div', 'missing-notice', state.data.draftProblem));

  const rows = [];
  // v1.8.8 (§26.2): beyond-cutoff items are hidden by default. hiddenOlder
  // counts the older items that match the search filter — it feeds the
  // SHOW OLDER chip and stays stable whether the toggle is on or off.
  let hiddenOlder = 0;
  for (const o of state.data.orders) {
    for (const it of o.items) {
      // v1.8.0 (§21.1): a posted item flagged reviewMissing stays listed so
      // it can be reposted (text is safe in the note) or dismissed.
      if (it.posted && !it.reviewMissing) continue;
      if (q && !orderMatches(o, q)) continue;
      // v1.8.8 (§26.2): cutoff hiding composes with search and the
      // §25.2 batching (hidden items never enter `rows`, so they never count
      // as "remaining" in LOAD MORE math; with SHOW OLDER on they do).
      if (it.beyondCutoff) {
        hiddenOlder++;
        if (!state.showOlder) continue;
      }
      rows.push({ order: o, item: it });
    }
  }

  if (!state.data.geminiConfigured) {
    root.appendChild(el('p', 'hint',
      'Write your own review below. Automatic drafts are off because no Gemini key is configured.'));
  }

  // Chip row: SHOW OLDER cutoff toggle (below) plus the select-all control.
  const chips = el('div', 'chipbar');

  // v1.8.8 (§26.2): quiet SHOW OLDER chip — visible
  // only while older items exist under the current search; toggles revealing
  // them (active state while on). Never persisted; load() resets it to off.
  if (hiddenOlder > 0) {
    const cutoffDays = Number(state.data.reviewCutoffDays) || 60;
    const olderChip = el('button', 'chip' + (state.showOlder ? ' active' : ''),
      (state.showOlder ? 'Hide older (' : 'Show older (') + hiddenOlder + ')');
    olderChip.type = 'button';
    olderChip.setAttribute('aria-pressed', String(state.showOlder));
    olderChip.id = 'showOlderChip';
    olderChip.title = (state.showOlder ? 'Hide' : 'Reveal') +
      ' items from orders older than ' + cutoffDays + ' days';
    olderChip.addEventListener('click', () => {
      state.showOlder = !state.showOlder;
      renderAll();
      document.getElementById('showOlderChip')?.focus({ preventScroll: true });
    });
    chips.appendChild(olderChip);
  }

  const unposted = [];
  for (const o of state.data.orders) {
    // v1.8.0 (§21.1): flagged reviewMissing items count as waiting too.
    for (const it of o.items) if (!it.posted || it.reviewMissing) unposted.push(it);
  }
  if (unposted.length === 0) {
    root.appendChild(chips);
    root.appendChild(el('p', 'empty', 'You’re up to date. No items need a review.'));
    return;
  }

  // Select-all/none control (right end of the chip row). Re-rendered with
  // the panel; toggles EVERY MATCHING item — rendered or not (v1.8.7 §25.2:
  // selection is fully data-driven) — without touching unsaved textarea
  // edits (rendered checkboxes are synced in place).
  const visibleKeys = rows.filter(r => r.item.asin).map(r => reviewKey(r.order, r.item));
  const slot = el('div');
  slot.className = 'bulk-slot';
  const selAll = el('button', 'linkbtn');
  selAll.disabled = state.bulkBusy || !visibleKeys.length;
  selAll.type = 'button';
  selAll.style.marginLeft = 'auto';
  const paintSelAll = () => {
    const allOn = visibleKeys.length > 0 && visibleKeys.every(a => state.selected.has(a));
    selAll.textContent = allOn ? 'Select none' : 'Select all';
  };
  slot.addEventListener('selectionchange', paintSelAll);
  paintSelAll();
  selAll.addEventListener('click', () => {
    const allOn = visibleKeys.length > 0 && visibleKeys.every(a => state.selected.has(a));
    for (const a of visibleKeys) {
      if (allOn) state.selected.delete(a); else state.selected.add(a);
    }
    paintSelAll();
    syncSelectionUI(slot);
  });
  chips.appendChild(selAll);
  root.appendChild(chips);

  if (rows.length === 0) {
    root.appendChild(el('p', 'empty', hiddenOlder > 0
      ? 'No recent items need a review. Show older to see ' +
        hiddenOlder + ' older item' + (hiddenOlder === 1 ? '' : 's') + '.'
      : 'No items match your search.'));
    return;
  }

  // Sticky bulk bar lives in this slot; it is re-rendered in place on
  // selection changes so in-progress card edits survive.
  renderBulkBar(slot);
  root.appendChild(slot);

  // v1.8.7 (§25.2): paginate the list in batches of REVIEW_BATCH. The first
  // batch renders here; LOAD MORE appends the next batch in place (nodes are
  // inserted before the button — already-rendered cards are never rebuilt,
  // so unsaved Review Studio edits in them survive). state.reviewLimit is
  // reset to REVIEW_BATCH by renderAll on every tab/search/load change;
  // unrendering a card never touches state.selected.
  const moreBtn = el('button', 'loadmore');
  moreBtn.type = 'button';
  let rendered = 0;
  const paintMore = () => {
    moreBtn.textContent = 'Load more (' + (rows.length - rendered) + ' left)';
  };
  const renderBatch = () => {
    const next = Math.min(rendered + REVIEW_BATCH, rows.length);
    for (let i = rendered; i < next; i++) {
      root.insertBefore(renderReviewCard(rows[i].order, rows[i].item, slot, i), moreBtn);
    }
    rendered = next;
    state.reviewLimit = rendered;
    if (rendered >= rows.length) moreBtn.remove();
    else paintMore();
  };
  moreBtn.addEventListener('click', renderBatch);
  root.appendChild(moreBtn);
  renderBatch(); // first batch; removes the button when nothing remains
}

// Sync checkboxes + bulk bar after select-all/none (no full re-render).
function syncSelectionUI(slot) {
  for (const cb of document.querySelectorAll('#panel-review .selbox')) {
    if (cb.dataset.reviewKey) cb.checked = state.selected.has(cb.dataset.reviewKey);
  }
  renderBulkBar(slot);
}

// v1.3.0: sticky bulk bar — visible while >=1 item is selected. Actions loop
// the existing per-item endpoints sequentially with live progress, refresh
// once at the end, and collect failures into a summary notice.
function renderBulkBar(slot) {
  slot.dispatchEvent(new Event('selectionchange'));
  slot.textContent = '';
  const n = state.selected.size;
  if (n === 0) return;

  const bar = el('div', 'bulk-bar');
  const markBtn = el('button', 'btn', 'Mark posted (' + n + ')');
  markBtn.type = 'button';

  const ratingSel = el('select');
  ratingSel.setAttribute('aria-label', 'Bulk rating');
  const keep = el('option', null, 'Keep each');
  keep.value = '';
  ratingSel.appendChild(keep);
  for (let i = 1; i <= 5; i++) {
    const o = el('option', null, String(i) + (i === 1 ? ' star' : ' stars'));
    o.value = String(i);
    ratingSel.appendChild(o);
  }

  const toneSel = makeToneSelect({ kind: 'bulk' });

  const regenBtn = el('button', 'btn', 'Regenerate (' + n + ')');
  regenBtn.type = 'button';
  const clearBtn = el('button', 'linkbtn', 'Clear');
  clearBtn.type = 'button';
  const progress = el('span', 'bulk-progress');
  progress.setAttribute('role', 'status');

  const setBusy = (busy) => {
    markBtn.disabled = busy;
    regenBtn.disabled = busy;
    clearBtn.disabled = busy;
    ratingSel.disabled = busy;
    toneSel.disabled = busy;
  };

  const runBulk = async (kind) => {
    if (state.bulkBusy) return;
    const keys = [...state.selected];
    if (keys.some(key => state.edits[key])) {
      progress.textContent = 'Save your edited drafts first.';
      return;
    }
    const ratingOverride = clampRating(ratingSel.value);
    const ratingFor = key => {
      const item = findReview(key) || {};
      return ratingOverride || clampRating(item.draftRating) || clampRating(item.rating);
    };
    const unrated = kind === 'regen' ? keys.filter(key => !ratingFor(key)).length : 0;
    if (unrated) {
      progress.textContent = 'Choose a rating first: ' + unrated + ' of ' + keys.length + ' selected ' +
        (unrated === 1 ? 'has' : 'have') + ' none.';
      return;
    }
    if (kind === 'regen' && keys.some(key => {
      const item = findReview(key);
      return item && (item.hasDraft || item.reviewTitle || item.reviewText);
    }) && !await confirmDestructive('Replace saved drafts?',
      'This will replace the saved titles and review text for the selected items.', 'Replace drafts')) return;
    state.bulkBusy = true;
    for (const el of document.querySelectorAll('#panel-review .review-card, #panel-review .chipbar, .loadmore')) el.inert = true;
    const tone = toneSel.value;
    setBusy(true);
    const failures = [];
    let done = 0;
    for (const key of keys) {
      progress.textContent = done + '/' + keys.length + '…';
      try {
        if (kind === 'mark') {
          await markPostedRaw(key, true);
        } else {
          await regenerateReview(key, ratingFor(key), tone);
        }
        delete state.edits[key]; // v1.7.2 (§20.6): success — drop the unsaved edit
      } catch (e) {
        failures.push(JSON.parse(key).asin + ' (' + e.message + ')');
      }
      done++;
      progress.textContent = done + '/' + keys.length;
    }
    setBusy(false);
    state.bulkBusy = false;
    for (const el of document.querySelectorAll('#panel-review .review-card, #panel-review .chipbar, .loadmore')) el.inert = false;
    await load(); // single refresh at the end; also clears the selection
    if (failures.length) {
      showNotice('Bulk ' + (kind === 'mark' ? 'mark-posted' : 'regenerate') +
        ': ' + (keys.length - failures.length) + '/' + keys.length +
        ' succeeded. Failed: ' + failures.join(', '));
    } else {
      showNotice(kind === 'mark'
        ? 'Marked ' + done + (done === 1 ? ' item' : ' items') + ' posted.'
        : 'Regenerated ' + done + (done === 1 ? ' draft' : ' drafts') + '.');
    }
  };

  markBtn.addEventListener('click', () => runBulk('mark'));
  regenBtn.addEventListener('click', () => runBulk('regen'));
  clearBtn.addEventListener('click', () => {
    state.selected.clear();
    for (const cb of document.querySelectorAll('#panel-review .selbox')) cb.checked = false;
    renderBulkBar(slot);
  });

  bar.appendChild(markBtn);
  bar.appendChild(ratingSel);
  bar.appendChild(toneSel);
  bar.appendChild(regenBtn);
  bar.appendChild(clearBtn);
  bar.appendChild(progress);
  slot.appendChild(bar);
}

// Review Studio card: editable title/body, star-rating picker, and
// save/regenerate actions alongside the existing copy/Amazon/mark-posted.
// All dynamic text goes through textContent / input .value (never innerHTML).
function renderReviewCard(order, item, bulkSlot, index) {
  const card = el('div', 'review-card selectable');
  const key = reviewKey(order, item);

  // Leading selection checkbox (v1.3.0 bulk actions). Selection changes only
  // re-render the bulk bar so unsaved edits on other cards survive.
  const cb = el('input', 'selbox');
  cb.type = 'checkbox';
  cb.setAttribute('aria-label', 'Select ' + (item.name || item.asin || 'item') + ' for bulk actions');
  if (item.asin) {
    cb.dataset.reviewKey = key;
    cb.checked = state.selected.has(key);
    cb.addEventListener('change', () => {
      if (cb.checked) state.selected.add(key);
      else state.selected.delete(key);
      if (bulkSlot) syncSelectionUI(bulkSlot);
    });
  } else {
    cb.disabled = true;
    cb.title = 'No ASIN — bulk actions unavailable';
  }
  card.appendChild(cb);
  card.appendChild(makeThumb(item));

  const body = el('div');
  body.appendChild(el('div', 'item-name', item.name || item.asin || '(unnamed item)'));
  const where = el('div', 'where',
    'Order ' + (order.orderId || '?') + (order.date ? ' · ' + order.date : ''));
  // v1.6.0: repeat-purchase flag (SPEC §16.5) — muted badge when N>1.
  if ((Number(item.repeatCount) || 0) > 1) {
    where.appendChild(document.createTextNode(' '));
    where.appendChild(el('span', 'badge repeat', 'Repeat ×' + Number(item.repeatCount)));
  }
  const age = purchaseAge(item, order);
  if (age) {
    where.appendChild(document.createTextNode(' '));
    where.appendChild(age);
  }
  // v1.8.0 (§21.1): posted review confirmed missing on Amazon.
  if (item.reviewMissing) {
    where.appendChild(document.createTextNode(' '));
    where.appendChild(missingBadge(item));
  }
  body.appendChild(where);

  const studio = el('div', 'studio');

  // v1.7.2 (§20.6): unsaved edits win over server data on every render.
  const edit = (item.asin && state.edits[key]) || null;
  const recordEdit = () => {
    if (!item.asin) return;
    state.edits[key] = { title: titleInput.value, text: textInput.value, rating };
  };

  const titleLabel = el('label', 'field-label', 'Title');
  titleLabel.htmlFor = 'title-' + index;
  studio.appendChild(titleLabel);
  const titleInput = el('input', 'title-input');
  titleInput.type = 'text';
  titleInput.id = titleLabel.htmlFor;
  titleInput.value = edit ? edit.title : (item.reviewTitle || '');
  titleInput.placeholder = 'Review title';
  titleInput.addEventListener('input', recordEdit);
  studio.appendChild(titleInput);

  const bodyHead = el('div', 'field-row');
  const bodyLabel = el('label', 'field-label', 'Review');
  bodyLabel.htmlFor = 'review-' + index;
  bodyHead.appendChild(bodyLabel);
  const counter = el('span', 'char-counter');
  bodyHead.appendChild(counter);
  studio.appendChild(bodyHead);

  const textInput = el('textarea', 'review-input');
  textInput.id = bodyLabel.htmlFor;
  textInput.value = edit ? edit.text : (item.reviewText || '');
  textInput.placeholder = item.unclear
    ? 'The note does not say clearly where this review begins and ends. Put the heading and the link to Amazon back in the note.'
    : item.hasDraft
      ? ''
      : 'What worked well? What could be better?';
  textInput.rows = 3;
  studio.appendChild(textInput);

  const updateCounter = () => {
    const n = textInput.value.length;
    counter.textContent = n + (n === 1 ? ' char' : ' chars');
  };
  updateCounter();
  textInput.addEventListener('input', () => { autoGrow(textInput); updateCounter(); recordEdit(); });

  // Star-rating picker (1–5); starts at the draft's rating, or empty until one is chosen.
  // v1.7.2 (§20.6): an unsaved rating edit wins over the server value.
  let rating = (edit && clampRating(edit.rating)) || clampRating(item.draftRating) || clampRating(item.rating);
  const ratingRow = el('div', 'field-row');
  ratingRow.appendChild(el('span', 'field-label', 'Rating'));
  const stars = el('div', 'stars');
  stars.setAttribute('role', 'radiogroup');
  stars.setAttribute('aria-label', 'Star rating');
  const starBtns = [];
  const paintStars = () => {
    for (let i = 0; i < starBtns.length; i++) {
      starBtns[i].classList.toggle('on', i < rating);
      starBtns[i].tabIndex = i + 1 === (rating || 1) ? 0 : -1;
      starBtns[i].setAttribute('aria-checked', String(i + 1 === rating));
    }
  };
  for (let i = 1; i <= 5; i++) {
    const s = el('button', 'star', '★');
    s.type = 'button';
    s.title = i + (i === 1 ? ' star' : ' stars');
    s.setAttribute('role', 'radio');
    s.setAttribute('aria-label', s.title);
    const val = i;
    s.addEventListener('click', () => { rating = val; paintStars(); recordEdit(); });
    s.addEventListener('keydown', e => {
      const next = { ArrowRight: i % 5 + 1, ArrowUp: i % 5 + 1,
        ArrowLeft: (i + 3) % 5 + 1, ArrowDown: (i + 3) % 5 + 1, Home: 1, End: 5 }[e.key];
      if (!Number.isInteger(next)) return;
      e.preventDefault();
      starBtns[next - 1].click();
      starBtns[next - 1].focus();
    });
    starBtns.push(s);
    stars.appendChild(s);
  }
  paintStars();
  ratingRow.appendChild(stars);
  studio.appendChild(ratingRow);

  // Inline status note for save/regenerate feedback.
  const status = el('span', 'studio-status');
  status.setAttribute('role', 'status');
  let statusTimer = null;
  const setStatus = (kind, msg, sticky) => {
    if (statusTimer) { clearTimeout(statusTimer); statusTimer = null; }
    status.className = 'studio-status' + (kind ? ' ' + kind : '');
    status.textContent = msg || '';
    if (msg && !sticky) {
      statusTimer = setTimeout(() => { status.textContent = ''; }, 3000);
    }
  };

  // Why the extension will not use this review yet.
  const unedited = el('p', 'hint unedited', 'The extension leaves Amazon’s form empty for this review, because it still counts as unedited. ' +
    'So does a review you finished before the app kept track of edits. Change at least one word and save.');
  const showUnedited = on => { item.unedited = on; unedited.hidden = !on; };
  showUnedited(item.unedited === true);
  studio.appendChild(unedited);

  const actions = el('div', 'actions');

  // SAVE DRAFT — persist the current input values to the order note.
  function lockDraft(busy) {
    for (const input of card.querySelectorAll('button, input, select, textarea')) {
      if (busy) input.dataset.wasDisabled = String(input.disabled);
      input.disabled = busy || input.dataset.wasDisabled === 'true';
      if (!busy) delete input.dataset.wasDisabled;
    }
    card.setAttribute('aria-busy', String(busy));
  }
  const saveBtn = el('button', 'btn primary', 'Save draft');
  saveBtn.type = 'button';
  if (!item.asin) saveBtn.disabled = true;
  saveBtn.addEventListener('click', async () => {
    if (!textInput.value.trim()) {
      setStatus('warn', 'Enter a review before saving.', true);
      textInput.focus();
      return;
    }
    lockDraft(true);
    setStatus('', 'Saving…');
    try {
      const data = await saveReview(key, titleInput.value, textInput.value, rating);
      item.reviewTitle = titleInput.value;
      item.draftRating = rating ? String(rating) : '';
      item.reviewText = textInput.value;
      item.hasDraft = textInput.value.trim().length > 0;
      showUnedited(data.unedited === true);
      delete state.edits[key]; // v1.7.2 (§20.6): saved — drop the edit
      setStatus('ok', 'Saved' + (data && data.item_name ? ' — ' + data.item_name : ''));
    } catch (e) {
      setStatus('err', 'Save failed (' + e.message + ')', true);
    } finally {
      lockDraft(false);
    }
  });
  actions.appendChild(saveBtn);

  // REGENERATE — new AI draft at the chosen rating; the card updates in
  // place. Disabled with a busy label while the request is in flight.
  const regenBtn = el('button', 'btn regenerate', 'Regenerate');
  regenBtn.type = 'button';
  if (!item.asin) regenBtn.disabled = true;
  // v1.3.0 per-card tone; v1.4.0: smart default = best-performing tone,
  // explicit user choice sticks for the session.
  const toneSel = makeToneSelect({ kind: 'card', key });
  regenBtn.addEventListener('click', async () => {
    if (!rating) {
      setStatus('warn', 'Choose a star rating first.', true);
      starBtns[0].focus();
      return;
    }
    if ((state.edits[key] || item.hasDraft || item.reviewTitle || item.reviewText) &&
        !await confirmDestructive('Replace this draft?',
          'Regenerating replaces the saved title, review and any unsaved edits to this draft.', 'Replace draft')) return;
    lockDraft(true);
    regenBtn.textContent = 'Regenerating…';
    setStatus('', '');
    try {
      const data = await regenerateReview(key, rating, toneSel.value);
      titleInput.value = data.title || '';
      textInput.value = data.text || '';
      autoGrow(textInput);
      updateCounter();
      const newRating = clampRating(data.rating);
      if (newRating) { rating = newRating; paintStars(); }
      item.reviewTitle = titleInput.value;
      item.reviewText = textInput.value;
      item.hasDraft = textInput.value.trim().length > 0;
      item.rating = rating;
      showUnedited(true);
      delete state.edits[key]; // v1.7.2 (§20.6): regenerated — drop the edit
      if (data.fallback) {
        setStatus('warn', 'Fallback draft — Gemini unavailable', true);
      } else {
        setStatus('ok', 'Draft regenerated. Rewrite it before you use it.', true);
      }
    } catch (e) {
      setStatus('err', 'Regenerate failed (' + e.message + ')', true);
    } finally {
      lockDraft(false);
      regenBtn.textContent = 'Regenerate';
    }
  });
  actions.appendChild(toneSel);
  actions.appendChild(regenBtn);

  const copyBtn = el('button', 'btn copy-review', 'Copy review');
  copyBtn.type = 'button';
  enableCopy(copyBtn, () => titleInput.value
    ? titleInput.value + '\n\n' + textInput.value
    : textInput.value);
  actions.appendChild(copyBtn);

  if (item.asin) {
    const reviewLink = el('a', 'btn', 'Leave review on Amazon');
    reviewLink.href = 'https://www.' + (state.data.marketplace || 'amazon.com') + '/review/create-review?asin=' +
      encodeURIComponent(item.asin);
    reviewLink.target = '_blank';
    reviewLink.rel = 'noopener noreferrer';
    actions.appendChild(reviewLink);

    const markBtn = el('button', 'btn', 'Mark posted');
    markBtn.type = 'button';
    markBtn.addEventListener('click', () => {
      if (state.edits[key]) {
        setStatus('warn', 'Save your edits before marking this review posted.', true);
        saveBtn.focus();
        return;
      }
      markPosted(key, true);
    });
    actions.appendChild(markBtn);
  }

  actions.appendChild(status);

  body.appendChild(studio);
  body.appendChild(actions);
  card.appendChild(body);

  // Grow the textarea to fit the restored draft once the card is in layout.
  requestAnimationFrame(() => autoGrow(textInput));

  return card;
}

// ---------------------------------------------------------------------------
// SYNC tab (v1.7.0, SPEC §18.6)
// ---------------------------------------------------------------------------

// Form state: initialized once from headless.lastOptions (the last effective
// options), else full defaults; user edits stick for the session.
function currentSyncForm() {
  if (!state.syncFormInit) {
    state.syncFormInit = true;
    const h = headlessMeta();
    const lo = h && h.lastOptions && typeof h.lastOptions === 'object' ? h.lastOptions : null;
    const r = lo && lo.refresh && typeof lo.refresh === 'object' ? lo.refresh : {};
    state.syncForm = {
      mode: lo && (lo.mode === 'quick' || lo.mode === 'catchup') ? lo.mode : 'full',
      maxOrders: lo && Number.isInteger(lo.maxOrders) && lo.maxOrders > 0 ? lo.maxOrders : 0,
      timeBudgetSec: lo && Number.isInteger(lo.timeBudgetSec) && lo.timeBudgetSec > 0 ? lo.timeBudgetSec : 0,
      refresh: {
        prices: r.prices !== false,
        votes: r.votes !== false,
        details: r.details !== false
      }
    };
  }
  return state.syncForm;
}

function logTimeLabel(t) {
  const d = new Date(Number(t) || Date.now());
  return isNaN(d.getTime()) ? '--:--:--' : d.toLocaleTimeString('en-GB', { hour12: false });
}

function renderLogLine(l) {
  const row = el('div', 'logline');
  row.appendChild(el('span', 'lt', logTimeLabel(l && l.t)));
  row.appendChild(document.createTextNode(String(l && l.text != null ? l.text : '')));
  return row;
}

// Append to the persistent buffer and, when the SYNC tab's log box is in the
// DOM, to the view (auto-scroll only while pinned to the bottom).
function appendLogLines(lines) {
  if (!Array.isArray(lines) || !lines.length) return;
  state.logLines.push(...lines);
  if (state.logLines.length > 2000) state.logLines = state.logLines.slice(-2000);
  const box = document.getElementById('logBox');
  if (box) {
    // v1.8.8 (§26.3): real lines replace the "Waiting…" placeholder so the
    // view (and COPY) only ever holds log text.
    const ph = box.querySelector('.logplaceholder');
    if (ph) ph.remove();
    for (const l of lines) box.appendChild(renderLogLine(l));
    while (box.childNodes.length > 2000) box.removeChild(box.firstChild);
    if (state.logPinned) box.scrollTop = box.scrollHeight;
  }
}

// Log poller: the ONLY new polling in v1.7.0 — runs every 2s and only while
// the SYNC tab is the visible tab AND the document is visible.
// v1.7.2 (§20.6): single chain via a generation counter. Every start/stop
// bumps state.logPollGen; a tick captures its generation and reschedules
// only while that generation still matches, so renderAll/pause/visibility
// races can never spawn a second chain. scheduleLogPoll is the ONLY
// scheduling site.
function scheduleLogPoll(gen, delay) {
  if (gen !== state.logPollGen) return; // superseded chain — let it die
  if (state.tab !== 'sync' || document.hidden) return;
  if (state.logTimer) clearTimeout(state.logTimer);
  state.logTimer = setTimeout(() => {
    state.logTimer = null;
    logPollTick(gen);
  }, delay);
}

async function logPollTick(gen) {
  if (gen !== state.logPollGen) return; // a start/stop happened — die
  if (state.tab !== 'sync' || document.hidden) return;
  // A fetch from a superseded chain may still be in flight (start/stop races
  // can't cancel it); defer rather than overlap so at most ONE /api/logs
  // request is ever outstanding.
  if (!state.logPaused && !state.logPollBusy) {
    state.logPollBusy = true;
    try {
      const url = state.logCursor == null ? '/api/logs' : '/api/logs?after=' + state.logCursor;
      const res = await fetch(url);
      if (res.ok) {
        const d = await res.json();
        appendLogLines(d && d.lines);
        if (d && Number.isInteger(d.next)) state.logCursor = d.next;
      }
      // v1.9.3: the GEMINI USAGE panel refreshes with the same cheap poll —
      // /api/orders is far too heavy for 2s polling at thousands of notes.
      try {
        const ures = await fetch('/api/gemini-usage');
        if (ures.ok) {
          const u = await ures.json();
          if (u && Number.isInteger(u.used) && Number.isInteger(u.limit) && u.limit > 0) {
            if (state.data) state.data.gemini = u;
            const numEl = document.getElementById('gemNum');
            const fillEl = document.getElementById('gemFill');
            const text = u.used + ' / ' + u.limit;
            if (numEl && numEl.textContent !== text) numEl.textContent = text;
            if (fillEl) {
              const pct = Math.min(100, Math.max(0, (u.used / u.limit) * 100));
              fillEl.style.width = pct.toFixed(1) + '%';
              fillEl.classList.toggle('warn', pct >= 80);
            }
          }
        }
      } catch { /* usage endpoint unreachable — keep last known */ }
    } catch { /* daemon unreachable — retry next tick */ }
    state.logPollBusy = false;
  }
  scheduleLogPoll(gen, 2000);
}

function startLogPolling() {
  state.logPollGen++; // invalidate any chain already in flight
  scheduleLogPoll(state.logPollGen, 0);
}

function stopLogPolling() {
  state.logPollGen++; // invalidate any chain already in flight
  if (state.logTimer) {
    clearTimeout(state.logTimer);
    state.logTimer = null;
  }
}

document.addEventListener('visibilitychange', () => {
  if (document.hidden) stopLogPolling();
  else if (state.tab === 'sync') startLogPolling();
});

function renderSync(root) {
  heading(root, 'Sync', 'Choose which orders to check, then follow the run in the local log.');
  const hMeta = headlessMeta();
  const form = currentSyncForm();
  const runActive = state.syncNowBusy || !!(hMeta && hMeta.running);

  // --- GUIDANCE (§18.4): amber-bordered box when the last run errored. ---
  // v1.8.8 (§26.3): dismiss (×) control — per-session, like the stale banner.
  const g = hMeta && hMeta.guidance;
  if (g && g.message && !state.guidanceDismissed) {
    const box = el('div', 'guidance-box');
    box.id = 'guidanceBox';
    const gHead = el('div', 'g-head');
    gHead.appendChild(el('div', 'g-msg', String(g.message)));
    const gDismiss = el('button', 'g-dismiss', '×');
    gDismiss.type = 'button';
    gDismiss.id = 'guidanceDismiss';
    gDismiss.title = 'Dismiss for this session';
    gDismiss.setAttribute('aria-label', 'Dismiss guidance');
    gDismiss.addEventListener('click', () => {
      state.guidanceDismissed = true;
      box.remove();
    });
    gHead.appendChild(gDismiss);
    box.appendChild(gHead);
    if (Array.isArray(g.steps) && g.steps.length) {
      const ol = el('ol');
      for (const s of g.steps) ol.appendChild(el('li', null, String(s)));
      box.appendChild(ol);
    }
    root.appendChild(box);
  }

  // --- CONTROLS panel ---
  const ctl = el('div', 'panel');
  ctl.id = 'syncControls';
  ctl.appendChild(el('h2', null, 'Controls'));

  const modeRow = el('div', 'ctl-row');
  modeRow.setAttribute('role', 'radiogroup');
  modeRow.setAttribute('aria-label', 'Sync mode');
  modeRow.appendChild(el('span', 'field-label', 'Mode'));
  for (const [val, label] of [['quick', 'Quick — skip completed'], ['catchup', 'Catch-up — only new orders'], ['full', 'Full']]) {
    const lab = el('label', 'radio-opt');
    const radio = el('input');
    radio.type = 'radio';
    radio.name = 'syncMode';
    radio.value = val;
    radio.checked = form.mode === val;
    radio.addEventListener('change', () => { form.mode = val; });
    lab.appendChild(radio);
    const [name, purpose] = label.split(' — ');
    const field = el('span');
    field.append(el('strong', null, name), el('small', null, purpose || 'all orders'));
    lab.appendChild(field);
    modeRow.appendChild(lab);
  }
  ctl.appendChild(modeRow);

  const numRow = el('div', 'ctl-row');
  const numField = (label, key, hint) => {
    const wrap = el('label', 'ctl-field');
    wrap.appendChild(el('span', 'field-label', label));
    const inp = el('input', 'num-input');
    inp.type = 'number';
    inp.min = '0';
    inp.required = true;
    inp.step = '1';
    inp.value = String(form[key]);
    inp.title = hint;
    inp.id = 'sync-' + key;
    // v1.9.0: commit on EVERY keystroke, not just blur — a blur-only change
    // event is lost when a re-render lands between typing and clicking, which
    // made an edited 0 silently revert to the previous value at submit time.
    inp.addEventListener('input', () => {
      const n = parseInt(inp.value, 10);
      form[key] = (Number.isInteger(n) && n > 0) ? n : 0;
    });
    wrap.appendChild(inp);
    return wrap;
  };
  numRow.appendChild(numField('Max orders (0 = all)', 'maxOrders', '0 = all orders'));
  numRow.appendChild(numField('Time budget, sec (0 = none)', 'timeBudgetSec', '0 = no time budget'));
  ctl.appendChild(numRow);

  const refRow = el('div', 'ctl-row');
  refRow.setAttribute('role', 'group');
  refRow.setAttribute('aria-label', 'Refresh');
  refRow.appendChild(el('span', 'field-label', 'Refresh'));
  for (const [key, label] of [['prices', 'Prices'], ['votes', 'Review status + votes'], ['details', 'Details']]) {
    const lab = el('label', 'check-opt');
    const cb = el('input');
    cb.type = 'checkbox';
    cb.checked = form.refresh[key];
    cb.id = 'sync-refresh-' + key;
    cb.addEventListener('change', () => { form.refresh[key] = cb.checked; });
    lab.appendChild(cb);
    lab.appendChild(document.createTextNode(label));
    refRow.appendChild(lab);
  }
  ctl.appendChild(refRow);

  const actions = el('div', 'actions');
  if (runActive) {
    // §17.3 behavior, also on the SYNC tab: STOP SYNC while a run is active.
    const stopBtn = el('button', 'quiet-link danger', 'Stop sync');
    stopBtn.type = 'button';
    stopBtn.id = 'syncTabStopBtn';
    stopBtn.addEventListener('click', stopSync);
    actions.appendChild(stopBtn);
  } else {
    // v1.8.2 (§22.2): while the login-block gate is active, both triggers
    // are disabled with explaining titles and an amber hint replaces the
    // idle button row.
    const loginBlocked = !!(hMeta && hMeta.loginBlocked);
    const startBtn = el('button', 'btn primary', state.syncNowBusy ? 'Syncing…' : 'Start sync');
    startBtn.type = 'button';
    startBtn.id = 'startSyncBtn';
    startBtn.disabled = loginBlocked || state.syncNowBusy || state.reviewCheckBusy;
    if (loginBlocked) startBtn.title = 'Choose Set up login on Overview first';
    startBtn.addEventListener('click', () => {
      // v1.9.0 belt: re-read the live inputs at submit time, so even an
      // event-ordering oddity can never send a stale number.
      for (const key of ['maxOrders', 'timeBudgetSec']) {
        const live = document.getElementById('sync-' + key);
        if (live) {
          if (!live.reportValidity()) return;
          const n = live.valueAsNumber;
          form[key] = (Number.isInteger(n) && n > 0) ? n : 0;
        }
      }
      syncNow({
        mode: form.mode,
        maxOrders: form.maxOrders,
        timeBudgetSec: form.timeBudgetSec,
        refresh: {
          prices: form.refresh.prices,
          votes: form.refresh.votes,
          details: form.refresh.details
        }
      });
    });
    actions.appendChild(startBtn);

    const rcBtn = el('button', 'btn');
    rcBtn.type = 'button';
    rcBtn.id = 'reviewCheckBtn';
    // Both labels size the same grid cell, even when the longer one wraps.
    const ready = el('span', null, 'Review check now');
    const busy = el('span', null, 'Checking…');
    (state.reviewCheckBusy ? ready : busy).inert = true;
    rcBtn.append(ready, busy);
    rcBtn.disabled = loginBlocked || state.reviewCheckBusy || state.syncNowBusy;
    if (loginBlocked) rcBtn.title = 'Choose Set up login on Overview first';
    rcBtn.addEventListener('click', reviewCheckNow);
    actions.appendChild(rcBtn);

    if (loginBlocked) {
      const hint = el('span', 'login-block-hint', 'Choose Set up login on Overview first.');
      hint.id = 'loginBlockHint';
      actions.appendChild(hint);
    }
  }
  ctl.appendChild(actions);
  root.appendChild(ctl);

  // --- RUN STATUS + HISTORY panel ---
  const stPanel = el('div', 'panel');
  stPanel.id = 'runStatusPanel';
  stPanel.appendChild(el('h2', null, 'Background sync')); // v1.7.2 (§20.6)
  const statusLine = el('div', 'run-status');
  if (hMeta && hMeta.running) {
    statusLine.appendChild(el('span', 'pill amber', 'Running'));
    const mode = hMeta.lastOptions && hMeta.lastOptions.mode
      ? String(hMeta.lastOptions.mode).toUpperCase() : 'FULL';
    let line = mode + ' mode';
    const startMs = (typeof hMeta.runStartedAt === 'number') ? hMeta.runStartedAt
      : (hMeta.runStartedAt ? Date.parse(hMeta.runStartedAt) : null);
    if (startMs && !isNaN(startMs)) line += ' · started ' + relTime(startMs);
    statusLine.appendChild(document.createTextNode(line));
  } else {
    statusLine.appendChild(el('span', 'pill grey', 'Idle'));
    const lastMs = headlessLastRunMs(hMeta);
    statusLine.appendChild(document.createTextNode(lastMs ? 'last run ' + relTime(lastMs) : 'no runs yet'));
  }
  stPanel.appendChild(statusLine);

  // v1.7.2 (§20.6): quiet browser-sync freshness line under the headless
  // status — distinguishes the extension-driven sync from headless runs.
  const lastBrowserSyncMs = state.data && typeof state.data.lastSyncAt === 'number'
    ? state.data.lastSyncAt : null;
  stPanel.appendChild(el('div', 'manifest',
    'Archive updated · ' + (lastBrowserSyncMs ? relTime(lastBrowserSyncMs) : 'never')));

  stPanel.appendChild(el('h2', null, 'History'));
  const hist = hMeta && Array.isArray(hMeta.history) ? hMeta.history.slice(0, 20) : [];
  if (!hist.length) {
    stPanel.appendChild(el('p', 'empty', 'No runs recorded yet.'));
  } else {
    const table = el('table', 'sync-hist');
    const thead = el('thead');
    const htr = el('tr');
    for (const h of ['Time', 'Result', 'Orders', 'Duration']) htr.appendChild(el('th', null, h));
    thead.appendChild(htr);
    table.appendChild(thead);
    const tbody = el('tbody');
    for (const run of hist) {
      const tr = el('tr');
      tr.appendChild(el('td', null, run && run.t ? relTime(run.t) : 'unknown'));
      const ok = run && run.result === 'ok';
      const cancelled = run && run.result === 'cancelled';
      const resTd = el('td', ok ? 'hist-ok' : cancelled ? 'hist-cancelled' : 'hist-error',
        ok ? 'OK' : cancelled ? 'CANCELLED' : 'ERROR');
      if (!ok && !cancelled && run && run.error) resTd.title = String(run.error);
      tr.appendChild(resTd);
      tr.appendChild(el('td', null, String(Number(run && run.ordersSynced) || 0)));
      tr.appendChild(el('td', null, Math.round((Number(run && run.durationMs) || 0) / 1000) + 's'));
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    stPanel.appendChild(table);
  }
  root.appendChild(stPanel);

  // --- LIVE LOG panel ---
  const logPanel = el('div', 'panel');
  logPanel.id = 'liveLogPanel';
  logPanel.appendChild(el('h2', null, 'Live log'));
  const bar = el('div', 'logbar');
  const pauseBtn = el('button', 'chip' + (state.logPaused ? ' active' : ''),
    state.logPaused ? 'Resume' : 'Pause');
  pauseBtn.type = 'button';
  pauseBtn.id = 'logPauseBtn';
  pauseBtn.addEventListener('click', () => {
    state.logPaused = !state.logPaused;
    pauseBtn.classList.toggle('active', state.logPaused);
    pauseBtn.textContent = state.logPaused ? 'Resume' : 'Pause';
  });
  bar.appendChild(pauseBtn);
  const clearBtn = el('button', 'chip', 'Clear view');
  clearBtn.type = 'button';
  clearBtn.id = 'logClearBtn';
  clearBtn.addEventListener('click', async () => {
    if (!await confirmDestructive('Clear this view?', 'This hides the lines in this view. The log on disk is kept.', 'Clear view')) return;
    state.logLines = [];
    const b = document.getElementById('logBox');
    if (b) b.textContent = '';
  });
  bar.appendChild(clearBtn);

  // v1.8.8 (§26.3): COPY — copies the currently visible log text to the
  // clipboard; transient COPIED label state (chips render uppercase).
  const copyLogBtn = el('button', 'chip', 'Copy');
  copyLogBtn.type = 'button';
  copyLogBtn.id = 'logCopyBtn';
  enableCopy(copyLogBtn, () => {
    const b = document.getElementById('logBox');
    const parts = [];
    if (b) {
      for (const n of b.querySelectorAll('.logline')) {
        if (n.classList.contains('logplaceholder')) continue; // not log text
        const lt = n.querySelector('.lt');
        const body = lt ? n.textContent.slice(lt.textContent.length) : n.textContent;
        parts.push((lt ? lt.textContent + ' ' : '') + body);
      }
    }
    return parts.join('\n');
  });
  bar.appendChild(copyLogBtn);

  // v1.8.8 (§26.3): CLEAR — empties the SERVER ring buffer via
  // POST /api/logs/clear and clears the local view. The polling cursor is
  // left untouched (monotonic), so the poller never refetches old lines —
  // only lines logged after the clear stream in.
  const clearServerBtn = el('button', 'chip', 'Clear log');
  clearServerBtn.type = 'button';
  clearServerBtn.id = 'logClearServerBtn';
  clearServerBtn.title = 'Clear the server log buffer and this view';
  clearServerBtn.addEventListener('click', async () => {
    const ok = await confirmDestructive(
      'Clear server logs?',
      'This empties the server log ring buffer and clears this view. New log lines will continue streaming in.',
      'Clear logs'
    );
    if (!ok) return;
    clearServerBtn.disabled = true;
    try {
      const res = await fetch('/api/logs/clear', { method: 'POST' });
      if (!res.ok) {
        showNotice('Could not clear the log (HTTP ' + res.status + ')');
      } else {
        state.logLines = [];
        const b = document.getElementById('logBox');
        if (b) b.textContent = '';
      }
    } catch (e) {
      showNotice('Could not clear the log (' + e.message + ')');
    } finally {
      clearServerBtn.disabled = false;
    }
  });
  bar.appendChild(clearServerBtn);
  bar.appendChild(el('span', 'spacer'));
  bar.appendChild(el('span', 'manifest', 'Polls only while this tab is visible'));
  logPanel.appendChild(bar);

  const box = el('div', 'logbox');
  box.id = 'logBox';
  box.setAttribute('aria-label', 'Sync log');
  box.setAttribute('role', 'region');
  box.tabIndex = 0;
  if (state.logLines.length) {
    for (const l of state.logLines) box.appendChild(renderLogLine(l));
  } else {
    box.appendChild(el('div', 'logline logplaceholder', 'Waiting for log lines…'));
  }
  box.addEventListener('scroll', () => {
    state.logPinned = box.scrollTop + box.clientHeight >= box.scrollHeight - 20;
  });
  logPanel.appendChild(box);
  root.appendChild(logPanel);
  requestAnimationFrame(() => { if (state.logPinned) box.scrollTop = box.scrollHeight; });

  // --- GEMINI USAGE panel (hidden without an API key) ---
  const gem = state.data && state.data.gemini;
  if (state.data && state.data.geminiConfigured !== false &&
      gem && Number.isInteger(gem.used) && Number.isInteger(gem.limit) && gem.limit > 0) {
    const p = el('div', 'panel');
    p.id = 'geminiPanel';
    p.appendChild(el('h2', null, 'Gemini usage'));
    const gemNum = el('div', 'gem-num', gem.used + ' / ' + gem.limit);
    gemNum.id = 'gemNum';
    p.appendChild(gemNum);
    const track = el('div', 'gem-track');
    const fill = el('div', 'gem-fill');
    fill.id = 'gemFill';
    const pct = Math.min(100, Math.max(0, (gem.used / gem.limit) * 100));
    if (pct >= 80) fill.classList.add('warn');
    fill.style.width = pct.toFixed(1) + '%';
    track.appendChild(fill);
    p.appendChild(track);
    p.appendChild(el('div', 'gem-sub', 'Resets at midnight'));
    root.appendChild(p);
  }

  startLogPolling();
}

// ---------------------------------------------------------------------------
// Tabs, search, theme toggle, boot
// ---------------------------------------------------------------------------

// v1.4.0: sync freshness — dismissible amber banner (all tabs) when stale,
// quiet topbar label when fresh. Dismissal is per-session (memory only).
function renderSyncFreshness() {
  const label = document.getElementById('syncLabel');
  const banner = document.getElementById('syncBanner');
  const d = state.data || {};
  const hasData = (d.orders || []).length > 0;
  const last = typeof d.lastSyncAt === 'number' ? d.lastSyncAt : null;
  const remindDays = Number(d.syncReminderDays) || 7;
  const days = last == null ? null : Math.floor((Date.now() - last) / 86400000);
  const stale = last == null ? hasData : days > remindDays;

  if (stale && !state.bannerDismissed) {
    banner.textContent = '';
    const msg = last == null
      ? 'No recent updates. Run the extension from your Amazon order history to refresh these notes.'
      : 'Archive last updated ' + days + (days === 1 ? ' day' : ' days') + ' ago. Run the extension from your Amazon order history to refresh these notes.';
    banner.appendChild(el('span', null, msg));
    const dismiss = el('button', 'linkbtn dismiss', 'Dismiss');
    dismiss.type = 'button';
    dismiss.addEventListener('click', () => {
      state.bannerDismissed = true;
      banner.hidden = true;
    });
    banner.appendChild(dismiss);
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }

  if (!stale && last != null) {
    label.textContent = days <= 0 ? 'Updated today' : 'Updated ' + days + 'd ago';
    label.hidden = false;
  } else {
    label.hidden = true;
  }
}

function renderAll() {
  if (!state.data) return;
  // v1.8.7 (§25.2): every full render (tab/search/data change) resets
  // the Needs Review batch window; LOAD MORE bypasses renderAll entirely.
  state.reviewLimit = REVIEW_BATCH;
  document.getElementById('ver').textContent = 'v' + (state.data.version || document.getElementById('ver').textContent.slice(1));
  renderSyncFreshness();

  // v1.8.0 (§21.1): flagged reviewMissing items count toward the tab badge —
  // they are listed on the Needs Review tab too. v1.8.8 (§26.2): beyond-cutoff
  // items are excluded — the badge counts only within-cutoff items (posted
  // items are never beyondCutoff, so reviewMissing is unaffected).
  const pending = state.data.orders.reduce(
    (s, o) => s + o.items.filter(i => (!i.posted && !i.beyondCutoff) || i.reviewMissing).length, 0);
  const count = document.getElementById('reviewCount');
  count.textContent = String(pending);
  count.classList.toggle('zero', pending === 0);

  const panels = {
    overview: document.getElementById('panel-overview'),
    orders: document.getElementById('panel-orders'),
    sync: document.getElementById('panel-sync'),
    review: document.getElementById('panel-review')
  };
  for (const [name, panel] of Object.entries(panels)) {
    panel.hidden = name !== state.tab;
    panel.textContent = '';
  }
  if (state.tab === 'overview') renderOverview(panels.overview);
  else if (state.tab === 'orders') renderOrders(panels.orders);
  else if (state.tab === 'sync') renderSync(panels.sync);
  else renderReview(panels.review);

  for (const btn of document.querySelectorAll('#tabs .tab')) {
    const active = btn.dataset.tab === state.tab;
    btn.classList.toggle('active', active);
    if (active) btn.setAttribute('aria-current', 'page');
    else btn.removeAttribute('aria-current');
  }

  // v1.7.0: the log poller only lives on the SYNC tab.
  if (state.tab !== 'sync') stopLogPolling();
}

// v1.7.0: #/tab hash routing (boot + tab clicks); keeps deep links working.
const KNOWN_TABS = ['overview', 'orders', 'sync', 'review'];
function tabFromHash() {
  const m = String(location.hash || '').match(/^#\/(\w+)/);
  return (m && KNOWN_TABS.includes(m[1])) ? m[1] : null;
}

const searchInput = document.getElementById('search');
// Keep rendering immediate even when rapid tab changes would exceed the
// browser's history limit. Only the last selection needs a shareable URL.
let historyTimer;
let lastRouteChange = -Infinity;
function updateRoute() {
  const hash = '#/' + state.tab;
  if (location.hash === hash) return;
  history.replaceState(null, '', hash);
  lastRouteChange = performance.now();
}

function navigate(tab, query = '') {
  state.tab = tab;
  state.query = query;
  searchInput.value = query;
  renderAll();
  document.querySelector('.scroll-region').scrollTop = 0;
  clearTimeout(historyTimer);
  const wait = 125 - (performance.now() - lastRouteChange);
  if (wait > 0) historyTimer = setTimeout(updateRoute, wait);
  else updateRoute();
}

document.getElementById('tabs').addEventListener('click', e => {
  const btn = e.target.closest('.tab');
  if (btn) navigate(btn.dataset.tab);
});
document.querySelector('.brand').addEventListener('click', e => {
  if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  navigate('overview');
});
window.addEventListener('hashchange', () => {
  const t = tabFromHash();
  if (t && t !== state.tab) navigate(t);
});
searchInput.addEventListener('input', () => navigate('orders', searchInput.value));
document.addEventListener('keydown', e => {
  if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey || document.querySelector('dialog[open]')) return;
  const active = document.activeElement;
  if (e.key === '/' && !active.isContentEditable && !/^(INPUT|TEXTAREA|SELECT)$/.test(active.tagName)) {
    e.preventDefault();
    searchInput.focus();
    searchInput.select();
  } else if (e.key === 'Escape' && active === searchInput) {
    e.preventDefault();
    if (state.query) navigate('orders');
    else searchInput.blur();
  }
});

// Theme toggle: Matte Dark LX 263 default, opt-in Alabaster Day LX 512, persisted in localStorage.
const themeBtn = document.getElementById('themeToggle');
const THEME_KEY = 'rfs-theme';
let themeMode = 'dark';
try {
  const saved = localStorage.getItem(THEME_KEY) || localStorage.getItem('aos-theme');
  if (saved === 'light') themeMode = 'light';
} catch { /* storage blocked */ }

function applyTheme(mode) {
  const isLight = mode === 'light';
  if (isLight) {
    document.documentElement.setAttribute('data-theme', 'light');
  } else {
    document.documentElement.removeAttribute('data-theme');
  }
  const cs = document.querySelector('meta[name="color-scheme"]');
  const tc = document.querySelector('meta[name="theme-color"]');
  if (cs) cs.content = isLight ? 'light' : 'dark';
  if (tc) tc.content = isLight ? '#F5F7F9' : '#050507';
  themeBtn.title = isLight ? 'Switch to dark theme' : 'Switch to light theme';
  themeBtn.setAttribute('aria-label', themeBtn.title);
}

themeBtn.addEventListener('click', (ev) => {
  themeMode = themeMode === 'light' ? 'dark' : 'light';
  try { localStorage.setItem(THEME_KEY, themeMode); } catch { /* storage blocked */ }
  const reduce = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  if (!document.startViewTransition || reduce) {
    applyTheme(themeMode);
    return;
  }
  const r = ev.currentTarget.getBoundingClientRect();
  const x = r.left + r.width / 2;
  const y = r.top + r.height / 2;
  const end = Math.hypot(Math.max(x, window.innerWidth - x), Math.max(y, window.innerHeight - y));
  const vt = document.startViewTransition(() => applyTheme(themeMode));
  const animated = vt.ready.then(() => {
    document.documentElement.animate(
      { clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${end}px at ${x}px ${y}px)`] },
      { duration: 480, easing: 'cubic-bezier(0.16, 1, 0.3, 1)', pseudoElement: '::view-transition-new(root)' }
    );
  });
  Promise.allSettled([animated, vt.updateCallbackDone, vt.finished]);
});
window.addEventListener('storage', (e) => {
  if (e.key === THEME_KEY) {
    themeMode = e.newValue === 'light' ? 'light' : 'dark';
    applyTheme(themeMode);
  }
});
applyTheme(themeMode);

// v1.7.0: honor a #/tab deep link on first load.
const bootTab = tabFromHash();
if (bootTab) state.tab = bootTab;

load();
