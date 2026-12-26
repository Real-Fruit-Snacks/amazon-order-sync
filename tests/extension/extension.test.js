// Behaviour tests for the browser extension.
//
// Each test loads browser-extension/content.js into a page built with jsdom and
// checks what it reads and what it sends to the local server. The pages are made
// up (pages/ and the strings below) and hold only the structure the extension
// looks for. They catch a change that breaks the extension. They cannot show that
// Amazon still serves pages like these.
//
// Nothing leaves the process: fetch, the local server and the clock are all
// stand-ins, so waits of several seconds pass at once.
//
//   npm ci --prefix tests/extension
//   node --test tests/extension/extension.test.js

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const read = name => fs.readFileSync(new URL(name, import.meta.url), 'utf8');
const CONTENT = new vm.Script(read('../../browser-extension/content.js'), { filename: 'content.js' });
const BACKGROUND = new vm.Script(read('../../browser-extension/background.js'), { filename: 'background.js' });
const POPUP = new vm.Script(read('../../browser-extension/popup.js'), { filename: 'popup.js' });
const MANIFEST = JSON.parse(read('../../browser-extension/manifest.json'));
const ORDERS = read('pages/orders.html');
const PRODUCT = read('pages/product.html');
const REVIEW_FORM = read('pages/review-form.html');

// jsdom comes from npm. The offline dev kit has no copy, so there the tests skip.
// CI always installs it, and a missing copy is a failure. So is a broken one.
let jsdom = null;
try {
    jsdom = await import('jsdom');
} catch (e) {
    if (process.env.CI || !/^Cannot find package 'jsdom'/.test(e.message)) throw e;
}
const SKIP = jsdom ? false : 'run npm ci --prefix tests/extension first';

const ORIGIN = 'https://www.amazon.com';
const ORDERS_URL = ORIGIN + '/your-orders/orders';
const REVIEW_URL = ORIGIN + '/review/create-review?asin=B0FAKE0001';

const turn = () => new Promise(resolve => setImmediate(resolve));

// Timers that fire in order as soon as the page has nothing else to do.
class Clock {
    now = Date.parse('2026-08-10T12:00:00Z');
    timers = new Map();
    waits = [];
    nextId = 1;

    add(fn, ms, every) {
        const id = this.nextId++;
        const wait = Math.max(0, Number(ms) || 0);
        this.timers.set(id, { fn, at: this.now + wait, every: every ? Math.max(1, wait) : 0 });
        return id;
    }

    // Run timers until done() holds, for at most `minutes` of page time.
    async run(done, minutes = 30) {
        const end = this.now + minutes * 60_000;
        for (;;) {
            for (let i = 0; i < 10; i++) await turn();
            if (done()) return;
            const [id, t] = [...this.timers].sort((a, b) => a[1].at - b[1].at)[0] || [];
            if (!t || t.at > end) throw new Error('the page went quiet before the expected result');
            if (t.at > this.now) this.waits.push(t.at - this.now);
            this.now = Math.max(this.now, t.at);
            if (t.every) t.at = this.now + t.every;
            else this.timers.delete(id);
            t.fn();
        }
    }

    // Let `seconds` of page time pass.
    async pass(seconds) {
        let over = false;
        this.add(() => { over = true; }, seconds * 1000);
        await this.run(() => over);
    }
}

