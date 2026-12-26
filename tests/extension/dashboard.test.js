// Behaviour tests for the dashboard's review drafts.
//
// server/dashboard.js runs in a page built with jsdom, with invented orders in
// place of the server's reply. Nothing here reaches a server.
//
//   npm ci --prefix tests/extension
//   node --test tests/extension/dashboard.test.js
//
// Skips where jsdom is not installed, except in CI.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';

const read = name => fs.readFileSync(new URL(name, import.meta.url), 'utf8');
const PAGE = read('../../server/dashboard.html');
const SCRIPT = read('../../server/dashboard.js');

let jsdom = null;
try {
    jsdom = await import('jsdom');
} catch (e) {
    if (process.env.CI || !/^Cannot find package 'jsdom'/.test(e.message)) throw e;
}
const SKIP = jsdom ? false : 'run npm ci --prefix tests/extension first';

const settle = async () => { for (let i = 0; i < 20; i++) await new Promise(resolve => setImmediate(resolve)); };

const draft = (asin, more = {}) => ({
    asin, name: `Item ${asin}`, brand: 'Acme', price: '$5', helpfulVotes: 0, tone: '', rating: '', draftRating: '', url: '', image: null,
    reviewed: false, hasDraft: true, posted: false, reviewTitle: 'A title', reviewText: 'Some words.', repeatCount: 1, ...more
});

// Open the Reviews tab on one order holding `items`. `sent` collects the POST requests.
// `saved` is the answer to a save and `more` goes into the answer that lists the orders.
async function reviews(items, { saved = {}, failure = '', more = {} } = {}) {
    const order = { orderId: '111-0000000-0000001', date: 'August 1, 2026', total: '$5', status: 'Delivered', shipTo: 'T', path: 'x.md', modified: 1, items };
    const sent = [];
    const errors = [];
    const virtualConsole = new jsdom.VirtualConsole();
    virtualConsole.on('jsdomError', e => { if (!/^Not implemented/.test(e.message)) errors.push(e.message); });
    const { window } = new jsdom.JSDOM(PAGE, { url: 'http://127.0.0.1:27483/#/review', runScripts: 'outside-only', virtualConsole });
    window.fetch = async (path, options = {}) => {
        const body = options.body ? JSON.parse(options.body) : null;
        if (body) sent.push({ path, ...body });
        if (failure && body) return { ok: false, status: 500, json: async () => ({ error: failure }) };
        const json = path.startsWith('/api/orders') ? { version: '0', generatedAt: 0, orders: [order], priceDrops: [], missingReviews: [], ...more }
            : path === '/api/save-review' ? { ok: true, item_name: '', ...saved }
            : path === '/api/regenerate-review' ? { ok: true, title: 'New title', text: 'New words.', rating: body.rating, tone: 'balanced', fallback: false }
                : { ok: true, lines: [], next: 0 };
        return { ok: true, status: 200, json: async () => JSON.parse(JSON.stringify(json)) };
    };
    // Not in jsdom.
    window.requestAnimationFrame = fn => setImmediate(fn);
    window.Element.prototype.scrollIntoView = () => {};
    // Every question is answered with yes.
    window.HTMLDialogElement.prototype.showModal = function () {
        this.returnValue = 'ok';
        this.dispatchEvent(new window.Event('close'));
    };
    window.eval(SCRIPT);
    await settle();
    const cards = [...window.document.querySelectorAll('#panel-review .review-card')];
    return { window, sent, errors, cards, panel: window.document.getElementById('panel-review') };
}

const lit = card => card.querySelectorAll('.star.on').length;
const checked = card => card.querySelectorAll('.star[aria-checked=true]').length;
const press = async (card, name) => {
    [...card.querySelectorAll('button')].find(b => b.textContent.startsWith(name)).click();
    await settle();
};

test('the review link opens the configured store', { skip: SKIP }, async () => {
    for (const [more, host] of [[{}, 'www.amazon.com'], [{ marketplace: 'amazon.co.uk' }, 'www.amazon.co.uk']]) {
        const { cards: [card] } = await reviews([draft('B0FAKE0000')], { more });
        const link = [...card.querySelectorAll('a')].find(a => a.textContent === 'Leave review on Amazon');
        assert.equal(link.href, `https://${host}/review/create-review?asin=B0FAKE0000`);
    }
});

test('a draft without a rating shows no stars and saves none', { skip: SKIP }, async () => {
    const { cards: [card], sent, errors } = await reviews([draft('B0FAKE0001')]);
    assert.deepEqual([lit(card), checked(card)], [0, 0]);
    assert.equal(card.querySelectorAll('.star[tabindex="0"]').length, 1, 'the stars can still be reached with the keyboard');
    await press(card, 'Save draft');
    assert.deepEqual(sent.map(s => [s.path, s.asin, s.rating]), [['/api/save-review', 'B0FAKE0001', null]]);
    assert.deepEqual(errors, []);
});

