'use strict';

const $ = id => document.getElementById(id);
const server = 'http://127.0.0.1:27483';
const manifest = chrome.runtime.getManifest();
$('ver').textContent = 'v' + manifest.version;

function applyTheme(light) {
    if (light) document.documentElement.dataset.theme = 'light';
    else delete document.documentElement.dataset.theme;
    document.querySelector('meta[name="color-scheme"]').content = light ? 'light' : 'dark';
    $('theme').title = light ? 'Switch to dark theme' : 'Switch to light theme';
    $('theme').setAttribute('aria-label', $('theme').title);
}

try {
    applyTheme(localStorage.getItem('rfs-theme') === 'light');
} catch {
    applyTheme(false);
}
$('theme').addEventListener('click', () => {
    const light = document.documentElement.dataset.theme !== 'light';
    applyTheme(light);
    try { localStorage.setItem('rfs-theme', light ? 'light' : 'dark'); } catch { /* session only */ }
});

function appendLog(message) {
    if (typeof message !== 'string' || !message.trim()) return;
    const output = $('logOutput');
    const follow = output.scrollHeight - output.scrollTop - output.clientHeight < 12;
    const line = document.createElement('div');
    line.className = 'log-item';
    line.textContent = message;
    output.appendChild(line);
    while (output.childElementCount > 200) output.firstElementChild.remove();
    $('copyLogBtn').disabled = false;
    if (follow) output.scrollTop = output.scrollHeight;
}

// Only these full content-script messages signal completion. A product name
// or a progress message can also contain the word "complete".
function isEndOfRunLine(log) {
    const text = String(log == null ? '' : log)
        .replace(/^\[\d{1,2}:\d{2}:\d{2}(?:\s?[AP]M)?\]\s*/i, '');
    return text === 'Sync stopped by user.'
        || text === 'Sync operation finished on current page.'
        || text === 'No more history found. Auto-sync complete!'
        || text === 'Sync complete'
        || text.startsWith('[Headless] Pass complete;');
}

const domains = manifest.host_permissions.filter(p => p.startsWith('https://*.'))
    .map(p => p.slice('https://*.'.length).split('/')[0]);
function isAmazonOrdersUrl(url) {
    try {
        const { protocol, hostname, pathname } = new URL(url);
        return protocol === 'https:' &&
            domains.some(d => hostname === d || hostname.endsWith('.' + d)) &&
            /\/(?:your-orders|order-history)(?:\/|$)/.test(pathname);
    } catch {
        return false;
    }
}

let tabId;
let operation = 0;
let running = false;
let archiveRequest = 0;

function showState(label, hint, tone, action) {
    const wasActive = running;
    running = action === 'stop';
    $('statusBadge').dataset.state = tone;
    $('statusBadge').textContent = label;
    $('hint').textContent = hint;
    $('busy').hidden = !running;
    $('syncBtn').hidden = $('autoSyncBtn').hidden = action !== 'start';
    $('stopSyncBtn').hidden = !running;
    $('stopSyncBtn').disabled = false;
    $('retry').hidden = action !== 'retry';
    if (wasActive && action === 'start') $('syncBtn').focus({ preventScroll: true });
}

function ready() {
    showState('Ready', 'Save this page or continue through the rest of your order history.', 'ok', 'start');
}

function active(auto) {
    showState('Syncing', auto ? 'Saving this page and the pages that follow.' :
        'Saving orders from this page to your notes.', 'busy', 'stop');
}

function unreachable() {
    showState('Reload tab', 'Reload your Amazon order history, then open the extension again.', 'warn', 'retry');
}

// The popup never needs the contents of an order, an address or a file path.
async function archive() {
    const request = ++archiveRequest;
    try {
        const r = await fetch(server + '/api/archive-summary', { cache: 'no-store', signal: AbortSignal.timeout(5000) });
        if (request !== archiveRequest) return false;
        if (r.status === 404) {
            // Older servers have no summary route. Their sync API is compatible.
            $('count').textContent = 'Connected';
            $('lastSync').textContent = 'Earlier app version';
        } else {
            if (!r.ok) throw new Error('App unavailable');
            const data = await r.json();
            if (request !== archiveRequest) return false;
            if (!Number.isInteger(data.count) || data.count < 0) throw new Error('Invalid summary');
            $('count').textContent = data.count.toLocaleString() + (data.count === 1 ? ' order' : ' orders');
            $('lastSync').textContent = Number.isFinite(data.modified)
                ? 'Updated ' + new Date(data.modified).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })
                : 'No saved orders yet';
        }
        $('dashboard').hidden = false;
        return true;
    } catch {
        if (request !== archiveRequest) return false;
        $('count').textContent = 'Offline';
        $('lastSync').textContent = 'App unavailable';
        $('dashboard').hidden = true;
        return false;
    }
}