// Open a page with the content script in it. `server` maps an API path to a reply
// (or a function of the request), `pages` maps a path on Amazon to its HTML.
function open(url, html, { server = {}, pages = {}, session = {} } = {}) {
    const clock = new Clock();
    const virtualConsole = new jsdom.VirtualConsole();
    const navigations = [];
    virtualConsole.on('jsdomError', e => { navigations.push(e.message); });
    const dom = new jsdom.JSDOM(html, { url, runScripts: 'outside-only', virtualConsole });
    const { window } = dom;
    for (const [k, v] of Object.entries(session)) window.sessionStorage.setItem(k, v);

    const calls = [];     // requests to the local server
    const fetched = [];   // pages requested from Amazon
    const listeners = [];
    const replies = {
        '/api/check': { complete: false, exists: false },
        '/api/sync': { success: true },
        '/api/run-options': { options: {} },
        '/api/headless-run': { active: true },
        ...server
    };
    const answer = msg => {
        const target = new URL(msg.path, 'http://127.0.0.1');
        const call = { method: msg.method, path: target.pathname, query: Object.fromEntries(target.searchParams),
            body: msg.body === undefined ? undefined : JSON.parse(msg.body) };
        calls.push(call);
        let reply = replies[target.pathname];
        if (typeof reply === 'function') reply = reply(call);
        if (reply instanceof Error) return { error: reply.message };
        if (reply === undefined) reply = { status: 200, json: { ok: true } };
        if (!('json' in reply)) reply = { status: 200, json: reply };
        return { status: reply.status, text: JSON.stringify(reply.json) };
    };
    window.chrome = {
        runtime: {
            lastError: undefined,
            sendMessage(msg, callback) {
                if (msg.aos !== 'fetch') return Promise.resolve();
                const reply = answer(msg);
                setImmediate(() => callback(reply));
                return undefined;
            },
            onMessage: { addListener: fn => listeners.push(fn) }
        }
    };
    window.fetch = async target => {
        const { pathname, search } = new URL(target, url);
        fetched.push(pathname + search);
        const page = pages[pathname + search] ?? pages[pathname];
        return { ok: page !== undefined, status: page === undefined ? 404 : 200, text: async () => page ?? '' };
    };
    window.setTimeout = (fn, ms) => clock.add(fn, ms, false);
    window.setInterval = (fn, ms) => clock.add(fn, ms, true);
    window.clearTimeout = window.clearInterval = id => { clock.timers.delete(id); };
    const context = dom.getInternalVMContext();
    vm.runInContext('(now => { Date.now = now; })', context)(() => clock.now);
    CONTENT.runInContext(context);

    const page = {
        window, clock, calls, fetched, navigations,
        document: window.document,
        // A name declared in content.js.
        get: expression => vm.runInContext(expression, context),
        // What the popup does: send a message and wait for the reply.
        async send(action) {
            let reply;
            listeners[0]({ action }, {}, r => { reply = r; });
            await clock.run(() => reply !== undefined);
            return JSON.parse(JSON.stringify(reply));
        },
        sent: path => calls.filter(c => c.path === path).map(c => c.body ?? c.query),
        logs: () => [...page.get('syncLogs')].join('\n')
    };
    return page;
}

// Run a content.js function that waits, and return its result as plain data.
async function call(page, expression) {
    let result;
    let error;
    page.get(expression).then(r => { result = { value: r }; }, e => { error = e; });
    await page.clock.run(() => result || error);
    if (error) throw error;
    return result.value == null ? result.value : JSON.parse(JSON.stringify(result.value));
}

const reviewPage = (title, text, stars, extra = '') => `<!DOCTYPE html><title>Create Review</title><form>
<input type="radio" name="rating" value="${stars}" checked>
<input name="reviewTitle" value="${title}"><textarea name="reviewText">${text}</textarea></form>${extra}`;

// ---------------------------------------------------------------------------
// Order cards
// ---------------------------------------------------------------------------

test('an order card becomes one order with its items', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS, {
        pages: {
            '/dp/B0FAKE0001': PRODUCT,
            '/gp/product/B0FAKE0002': PRODUCT.replace('Visit the Acme Store', 'Brand: Paperworks'),
            '/review/create-review': REVIEW_FORM
        }
    });
    assert.deepEqual(await page.send('trigger_sync'), { success: true });

    const [order, second, ...rest] = page.sent('/api/sync');
    assert.equal(rest.length, 0, 'the card without an order number is skipped');
    assert.match(page.logs(), /Could not find order ID\. Skipping/);

    assert.equal(order.order_id, '111-1111111-1111111');
    assert.equal(order.date, 'August 1, 2026');
    assert.equal(order.total, '$42.50');
    assert.equal(order.status, 'Delivered August 3');
    assert.equal(order.ship_to, 'Alex Doe', 'the hidden street address stays out');
    assert.deepEqual(order.items.map(i => i.asin), ['B0FAKE0001', 'B0FAKE0002'], 'one item for each product, however many links it has');

    const [cable, notebook] = order.items;
    assert.equal(cable.name, 'USB-C Cable 2m');
    assert.equal(cable.link, ORIGIN + '/dp/B0FAKE0001', 'tracking parameters are dropped');
    assert.equal(cable.image, 'https://images.example/cable.jpg');
    assert.equal(cable.brand, 'Acme');
    assert.equal(cable.listing_price, '$11.25');
    assert.equal(cable.is_reviewed, false);
    assert.equal(cable.review_rating, '');
    assert.equal(notebook.name, 'Paper Notebook');
    assert.equal(notebook.brand, 'Paperworks');
    assert.equal(notebook.image, '');

    // A date or total the extension cannot read is left empty, never guessed.
    assert.equal(second.order_id, '222-2222222-2222222');
    assert.equal(second.date, '');
    assert.equal(second.total, '');
    assert.equal(second.ship_to, 'Sam Doe');
    assert.equal(second.status, 'Unknown');
    assert.deepEqual(second.items, []);
});