test('regenerating asks for a rating first and then uses it', { skip: SKIP }, async () => {
    const { window, cards: [card], sent } = await reviews([draft('B0FAKE0001')]);
    await press(card, 'Regenerate');
    assert.deepEqual(sent, []);
    assert.equal(card.querySelector('.studio-status').textContent, 'Choose a star rating first.');
    assert.equal(window.document.activeElement, card.querySelector('.star'));

    card.querySelectorAll('.star')[2].click();
    assert.deepEqual([lit(card), checked(card)], [3, 1]);
    await press(card, 'Regenerate');
    assert.deepEqual(sent.map(s => [s.path, s.rating]), [['/api/regenerate-review', 3]]);
    assert.equal(card.querySelector('.review-input').value, 'New words.');
});

test('a rating in the note is shown and kept', { skip: SKIP }, async () => {
    const { cards: [card], sent } = await reviews([draft('B0FAKE0001', { draftRating: '2' })]);
    assert.deepEqual([lit(card), checked(card)], [2, 1]);
    await press(card, 'Save draft');
    assert.equal(sent[0].rating, 2);
});

test('a review that is not clear in the note is not shown, and the card says why', { skip: SKIP }, async () => {
    const { cards: [card] } = await reviews([draft('B0FAKE0001', { hasDraft: false, reviewTitle: '', reviewText: '', unclear: true })]);
    const words = card.querySelector('textarea');
    assert.equal(words.value, '');
    assert.match(words.placeholder, /^The note does not say clearly where this review begins and ends\./);
});

// The line that says why Amazon's form stays empty, or '' when it is not shown.
const unedited = card => { const note = card.querySelector('.unedited'); return note.hidden ? '' : note.textContent; };

test('an unedited draft says why it does not reach Amazon, until it is edited', { skip: SKIP }, async () => {
    const { cards: [app, own] } = await reviews([draft('B0FAKE0001', { unedited: true }), draft('B0FAKE0002')]);
    assert.match(unedited(app), /leaves Amazon’s form empty.*Change at least one word/);
    assert.equal(unedited(own), '');
    app.querySelector('.review-input').value = 'My words.';
    await press(app, 'Save draft');
    assert.equal(unedited(app), '');
    own.querySelectorAll('.star')[2].click();
    await press(own, 'Regenerate');
    assert.match(unedited(own), /Change at least one word/, 'a new draft is unedited');
});

test('saving a draft unchanged does not clear the line', { skip: SKIP }, async () => {
    const { cards: [card] } = await reviews([draft('B0FAKE0001', { unedited: true })], { saved: { unedited: true } });
    await press(card, 'Save draft');
    assert.match(unedited(card), /Change at least one word/);
});

test('a problem with the record of drafts is shown, and so is a refused draft', { skip: SKIP }, async () => {
    const { panel, cards: [card] } = await reviews([draft('B0FAKE0001', { draftRating: '3' })],
        { failure: 'No draft was written. The record is in use.', more: { draftProblem: 'The app cannot tell which reviews you have edited.' } });
    assert.match(panel.querySelector('.missing-notice').textContent, /cannot tell which reviews/);
    await press(card, 'Regenerate');
    assert.match(card.querySelector('.studio-status').textContent, /No draft was written\. The record is in use\./);
});

test('when a note cannot be changed, the page says why', { skip: SKIP }, async () => {
    const failure = 'Order-7-1.md was not changed, because it is not clear which product "### Lamp" belongs to.';
    const { window, cards: [card] } = await reviews([draft('B0FAKE0001')], { failure });
    await press(card, 'Save draft');
    assert.equal(card.querySelector('.studio-status').textContent, `Save failed (${failure})`);
    await press(card, 'Mark posted');
    assert.equal(window.document.getElementById('error').textContent, `Could not update the note (${failure})`);

    window.fetch = async () => { throw new TypeError('Failed to fetch'); };
    await press(card, 'Save draft');
    assert.match(card.querySelector('.studio-status').textContent, /the app does not answer/);
});

test('a bulk regenerate never makes up a rating', { skip: SKIP }, async () => {
    const { panel, cards, sent } = await reviews([draft('B0FAKE0001', { draftRating: '2' }), draft('B0FAKE0002')]);
    for (const card of cards) card.querySelector('.selbox').click();
    const bar = panel.querySelector('.bulk-bar');
    await press(bar, 'Regenerate');
    assert.deepEqual(sent, []);
    assert.equal(bar.querySelector('.bulk-progress').textContent, 'Choose a rating first: 1 of 2 selected has none.');

    cards[1].querySelector('.selbox').click();
    await press(panel.querySelector('.bulk-bar'), 'Regenerate');
    assert.deepEqual(sent.map(s => [s.asin, s.rating]), [['B0FAKE0001', 2]], 'the rating in the note is used');
});
