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
themeButton.addEventListener('click', async () => {
  const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
  try {
    localStorage.setItem('rfs-theme', next);
    localStorage.setItem('color-scheme', next);
  } catch {}
  if (reduced.matches || !document.startViewTransition) return setTheme(next);
  const rect = themeButton.getBoundingClientRect();
  const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
  const radius = Math.ceil(Math.hypot(Math.max(x, innerWidth-x), Math.max(y, innerHeight-y)));
  const transition = document.startViewTransition(() => setTheme(next));
  try {
    await transition.ready;
    root.animate({clipPath: [0,radius].map(r => `circle(${r}px at ${x}px ${y}px)`)},
      {duration: 440, easing: 'ease-out', pseudoElement: '::view-transition-new(root)'});
  } catch { /* A second click can supersede the transition. */ }
});
window.addEventListener('storage', e => {
  if (['rfs-theme','color-scheme'].includes(e.key) && ['light','dark'].includes(e.newValue)
      && root.dataset.theme !== e.newValue) setTheme(e.newValue);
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
  $('#pane-win').hidden = id !== 'win';
  $('#pane-lin').hidden = id !== 'lin';
  const folder = document.createElement('code');
  folder.textContent = id === 'lin' ? '~/.local/share/amazon-order-sync/browser-extension' : 'browser-extension';
  $('#ext-folder').replaceChildren('Select ', folder, id === 'lin' ? '.' : ' in the extracted folder.');
}
for (const button of all('[data-os]')) button.addEventListener('click', () => showSetup(button.dataset.os));
function setupFromHash() {
  const match = /^#(?:pane|tab)-(lin|win)$/.exec(location.hash);
  if (match) showSetup(match[1]);
}
if (linux) {
  $('#primary').href = $('#pane-lin a').href;
  $('#primary span').textContent = 'Download for Linux';
  showSetup('lin');
}
setupFromHash();
window.addEventListener('hashchange', setupFromHash);

// Each pre contains the original Markdown, with a span for each source line.
const replay = $('#replay');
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

function stopTrace() {
  clearTimeout(timer);
  timer = undefined;
  replay.querySelector('span').textContent = 'Trace fields';
  replay.querySelector('use').setAttribute('href', 'rfs-icons.svg#rfs-i-play');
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
    if (line.top < box.top + 6 || line.bottom > box.bottom - 6) note.scrollTop = 0;
  }
  status.textContent = hints[key] || 'Select a field on the slip to trace its value.';
}
for (const button of all('[data-order]')) {
  button.addEventListener('click', () => {
    stopTrace();
    press('[data-order]', button);
    active = orders[Number(button.dataset.order)];
    for (const order of orders) order.hidden = order !== active;
    highlight(null);
    $('#save-note').href = 'samples/' + active.querySelector('.file-name').textContent;
    status.textContent = button.textContent + ' selected. Choose a field on the slip.';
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
  replay.querySelector('span').textContent = 'Stop trace';
  replay.querySelector('use').setAttribute('href', 'rfs-icons.svg#rfs-i-pause');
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
async function copy(source, label, ending = '') {
  const message = document.createElement('div');
  try {
    await navigator.clipboard.writeText(source.textContent + ending);
    message.textContent = '[ok] ' + label + ' copied.';
    message.className = 'rfs-toast is-ok';
  } catch {
    const selection = window.getSelection();
    selection.selectAllChildren(source);
    message.textContent = '[!] Copy unavailable. Use your browser to copy the selected text.';
    message.className = 'rfs-toast is-warn';
  }
  clearTimeout(messageTimeout);
  $('#rfs-toast').replaceChildren(message);
  messageTimeout = setTimeout(() => message.remove(), 4500);
}
$('#copy-note').addEventListener('click', () => copy(active.querySelector('.note code'), 'Markdown', '\n'));
for (const button of all('[data-copy]')) {
  button.addEventListener('click', () => copy(document.getElementById(button.dataset.copy), 'Command'));
}
})();