test('a product whose picture has no text goes by its number', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS.replace(/alt="[^"]*"/, 'alt=" "'), { pages: { '/dp/B0FAKE0001': PRODUCT, '/gp/product/B0FAKE0002': PRODUCT } });
    await page.send('trigger_sync');
    assert.equal(page.sent('/api/sync')[0].items[0].name, 'Product B0FAKE0001');
});

test('a review found on Amazon comes back with the order', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS, {
        pages: {
            '/dp/B0FAKE0001': PRODUCT,
            '/gp/product/B0FAKE0002': PRODUCT,
            '/review/create-review?asin=B0FAKE0001': reviewPage('Long enough', 'Reaches the sofa.', 4, '<p>12 people found this helpful</p>'),
            '/review/create-review?asin=B0FAKE0002': REVIEW_FORM
        }
    });
    await page.send('trigger_sync');
    const [cable, notebook] = page.sent('/api/sync')[0].items;
    assert.equal(cable.is_reviewed, true);
    assert.deepEqual([cable.review_rating, cable.review_title, cable.review_text, cable.helpful_votes],
        ['4', 'Long enough', 'Reaches the sofa.', 12]);
    assert.equal(notebook.is_reviewed, false, 'an empty form is not a review');
    assert.ok(!('helpful_votes' in notebook));
});

test('orders and products the archive already has are not read again', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS, {
        server: {
            '/api/check': ({ query }) => query.order_id.startsWith('222')
                ? { complete: true, exists: true }
                : { complete: false, exists: true, existingItems: {
                    B0FAKE0001: { brand: 'Kept', current_price: '$1.00', features: '- kept', alreadyPosted: true },
                    B0FAKE0002: { brand: 'Unknown', current_price: 'Unknown', features: '', alreadyPosted: false }
                } }
        },
        pages: { '/gp/product/B0FAKE0002': PRODUCT, '/review/create-review': REVIEW_FORM }
    });
    await page.send('trigger_sync');
    const orders = page.sent('/api/sync');
    assert.deepEqual(orders.map(o => o.order_id), ['111-1111111-1111111'], 'a complete order is skipped');
    assert.equal(orders[0].items[0].brand, 'Kept');
    assert.equal(orders[0].items[0].is_reviewed, true, 'a posted review stays posted');
    assert.ok(!page.fetched.some(u => u.includes('B0FAKE0001')), 'nothing about the stored product is requested');
});

test('a product page that cannot be read leaves the fields unknown', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS, { pages: { '/review/create-review': REVIEW_FORM } });
    await page.send('trigger_sync');
    const [cable] = page.sent('/api/sync')[0].items;
    assert.equal(cable.brand, 'Unknown');
    assert.equal(cable.current_price, 'Unknown');
    assert.ok(!('listing_price' in cable));
    assert.ok(!('top_reviews' in cable));
});

test('a second start is ignored and Stop ends the pass', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS, { pages: { '/dp/B0FAKE0001': PRODUCT, '/review/create-review': REVIEW_FORM } });
    const first = page.send('trigger_sync');
    assert.equal(page.get('isSyncing'), true);
    assert.equal(await call(page, 'extractAndSyncOrders(false)'), 0);
    assert.match(page.logs(), /already running/);
    await page.send('stop_auto_sync');
    await first;
    assert.equal(page.get('isSyncing'), false, 'a later sync can start');
    assert.equal(page.sent('/api/sync').length, 0);
});

