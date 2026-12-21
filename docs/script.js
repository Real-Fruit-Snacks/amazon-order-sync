(() => {
'use strict';

const $ = selector => document.querySelector(selector);
const root = document.documentElement;
const themeButton = $('#theme');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');

function setTheme(name) {
  root.dataset.theme = name;
  $('[name=color-scheme]').content = name;
  updateScreen();
  $('[name=theme-color]').content = name === 'light' ? '#F5F7F9' : '#050507';
  themeButton.ariaLabel = themeButton.title = name === 'light' ? 'Use dark theme' : 'Use light theme';
}
let requestedTheme = root.dataset.theme;
themeButton.addEventListener('click', async () => {
  requestedTheme = requestedTheme === 'dark' ? 'light' : 'dark';
  const next = requestedTheme;
  try {
    localStorage.setItem('rfs-theme', next);
    localStorage.setItem('color-scheme', next);
  } catch {}
  if (reduced.matches || !document.startViewTransition) return setTheme(next);
  const rect = themeButton.getBoundingClientRect();
  const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
  const radius = Math.ceil(Math.hypot(Math.max(x, innerWidth-x), Math.max(y, innerHeight-y)));
  const transition = document.startViewTransition(() => setTheme(requestedTheme));
  try {
    await transition.ready;
    root.animate({clipPath: [0,radius].map(r => `circle(${r}px at ${x}px ${y}px)`)},
      {duration: 440, easing: 'ease-out', pseudoElement: '::view-transition-new(root)'});
  } catch { /* A second click can supersede the transition. */ }
});
window.addEventListener('storage', e => {
  if (['rfs-theme','color-scheme'].includes(e.key) && ['light','dark'].includes(e.newValue)) {
    requestedTheme = e.newValue;
    if (root.dataset.theme !== requestedTheme) setTheme(requestedTheme);
  }
});


const all = selector => [...document.querySelectorAll(selector)];
function press(group, button) {
  for (const choice of all(group)) choice.setAttribute('aria-pressed', String(choice === button));
}

const captions = {
  overview: ['Overview of the three sample orders. Together they cost $95.45.',
    'Overview groups spending by currency and shows recent activity.'],
  orders: ['Orders from October, September and August, with prices and review status.',
    'Orders groups purchases by month. Open a month to check an item or edit your review.']
};
// Hidden alternatives contribute their natural height, even with larger text
// or a narrower column. Only the current message is announced.
function reserveLines(id, lines) {
  const current = $(id);
  for (const line of lines) {
    const sample = document.createElement(current.localName);
    sample.textContent = line;
    sample.inert = true;
    current.parentElement.append(sample);
  }
}
reserveLines('#screen-caption', Object.values(captions).map(([, caption]) => caption));
function updateScreen() {
  const key = $('[data-screen][aria-pressed=true]').dataset.screen;
  const image = $('#dashboard');
  const src = `assets/dashboard-${key}-${root.dataset.theme}.webp`;
  if (image.getAttribute('src') !== src) image.src = src;
  $('#full').href = src;
  [image.alt, $('#screen-caption').textContent] = captions[key];
}
for (const button of all('[data-screen]')) {
  button.addEventListener('click', () => {
    press('[data-screen]', button);
    updateScreen();
  });
}
setTheme(root.dataset.theme);

const linux = /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent);
function showSetup(id) {
  press('[data-os]', $('#tab-' + id));
  for (const os of ['win', 'lin']) {
    $('#pane-' + os).inert = id !== os;
    $('[data-folder="' + os + '"]').inert = id !== os;
  }
}
for (const button of all('[data-os]')) button.addEventListener('click', () => showSetup(button.dataset.os));
function setupFromHash() {
  const match = /^#(?:pane|tab)-(lin|win)$/.exec(location.hash);
  if (match) showSetup(match[1]);
}
if (linux) {
  $('#primary').href = $('#pane-lin a').href;
  $('#primary span').textContent = 'Download for Linux';
}
showSetup(linux ? 'lin' : 'win');
setupFromHash();
window.addEventListener('hashchange', setupFromHash);

// Each pre contains the original Markdown, with a span for each source line.
const replay = $('#replay');
reserveLines('#trace-label', ['Trace fields', 'Stop trace']);
const status = $('#said');
const orders = all('.order');
let active = orders[0];
let timer;
const hints = {
  order_id: 'The order number also identifies the file.',
  date: 'The order date determines the year and month folders.',
  total: 'The total keeps the currency shown by Amazon.',
  status: 'The delivery status is stored in the note.',
  ship_to: 'The recipient appears in the ship_to field.',
  items: 'Each list follows the item order on the packing slip.'
};

const fieldPrompt = $('#said').textContent;
const selected = (button) => button.textContent + ' selected. Choose a field on the slip.';
reserveLines('#said', [fieldPrompt, ...Object.values(hints), ...Array.from(all('[data-order]'), selected)]);

function stopTrace() {
  clearTimeout(timer);
  timer = undefined;
  $('#trace-label').textContent = 'Trace fields';
  replay.removeAttribute('data-running');
}
function highlight(field) {
  for (const button of active.querySelectorAll('.sf')) {
    button.setAttribute('aria-pressed', String(button === field));
  }
  const key = field?.dataset.f;
  const note = active.querySelector('.note');
  for (const line of note.querySelectorAll('.ln')) {
    line.classList.toggle('mapped', line.dataset.f === key);
  }
  const first = note.querySelector('.mapped');
  // Keep visible matches in place. Returning to the header should show whole lines.
  if (!first) note.scrollTop = 0;
  else {
    const line = first.getBoundingClientRect();
    const box = note.getBoundingClientRect();
    if (line.top < box.top + 6 || line.bottom > box.bottom - 6) {
      note.scrollTop += line.top - box.top - 12;
    }
  }
  status.textContent = hints[key] || fieldPrompt;
}
for (const button of all('[data-order]')) {
  button.addEventListener('click', () => {
    stopTrace();
    press('[data-order]', button);
    active = orders[Number(button.dataset.order)];
    for (const order of orders) order.inert = order !== active;
    highlight(null);
    $('#save-note').href = 'samples/' + active.querySelector('.file-name').textContent;
    status.textContent = selected(button);
  });
}
for (const field of all('.sf')) {
  field.addEventListener('click', () => {
    stopTrace();
    highlight(field.getAttribute('aria-pressed') === 'true' ? null : field);
  });
}
replay.addEventListener('click', () => {
  if (timer !== undefined) return stopTrace();
  const fields = [...active.querySelectorAll('.sf')];
  let index = 0;
  function next() {
    highlight(fields[index++]);
    if (index === fields.length) return stopTrace();
    timer = setTimeout(next, 1350);
  }
  $('#trace-label').textContent = 'Stop trace';
  replay.setAttribute('data-running', '');
  next();
});
function motionPreference() {
  stopTrace();
  replay.hidden = reduced.matches;
}
motionPreference();
reduced.addEventListener('change', motionPreference);
document.addEventListener('visibilitychange', () => { if (document.hidden) stopTrace(); });

let messageTimeout;
let copyAttempt = 0;
async function copy(source, label, ending = '') {
  const attempt = ++copyAttempt;
  const message = document.createElement('div');
  try {
    await navigator.clipboard.writeText(source.textContent + ending);
    message.textContent = '[ok] ' + label + ' copied.';
    message.className = 'rfs-toast is-ok';
  } catch {
    if (attempt !== copyAttempt || source.closest('[inert]')) return;
    const selection = window.getSelection();
    selection.selectAllChildren(source);
    message.textContent = '[!] Use your browser to copy the selected text.';
    message.className = 'rfs-toast is-warn';
  }
  if (attempt !== copyAttempt) return;
  clearTimeout(messageTimeout);
  $('#rfs-toast').replaceChildren(message);
  messageTimeout = setTimeout(() => message.remove(), 4500);
}
$('#copy-note').addEventListener('click', () => copy(active.querySelector('.note code'), 'Markdown', '\n'));
for (const button of all('[data-copy]')) {
  button.addEventListener('click', () => copy(document.getElementById(button.dataset.copy), 'Command'));
}
})();