async function check() {
    const token = ++operation;
    showState('Checking', 'Checking the open tab and the local app…', '', '');
    $('logOutput').replaceChildren();
    $('copyLogBtn').disabled = true;
    tabId = undefined;
    const connection = archive();
    let tab, response, messageFailed = false;
    try {
        [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
        if (isAmazonOrdersUrl(tab?.url) && Number.isInteger(tab.id)) {
            tabId = tab.id;
            response = await chrome.tabs.sendMessage(tabId, { action: 'check_auto_sync_state' });
            if (Array.isArray(response?.logs)) response.logs.slice(-200).forEach(appendLog);
        }
    } catch {
        messageFailed = true;
    }
    const online = await connection;
    if (operation !== token) return;
    if (response?.isAutoSyncing || response?.syncRunning || response?.isSyncing) {
        active(!!response.isAutoSyncing);
    } else if (!online) {
        showState('Offline', 'Start Amazon Order Sync on this computer, then check again.', 'warn', 'retry');
    } else if (messageFailed) {
        unreachable();
    } else if (tabId === undefined) {
        showState('Choose a tab', 'On Amazon, open Your Orders. Select dates and reopen this extension.', 'warn', 'retry');
    } else {
        ready();
    }
}

function finish(stopped = false) {
    if (!running) return;
    ++operation;
    showState(stopped ? 'Stopped' : 'Finished', stopped
        ? 'Sync stopped. Orders already saved are still in your archive.'
        : 'Check the activity log for saved orders and any errors.', stopped ? 'warn' : 'ok', 'start');
    archive();
}

chrome.runtime.onMessage.addListener((request, sender) => {
    if (tabId === undefined || sender.tab?.id !== tabId || sender.id !== chrome.runtime.id) return;
    if (request.action === 'status_update') {
        appendLog(request.log);
        if (isEndOfRunLine(request.log)) finish(request.log.endsWith('Sync stopped by user.'));
    } else if (request.action === 'sync_complete') {
        finish();
    }
});

async function send(action) {
    if (tabId === undefined) return;
    const token = ++operation;
    const stopping = action === 'stop_auto_sync';
    const auto = action === 'start_auto_sync';
    if (stopping) {
        $('stopSyncBtn').disabled = true;
        $('hint').textContent = 'Requesting a stop…';
    } else {
        active(auto);
        $('stopSyncBtn').focus({ preventScroll: true });
    }
    try {
        const result = await chrome.tabs.sendMessage(tabId, { action });
        if (token !== operation) return;
        if (result?.success === false) {
            appendLog(result.error);
            if (stopping) {
                $('hint').textContent = 'Could not stop the run. Try again.';
                $('stopSyncBtn').disabled = false;
            } else {
                showState('Sync failed', 'Check the activity log and try again.', 'error', 'start');
            }
        } else if (stopping || !auto) {
            finish(stopping);
        }
    } catch {
        if (token !== operation) return;
        // A multi-page run can replace the tab document while its message
        // is in flight. Read the new content script's explicit state.
        if (auto || stopping) await check();
        else unreachable();
    }
}

$('retry').addEventListener('click', async () => {
    await check();
    // Retry is hidden during the check. Restore keyboard focus unless the
    // user moved elsewhere while the local app was responding.
    if (document.activeElement === document.body || document.activeElement === $('retry')) {
        document.querySelector('.buttons button:not([hidden]):enabled')?.focus({ preventScroll: true });
    }
});
$('syncBtn').addEventListener('click', () => send('trigger_sync'));
$('autoSyncBtn').addEventListener('click', () => send('start_auto_sync'));
$('stopSyncBtn').addEventListener('click', () => send('stop_auto_sync'));
let reset;
$('copyLogBtn').addEventListener('click', async () => {
    const label = $('copyLogBtn').querySelector('span');
    clearTimeout(reset);
    try {
        const text = Array.from($('logOutput').children, line => line.textContent).join('\n');
        await navigator.clipboard.writeText(text);
        label.textContent = 'Copied';
    } catch {
        label.textContent = 'Copy failed';
        $('logOutput').focus();
    }
    reset = setTimeout(() => { label.textContent = 'Copy log'; }, 2200);
});

check();