test('sync all pages goes to the next page, then finishes on the last one', { skip: SKIP }, async () => {
    const complete = { '/api/check': { complete: true, exists: true } };
    const page = open(ORDERS_URL, ORDERS, { server: complete });
    await page.send('start_auto_sync');
    assert.equal(page.window.sessionStorage.getItem('amazon_sync_auto'), 'true');
    assert.equal(page.navigations.length, 1, 'the next link is followed');

    const last = open(ORDERS_URL, ORDERS.replace(/<ul class="a-pagination">[\s\S]*?<\/ul>/, ''), {
        server: complete, session: { amazon_sync_auto: 'true' }
    });
    await last.clock.run(() => last.logs().includes('Auto-sync complete!'));
    assert.equal(last.window.sessionStorage.getItem('amazon_sync_auto'), null);
    assert.equal(last.navigations.length, 0);
});

// ---------------------------------------------------------------------------
// Product pages
// ---------------------------------------------------------------------------

test('a product page gives brand, price, features and three reviews', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, '', { pages: { '/dp/B0FAKE0001': PRODUCT.replace('LONG', 'x'.repeat(600)) } });
    assert.deepEqual(await call(page, `fetchProductDetails('${ORIGIN}/dp/B0FAKE0001')`), {
        brand: 'Acme',
        current_price: '$11.25',
        features: 'Braided nylon\n- 60 W charging',
        top_reviews: ['Reaches the sofa.', 'x'.repeat(500), 'Third opinion.']
    });
    assert.deepEqual(await call(page, `fetchProductDetails('${ORIGIN}/dp/MISSING000')`), null);
});

// ---------------------------------------------------------------------------
// The review form
// ---------------------------------------------------------------------------

const FORMS = {
    'form fields': [reviewPage('My title', 'My words.', 3), { rating: '3', title: 'My title', text: 'My words.' }],
    'a star class instead of a radio button': [
        '<span class="ryp-star-rating-selected star-2"></span><input id="scarface-review-title-label" value="T"><textarea id="scarface-review-text-card">B</textarea>',
        { rating: '2', title: 'T', text: 'B' }],
    'page data': [
        '<div id="app"></div><script type="application/json">{"initialRating": 5, "initialTitle": "Say \\"hi\\"", "initialBody": "One\\nTwo", "helpfulVotes": 7}</script>',
        { rating: '5', title: 'Say "hi"', text: 'One\nTwo', helpful_votes: 7 }],
    'one helpful vote': [reviewPage('T', 'B', 1, '<p>One person found this helpful</p>'), { rating: '1', title: 'T', text: 'B', helpful_votes: 1 }],
    'an empty form': [REVIEW_FORM, { rating: 'Unknown', title: 'Unknown', text: 'Unknown' }]
};
for (const [name, [html, expected]] of Object.entries(FORMS)) {
    test(`review form: ${name}`, { skip: SKIP }, async () => {
        const fetched = open(ORDERS_URL, '', { pages: { '/review/create-review': html } });
        assert.deepEqual(await call(fetched, `fetchReviewDetailsOnce('B0FAKE0001')`), expected);
        // The scheduled review check reads the same form in the open page.
        const live = open(ORDERS_URL, html);
        assert.deepEqual(JSON.parse(live.get('JSON.stringify(readLiveReviewForm())')), { helpful_votes: null, ...expected });
    });
}

test('review form: data on the review-your-purchases page', { skip: SKIP }, async () => {
    const html = '<script>window.P = {}; window.P.initialPageState = {"reviewForm":{"rating":4,"title":"Kept","text":"Still good."}};</script>';
    const page = open(ORDERS_URL, '', { pages: { '/review/create-review': html } });
    assert.deepEqual(await call(page, `fetchReviewDetailsOnce('B0FAKE0001')`), { rating: '4', title: 'Kept', text: 'Still good.' });
});

test('an unclear review page is tried once more', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, '', { pages: { '/review/create-review': REVIEW_FORM } });
    assert.equal((await call(page, `fetchReviewDetails('B0FAKE0001')`)).title, 'Unknown');
    assert.equal(page.fetched.length, 2);
    const clear = open(ORDERS_URL, '', { pages: { '/review/create-review': reviewPage('T', 'B', 4) } });
    await call(clear, `fetchReviewDetails('B0FAKE0001')`);
    assert.equal(clear.fetched.length, 1);
});

test('a captcha or an error page is not mistaken for an empty form', { skip: SKIP }, () => {
    const state = html => open(ORDERS_URL, html).get('classifyReviewPageState()');
    assert.equal(state(REVIEW_FORM), 'loaded');
    assert.equal(state('<form action="/errors/validateCaptcha"><input name="answer"></form>'), 'captcha');
    assert.equal(state('<form action="/check"><input id="captchacharacters"></form>'), 'captcha');
    assert.equal(state('<p>Enter the characters you see below to continue shopping with us today.</p>'), 'captcha');
    assert.equal(state('<title>Page Not Found</title><p>Sorry, the address you entered does not work on our site any more.</p>'), 'error');
    assert.equal(state('<p>Oops</p>'), 'error');
});

// ---------------------------------------------------------------------------
// Filling the review form from a saved draft
// ---------------------------------------------------------------------------

function clicks(page) {
    const clicked = [];
    for (const b of page.document.querySelectorAll('button')) b.addEventListener('click', () => clicked.push(b.dataset.hook));
    return clicked;
}

test('a saved draft fills the review form without submitting it', { skip: SKIP }, async () => {
    const page = open(REVIEW_URL, REVIEW_FORM, {
        server: { '/api/get-review': { title: 'Long enough', text: 'Reaches the sofa.', rating: 4 } }
    });
    const clicked = clicks(page);
    const events = [];
    page.document.addEventListener('input', e => events.push(e.target.name));
    let submitted = false;
    page.document.querySelector('form').addEventListener('submit', () => { submitted = true; });
    await page.clock.pass(12);
    assert.deepEqual(page.sent('/api/get-review'), [{ asin: 'B0FAKE0001' }]);
    assert.equal(page.document.querySelector('[name=reviewTitle]').value, 'Long enough');
    assert.equal(page.document.querySelector('[name=reviewText]').value, 'Reaches the sofa.');
    assert.deepEqual(events, ['reviewTitle', 'reviewText'], 'the page hears about the new values');
    assert.deepEqual(clicked, ['ryp-star-rating-4']);
    assert.equal(submitted, false);
});

test('a draft without a rating leaves the stars alone', { skip: SKIP }, async () => {
    const page = open(REVIEW_URL, REVIEW_FORM, {
        server: { '/api/get-review': { title: 'Long enough', text: 'Reaches the sofa.', rating: '' } }
    });
    const clicked = clicks(page);
    await page.clock.pass(12);
    assert.equal(page.document.querySelector('[name=reviewText]').value, 'Reaches the sofa.');
    assert.deepEqual(clicked, []);
});

test('the form stays empty when there is no draft to use', { skip: SKIP }, async () => {
    const page = open(REVIEW_URL, REVIEW_FORM, {
        server: { '/api/get-review': { status: 404, json: { error: 'This draft has not been edited yet.' } } }
    });
    const clicked = clicks(page);
    await page.clock.pass(12);
    assert.match(page.logs(), /This draft has not been edited yet\./, 'and says why');
    assert.equal(page.document.querySelector('[name=reviewTitle]').value, '');
    assert.equal(page.document.querySelector('[name=reviewText]').value, '');
    assert.deepEqual(clicked, []);
});

// ---------------------------------------------------------------------------
// Scheduled runs
// ---------------------------------------------------------------------------

test('a scheduled run saves the page and reports how many orders it sent', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL + '#aos-autosync-1786363200000', ORDERS.replace(/<ul class="a-pagination">[\s\S]*?<\/ul>/, ''), {
        server: { '/api/sync': ({ body }) => body.order_id.startsWith('222') ? { status: 500, json: { error: 'disk full' } } : { success: true } },
        pages: { '/dp/B0FAKE0001': PRODUCT, '/gp/product/B0FAKE0002': PRODUCT, '/review/create-review': REVIEW_FORM }
    });
    await page.clock.run(() => page.sent('/api/headless-complete').length > 0);
    assert.deepEqual(page.sent('/api/headless-complete'), [{ ok: true, processed: 1 }], 'an order the server refused does not count');
    assert.ok(page.sent('/api/client-log').flatMap(b => b.lines).some(l => l.includes('Processing Order 111-1111111-1111111')));
    assert.match(page.logs(), /Failed to sync Order 222.*\(HTTP status 500\)\. disk full/, 'and the log says why');
});

test('a scheduled run keeps its count and its limits across pages', { skip: SKIP }, async () => {
    const hash = '#aos-autosync-1786363200000';
    const page = open(ORDERS_URL + hash, ORDERS, {
        server: { '/api/check': ({ query }) => ({ complete: query.order_id.startsWith('111'), exists: true }) }
    });
    await page.clock.run(() => page.navigations.length > 0);
    const stored = page.window.sessionStorage.getItem('aos_headless_sync');
    const state = JSON.parse(stored);
    assert.deepEqual([state.token, state.sentCount, state.pageNum], ['1786363200000', 1, 2]);
    assert.equal(page.sent('/api/headless-complete').length, 0, 'the run is not over yet');

    const next = open(ORDERS_URL + '?startIndex=10' + hash, ORDERS, {
        server: { '/api/run-options': { options: { maxOrders: 2, refresh: { prices: false, details: false, votes: false } } } },
        session: { aos_headless_sync: stored }
    });
    await next.clock.run(() => next.sent('/api/headless-complete').length > 0);
    assert.deepEqual(next.sent('/api/headless-complete'), [{ ok: true, processed: 2 }]);
    assert.equal(next.sent('/api/sync').length, 1, 'the limit counts the first page too');
    assert.equal(next.fetched.length, 0, 'refresh options that are off request nothing');
});

test('a link to a scheduled run the app did not start does nothing', { skip: SKIP }, async () => {
    const pages = [
        [ORDERS_URL + '#aos-autosync-1786363200000', ORDERS],
        [ORDERS_URL + '#aos-autosync', ORDERS],
        [REVIEW_URL + '#aos-reviewcheck-1786363200000', REVIEW_FORM],
        [ORIGIN + '/review/review-your-purchases#aos-reviewcheck-1786363200000', REVIEW_FORM],
        [ORIGIN + '/ap/signin?openid=x#aos-autosync-1786363200000', '<form name="signIn"></form>']
    ];
    for (const [url, html] of pages) {
        const page = open(url, html, { server: { '/api/headless-run': { active: false } } });
        await page.clock.pass(60);
        const token = url.includes('1786363200000') ? '1786363200000' : '';
        assert.deepEqual(page.calls.map(c => [c.path, c.query.token]), [['/api/headless-run', token]], url);
        assert.deepEqual(page.fetched, [], url);
    }
});

test('a scheduled run starts once the app confirms it, and with an app from before the check', { skip: SKIP }, async () => {
    const url = ORDERS_URL + '#aos-autosync-1786363200000';
    let asked = 0;
    const slow = open(url, '', { server: { '/api/headless-run': () => ++asked < 3 ? new Error('no answer') : { active: true } } });
    await slow.clock.run(() => slow.sent('/api/headless-complete').length > 0);
    assert.equal(asked, 3);
    const older = open(url, '', { server: { '/api/headless-run': { status: 404, json: { error: 'Not found' } } } });
    await older.clock.run(() => older.sent('/api/headless-complete').length > 0);
    const offline = open(url, '', { server: { '/api/headless-run': new Error('no answer') } });
    await offline.clock.pass(60);
    assert.ok(offline.calls.every(c => c.path === '/api/headless-run'));
});

test('a scheduled run stops at a sign-in page', { skip: SKIP }, async () => {
    const expired = { ok: false, error: 'login-required' };
    const wall = open(ORDERS_URL + '#aos-autosync-1786363200000', '<form name="signIn"><input id="ap_email"></form>');
    await wall.clock.run(() => wall.sent('/api/headless-complete').length > 0);
    assert.deepEqual(wall.sent('/api/headless-complete'), [expired]);
    assert.equal(wall.sent('/api/sync').length, 0);

    const redirected = open(ORIGIN + '/ap/signin?openid=x#aos-autosync-1786363200000', '<form name="signIn"></form>');
    await redirected.clock.run(() => redirected.sent('/api/headless-complete').length > 0);
    assert.deepEqual(redirected.sent('/api/headless-complete'), [expired]);
});

test('a review check reports the form, never fills it, and moves on', { skip: SKIP }, async () => {
    const hash = '#aos-reviewcheck-1786363200000';
    const page = open(REVIEW_URL + hash, REVIEW_FORM, {
        server: {
            '/api/get-review': { title: 'Draft', text: 'Draft text', rating: 5 },
            '/api/review-check-queue': { asins: ['B0FAKE0001', 'B0FAKE0002'] }
        }
    });
    await page.clock.run(() => page.navigations.length > 0);
    const [result] = page.sent('/api/review-check-result');
    assert.equal(result.asin, 'B0FAKE0001');
    assert.equal(result.reviewed, false);
    assert.equal(result.page_state, 'loaded');
    assert.equal(page.sent('/api/get-review').length, 0);
    assert.equal(page.document.querySelector('[name=reviewText]').value, '');

    const last = open(REVIEW_URL.replace('0001', '0002') + hash, reviewPage('Kept', 'Still good.', 4), {
        server: { '/api/review-check-queue': { asins: ['B0FAKE0001', 'B0FAKE0002'] } },
        session: { aos_reviewcheck_run: '1786363200000', aos_reviewcheck_processed: '["B0FAKE0001"]' }
    });
    await last.clock.run(() => last.sent('/api/headless-complete').length > 0);
    assert.deepEqual(last.sent('/api/review-check-result').map(r => [r.asin, r.reviewed, r.title, r.rating]), [['B0FAKE0002', true, 'Kept', '4']]);
    assert.deepEqual(last.sent('/api/headless-complete'), [{ ok: true, processed: 2 }]);
});

test('normal browsing never contacts the server or changes the page', { skip: SKIP }, async () => {
    const page = open(ORDERS_URL, ORDERS);
    await page.clock.run(() => page.clock.timers.size === 0);
    assert.deepEqual(page.calls, []);
    assert.deepEqual(page.fetched, []);
});

// ---------------------------------------------------------------------------
// Where the extension runs
// ---------------------------------------------------------------------------

const STORES = ['com', 'co.uk', 'de', 'ca', 'fr', 'it', 'es', 'co.jp', 'com.au'].map(d => 'https://www.amazon.' + d);
const ORDER_PAGES = ['/your-orders', '/your-orders/orders?timeFilter=year-2026', '/gp/css/order-history?ref=nav',
    '/gp/your-account/order-history', '/-/en/gp/css/order-history'];
const OTHER_PAGES = ['/', '/dp/B0FAKE0001', '/gp/cart/view.html', '/gp/buy/spc/handlers/display.html', '/hz/wishlist/ls'];

// Chrome's rules: a script runs where one match pattern and one include glob fit.
function runsOn(url) {
    const escape = s => s.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    const glob = s => new RegExp('^' + escape(s).replace(/\*/g, '.*').replace(/\?/g, '.') + '$');
    const pattern = s => {
        const [, scheme, host, path] = s.match(/^([^:]+):\/\/([^/]+)(\/.*)$/);
        const where = host.startsWith('*.') ? '([^/]+\\.)?' + escape(host.slice(2)) : escape(host);
        return new RegExp(`^${escape(scheme)}://${where}${escape(path).replace(/\*/g, '.*')}$`);
    };
    return MANIFEST.content_scripts.some(s =>
        s.matches.some(m => pattern(m).test(url)) && s.include_globs.some(g => glob(g).test(url)));
}

test('the content script runs on order, review and sign-in pages of every store only', () => {
    for (const store of STORES) {
        for (const path of [...ORDER_PAGES, '/review/create-review?asin=B0FAKE0001', '/review/review-your-purchases?asin=B0FAKE0001', '/ap/signin?openid=x']) {
            assert.ok(runsOn(store + path), store + path);
            assert.ok(!runsOn(store.replace('https:', 'http:') + path), 'plain http: ' + store + path);
        }
        for (const path of OTHER_PAGES) assert.ok(!runsOn(store + path), store + path);
    }
    assert.ok(runsOn('https://amazon.com/your-orders'));
    assert.ok(!runsOn('https://www.amazon.evil.example/your-orders'));
    assert.ok(!runsOn('https://notamazon.com/your-orders'));
    assert.deepEqual(MANIFEST.permissions, ['activeTab']);
    assert.ok(MANIFEST.host_permissions.every(p => p.startsWith('https://*.amazon.') || p === 'http://127.0.0.1:27483/*'));
});

test('the popup offers a sync on the order pages of every store', { skip: SKIP }, async () => {
    const dom = new jsdom.JSDOM(read('../../browser-extension/popup.html'), { url: 'https://extension.example/popup.html', runScripts: 'outside-only' });
    let url = '';
    dom.window.chrome = {
        runtime: { id: 'this-extension', getManifest: () => MANIFEST, onMessage: { addListener() {} } },
        tabs: { query: async () => [{ id: 1, url }], sendMessage: async () => ({ logs: [] }) }
    };
    dom.window.fetch = async () => ({ ok: true, status: 200, json: async () => ({ count: 2, modified: null }) });
    const context = dom.getInternalVMContext();
    POPUP.runInContext(context);
    const status = async address => {
        url = address;
        await vm.runInContext('check()', context);
        return dom.window.document.getElementById('statusBadge').textContent;
    };
    for (const store of STORES) {
        for (const path of ORDER_PAGES) assert.equal(await status(store + path), 'Ready', store + path);
        assert.equal(await status(store + '/dp/B0FAKE0001'), 'Choose a tab', store);
    }
    assert.equal(await status('https://www.amazon.evil.example/your-orders'), 'Choose a tab');
    dom.window.close();
});

// ---------------------------------------------------------------------------
// The service worker
// ---------------------------------------------------------------------------

function worker() {
    const requests = [];
    let listener;
    const context = vm.createContext({
        chrome: { runtime: { id: 'this-extension', onMessage: { addListener: fn => { listener = fn; } } } },
        fetch: async (url, init) => { requests.push([url, init.method, init.body]); return { status: 200, text: async () => '{}' }; }
    });
    BACKGROUND.runInContext(context);
    return { requests, ask: (msg, id = 'this-extension') => new Promise(resolve => {
        if (listener(msg, { id }, resolve) !== true) setImmediate(() => resolve('refused'));
    }) };
}

test('every image and font the popup names is in the extension', () => {
    const named = ['popup.css', 'rfs.css', 'rfs-components.css'].flatMap(css =>
        [...read(`../../browser-extension/${css}`).matchAll(/url\(["']?([^"')?#]+)/g)].map(m => m[1]).filter(u => !u.startsWith('data:')));
    assert.ok(named.includes('afterglow-dark.webp') && named.includes('afterglow-light.webp'), named.join(' '));
    for (const file of new Set(named)) assert.ok(fs.existsSync(new URL(`../../browser-extension/${file}`, import.meta.url)), file);
});

test('the service worker forwards this extension to the local API and nothing else', async () => {
    const { requests, ask } = worker();
    assert.equal((await ask({ aos: 'fetch', path: '/api/check?order_id=1', method: 'GET' })).status, 200);
    assert.equal((await ask({ aos: 'fetch', path: '/api/sync', method: 'POST', body: '{"a":1}' })).status, 200);
    assert.deepEqual(requests, [
        ['http://127.0.0.1:27483/api/check?order_id=1', 'GET', undefined],
        ['http://127.0.0.1:27483/api/sync', 'POST', '{"a":1}']
    ]);
    assert.equal(await ask({ aos: 'fetch', path: '/api/orders' }, 'another-extension'), 'refused');
    for (const path of ['/', '/ui/dashboard.js', '//evil.example/api/x', '/api/../secret', '@evil.example/api/x']) {
        assert.ok((await ask({ aos: 'fetch', path })).error, path);
    }
    assert.equal(requests.length, 2);
});
