# Amazon Order Sync guide

Start with the [installation and upgrade guide](USAGE.md). This guide covers settings, the dashboard, scheduled runs and review drafts. The [HTTP API](api.md) documents the local endpoints.

## Windows and Linux

| Linux                                   | Windows                                                        |
| --------------------------------------- | -------------------------------------------------------------- |
| `systemctl --user` service running `amazon-order-sync serve` | `AmazonOrderSync.exe` in the tray: the tray and the server are one program |
| `notify-send` toasts                    | Server queues toasts at `/api/notifications`; tray shows them  |
| `~/.config/amazon-order-sync/config.json` | `%APPDATA%\amazon-order-sync\config.json`                    |
| `~/.local/share/amazon-order-sync/`     | `%LOCALAPPDATA%\amazon-order-sync\` (browser profile, logs)    |
| Chromium, Brave, Edge, then Chrome on `PATH` | Brave → Edge → Chromium → Chrome, PATH then install folders |
| `journalctl --user -u …`                | `%LOCALAPPDATA%\amazon-order-sync\server.log` (+ `tray.log`)   |

## Installing

**Windows** supports Windows PowerShell 5.1 and PowerShell 7. Run `.\install.ps1` in the extracted ZIP folder. This folder is the installation.

1. The installer checks the executable and extension versions. Quit any copy running from a different folder before proceeding.
2. It creates `%APPDATA%\amazon-order-sync\config.json` on first run with notes under `%USERPROFILE%\AmazonOrders`. Use `-NotesPath` to choose a different folder for a new configuration.
3. By default it adds a desktop shortcut and registers the tray app to start at sign-in. Use `-NoShortcut` or `-NoAutostart` to skip those steps.
4. It restarts this installation and checks `/api/health` before reporting success.

**Linux, `install.sh`**: copies the `amazon-order-sync` program and `browser-extension/` to `~/.local/share/amazon-order-sync/` (from a source checkout with Rust installed it builds the program first), installs and starts the systemd user service `amazon-order-sync.service`, creates `~/.config/amazon-order-sync/config.json` (mode 0600) if missing, and checks `/api/health`. It is idempotent; rerun it to upgrade. Load the extension from `~/.local/share/amazon-order-sync/browser-extension/` so upgrades reach it.

**The extension** has a fixed ID, `cikcnmangaegpkglmcfgbfbmknjmdifh`, set by the `key` in its manifest: the server accepts requests only from that ID. Load it unpacked, and press its reload button on the extensions page after an upgrade.

### Building from source

The program needs Rust (the version in `tools/versions.json`; on Windows the MSVC toolchain, with the Visual Studio Build Tools). The extension needs no build.

```sh
cargo build --release
```

That writes `target/release/amazon-order-sync` (`.exe` on Windows; the release zip names it `AmazonOrderSync.exe`). It finds the extension in a `browser-extension` folder next to it or in a folder above it, which in a checkout is the repo's own (or set `AOS_EXTENSION_DIR`). Run `amazon-order-sync serve` for the server alone, in the foreground, on any OS; on Windows the program with no arguments is the tray app. Tests: `cargo test` for the internals, then `node --test tests/server.test.js` for the HTTP API against the built program. For the extension, run `npm ci --prefix tests/extension` once, then `node --test tests/extension/*.test.js`. Icons: `python3 tools/make-icons.py`, with a clone of Real-Fruit-Snacks/rfs-brand next to this repo. While you work on the code, `cargo build --profile fast` makes an optimized program in `target/fast` sooner: it skips link-time optimization and rebuilds only what changed. To test that one, set `AOS_SERVER_BIN` to its path. Releases use the release profile. To build and test with no network, use the dev kit attached to each release: [Developing offline](https://github.com/Real-Fruit-Snacks/amazon-order-sync/blob/main/CONTRIBUTING.md#developing-offline).

## Configuration

Config file: `~/.config/amazon-order-sync/config.json`
(override with the `AMAZON_SYNC_CONFIG` environment variable). Created on first
run with mode `0600`.

```json
{
  "notesPath": "~/AmazonOrders",
  "geminiApiKey": "",
  "port": 27483,
  "syncReminderDays": 7,
  "autoSyncEnabled": false,
  "autoSyncIntervalHours": 24,
  "browserPath": "",
  "notificationsEnabled": true,
  "reviewCheckIntervalDays": 7,
  "reviewCutoffDays": 60,
  "geminiDailyLimit": 1000
}
```

| Key                     | Meaning                                                                 |
| ----------------------- | ----------------------------------------------------------------------- |
| `notesPath`             | Folder for your notes. Absolute or `~`-prefixed.                         |
| `geminiApiKey`          | Gemini API key for AI review drafts. Empty falls back to `GEMINI_API_KEY`. |
| `port`                  | Listen port. Defaults to `27483`; the extension expects this port.       |
| `syncReminderDays`      | Optional. Days without a sync before the dashboard reminds you. Default `7`. |
| `autoSyncEnabled`       | Optional. Enable scheduled headless auto-sync. Default `false`.          |
| `autoSyncIntervalHours` | Optional. Positive int, hours between headless syncs. Default `24`.      |
| `browserPath`           | Optional. Explicit browser binary; empty = autodetect on `PATH`.         |
| `marketplace`           | Optional. The Amazon store that scheduled syncs, review checks and **Set up login** open: `amazon.com`, `amazon.co.uk`, `amazon.de`, `amazon.ca`, `amazon.fr`, `amazon.it`, `amazon.es`, `amazon.co.jp` or `amazon.com.au`. Default `amazon.com`. After changing it, run **Set up login** once for that store. The review links in the dashboard, in the tray menu and in notes written from then on open it too. A sync you start from the extension uses the store you have open. |
| `notificationsEnabled`  | Optional. Desktop notifications via `notify-send`. Default `true`.      |
| `reviewCheckIntervalDays` | Optional. Days between helpful-vote/review checks. Default `7`.        |
| `reviewCutoffDays`        | Optional. Unposted items from orders older than this are flagged `beyondCutoff`, hidden in Reviews behind a **SHOW OLDER** chip, and skipped by the review-check queue (posted items are unaffected). Default `60`; `0` disables. |
| `geminiDailyLimit`      | Optional. Positive int, daily Gemini request budget. Default `1000` — set it to your AI Studio tier's daily quota. |
| `geminiModel`           | Optional. Gemini model id for drafts. Default `gemini-3.1-flash-lite`; try `gemini-3.1-flash` for more specific drafts at higher cost per request. |
| `geminiTemperature`     | Optional. 0–2, default `0.9`. Higher = more varied phrasing. |
| `styleExemplars`        | Optional. Default `true`: your 3 most-helpful posted reviews are fed to Gemini as voice samples so drafts sound like you. Drafts that you posted without a change are left out. `false` disables. |

### Single-instance lock

One daemon per notes folder. At startup the server writes
`<notesPath>/.daemon.lock` (`{pid, port, startedAt}`); if a lock exists and
its pid is still alive, the new daemon refuses to start
(`another daemon (pid N) is already serving this notes folder`, exit 1)
instead of racing the first one's writes. A lock left behind by a crashed or
killed daemon is stale (dead pid) and is taken over silently; a clean
SIGTERM/SIGINT exit removes the file. Different notes folders (different
configs) can still run side by side. Set `AOS_SKIP_INSTANCE_LOCK=1` to
bypass the lock entirely (dev/tests).

### Performance at scale

The server remembers what it read from your notes. Each refresh lists the
folders and reads only notes that are new or have another size or date, and
those the app has written itself. With thousands of imported orders the
dashboard stays fast during a sync.

It never remembers where a note is: before each change it looks in the folders
again, so you can move and rename folders while the app runs. A link or junction
inside `Orders` that leads to another folder is not followed. When the folder of
a year or a month is one, its orders are not synced and the message names it.

### Gemini API key

Get a key from [Google AI Studio](https://aistudio.google.com/apikey) and either
put it in `geminiApiKey` in the config or export `GEMINI_API_KEY` for the
service. Without a key, everything still works; AI review generation is simply
skipped.

The daemon counts every actual Gemini API attempt (rate-limit retries
included) in `<notesPath>/.gemini-usage.json`, resetting at midnight. When the
count reaches `geminiDailyLimit` (default `1000` — set it to your AI Studio
tier's daily quota) sync writes no new review drafts until the day rolls over,
and **Regenerate** writes a short template at the rating you chose. A warning is logged once per run from 80% usage. The dashboard's SYNC
tab shows live usage.

## Usage

1. Open your Amazon **order history** page.
2. Choose **Sync current page** or **Sync all pages** in the extension. The extension shows the archive count and when the newest note was modified.
3. Check `~/AmazonOrders/Orders/` for a file per order. Each note includes the items and a place for reviews.
4. Select **Open dashboard** or visit <http://127.0.0.1:27483/>.

### Dashboard

The server bundles the dashboard and its assets. It reads order notes through `GET /api/orders`. Choose the theme button for a light view. Press `/` outside an editor to search.

- **Overview** shows orders, review counts, recent activity and monthly spending. If orders have different currencies, select a currency to compare totals. The chart keeps currencies separate. Use the month controls to inspect a value. **CSV** and **JSON** export the archive. Review performance appears when posted reviews have helpful votes.
- **Orders** groups your purchases by year and month. Search by item, brand or order number. Use **Mark not posted** to correct a review status.
- **Sync** controls the next run, shows recent history and displays logs. When a login expires, return to Overview and choose **Set up login**.
- **Reviews** lets you edit the title, body and rating of an unposted review. **Save draft** updates the selected purchase, even if you bought the same item twice. **Load more** shows the next batch of items. **Select all** applies to every match, including those below the current batch. Check the selected count before a bulk edit.

A reminder appears when notes are older than `syncReminderDays`. Saving a review in the app updates the local file. You decide what to submit on Amazon.

### Backfill import (full order history)

To import your complete Amazon order history (not just what the extension can
scrape): go to your Amazon account, choose **Request My Data** → **Your
Orders**, wait for the confirmation email, download and unzip the archive,
then upload the `Retail.OrderHistory.*.csv` file(s) via the **IMPORT** button
in the dashboard's Overview topbar (or `POST /api/import-backfill` directly).
Each order becomes a normal note marked `backfill: true`; orders that already
have a note are skipped, never overwritten.

### Headless auto-sync

The daemon can sync your orders by itself, on a schedule, by driving headless
Chromium with the real extension loaded — no cookie or HTTP scraping, and no
browser window after a one-time login.

How it works:

- A one-time **visible** setup window captures your Amazon login into a
  dedicated profile at `~/.local/share/amazon-order-sync/browser-profile/`.
- Every 30 minutes the server checks whether a sync is due
  (`autoSyncIntervalHours` since the last run) and, if so, launches headless
  Chromium with that profile and the extension; the extension syncs one pass
  of your orders page and pings the server when done (6-minute timeout).
- Results (`lastRunAt`, `lastResult`, `lastError`, `ordersSynced`) persist in
  `<notesPath>/.headless-sync.json` and show up in the dashboard.
- A headless run walks **all orders pages**, not just the first
  (capped at 20 pages per run): the extension carries a per-run token in the
  page hash and keeps cross-page counters in sessionStorage, so `maxOrders`
  and the time budget apply across pages and the completion ping reports the
  accumulated total.

Setup:

1. Install a browser (`sudo pacman -S chromium`, or set `browserPath`).
2. Run `~/.local/share/amazon-order-sync/amazon-order-sync --setup-headless`
   (or press **Set up login** in the dashboard when offered) and log into
   Amazon in the window that opens, then close it.
3. Set `"autoSyncEnabled": true` in the config and restart the service
   (`systemctl --user restart amazon-order-sync`). Trigger a manual run any
   time with the dashboard's **Sync now** button or `POST /api/sync-now`.
   During a run the button becomes **Stop sync**, aborting the run via
   `POST /api/sync-stop`.

**Security note:** the dedicated browser profile holds a logged-in Amazon
session. It never leaves your machine — it lives only under
`~/.local/share/amazon-order-sync/browser-profile/` and is used solely by the
local headless runs. Uninstalling preserves it (delete it manually if you want
the session gone).

#### Login-block gate

When a headless run reports `login-required` (your Amazon session expired),
sync locks down until you log in again:

- **Sync actions pause.** Start sync, Review check now and Sync now stay unavailable. Choose **Set up login** on Overview to reconnect.
- **The scheduler pauses.** No automatic retries (and no repeated failure
  notifications) while the session is known-expired — the skip is logged at
  most once per day.
- **Set up login clears it.** Pressing **Set up login** (200) resets the gate
  immediately and unlocks the buttons; the next run then gets a chance, and
  any successful run keeps the gate clear. The API equivalents return
  `409 {error:'login-required — run Set up login first', guidance}` while
  blocked.

#### Troubleshooting headless stalls

A stalled headless run used to be silent: zero extension log lines, zero
orders, ending only when you pressed **Stop sync** or the 6-minute timeout
fired. Three defenses now catch each root cause:

- **Expired Amazon session → `login-required`.** Amazon redirects the run to
  `/ap/signin`; the extension now matches that page, recognizes the run's
  `#aos-autosync` / `#aos-reviewcheck` fragment (fragments survive the
  redirect), and reports `login-required` within seconds. Fix: run
  **Set up login** and log in again.
- **Stale browser profile locks.** A SIGTERM/SIGKILLed headless browser can
  leave `SingletonLock`/`SingletonSocket`/`SingletonCookie` behind, and the
  next launch stalls waiting on the dead owner's lock. The server deletes
  those artifacts before every spawn (logged when it does) — no action
  needed.
- **Any other silent stall → `browser-stalled`.** If 45s pass with zero
  extension log lines AND zero orders synced, the run aborts with
  `browser-stalled — no extension activity after 45s`. Only
  *successful* work disarms this watchdog — a completed (2xx) order write or
  extension log lines; a sync POST that fails (400/500) no longer counts as
  activity. Fix, in order:
  1. run **Set up login** and confirm the orders page loads while logged in,
  2. if it persists, delete `~/.local/share/amazon-order-sync/browser-profile`
     and run **Set up login** again,
  3. make sure Brave Shields are down for amazon.com in the setup window.

#### Headless run progress logging

A headless run is no longer blind between "started" and "finished" — three
new log lines (daemon stdout and the dashboard LIVE LOG) show what it is
doing:

- `…waiting for extension: N client lines, M orders (Ts)` — every 15s while
  the run waits for the extension, with the live activity counters and
  elapsed seconds. The ticks stop permanently once the extension shows any
  activity (the same condition that disarms the stall watchdog).
- `Extension alive in the sync browser.` — logged once per run, on the
  first log line forwarded by the extension: proof the content script is
  up.
- `Browser exited early (code N) — crash or profile issue` — the sync
  browser process quit before the run finished. The run settles within
  seconds as `browser-exited — the sync browser closed unexpectedly`
  (instead of waiting out the watchdog) with guidance: run **Set up login**
  and check the window opens and stays open; if it closes instantly,
  delete `~/.local/share/amazon-order-sync/browser-profile` and run
  **Set up login** again; make sure your browser is up to date.

#### Stuck "already running"

If the dashboard insists a sync is already running and nothing can start
(a wedged busy flag or a residual server inconsistency after a failed
run), recovery is one click: **press Stop sync once.** It always POSTs
`/api/sync-stop` — even when only the local button state says "running" —
and the server force-clears a stuck run flag, answering
`200 {ok:true, recovered:true}` (logged as
`Cleared a stuck run flag via sync-stop`) instead of a 409 that never
clears. A scheduler-tick consistency sweep also clears the same state
automatically (`Cleared a stuck run flag (consistency sweep)`), and all
409 responses now show the server's real error text (a login block can no
longer masquerade as "already running"). If all else fails, restart the
service (`systemctl --user restart amazon-order-sync`).

### Price watch, sync health, and repeat purchases

- **Price watch**: when the extension includes the live listing price on a
  sync, the server records it in `<notesPath>/.price-history.json` (one entry
  per day per ASIN, 90-entry cap). The dashboard's **PRICE WATCH** panel
  shows items currently listed below what you paid (`PAID $X → NOW $Y · −Z%`).
- **Sync health**: every headless run (scheduled or manual) is recorded in
  the state file's `history` (newest first, cap 20); the dashboard's
  **SYNC HEALTH** panel shows the last 10 with duration and errors.
- **Repeat purchases**: items ordered in more than one order get a muted
  `REPEAT ×N` badge (`repeatCount` in `/api/orders`).

### Desktop notifications

With `notificationsEnabled` (default `true`) the server fires
`notify-send` (must be installed and on `PATH` — e.g. `libnotify`) for:

- headless syncs that finished with orders synced (`N orders synced`),
- headless run failures (with the error).

### Sync tab

Choose how much of the archive to refresh, then select **Start sync**. Use **Review check now** to check posted reviews separately or **Stop sync** to end an active run.

- **Quick** skips completed orders. **Catch-up** handles new orders. **Full** revisits every order in scope.
- **Max orders** and **Time budget** limit a run by count or seconds. Zero removes that particular limit.
- Choose whether to refresh prices, review status and votes, or product details. The dashboard saves the last options for the next sync. A review check uses its own settings.
- The log updates while Sync is visible. You can pause, copy or clear the displayed lines. Clearing the server log requires confirmation and leaves the order notes alone.
- Run history shows the 20 most recent results. If a known problem interrupts a run, follow the displayed instructions. Daily Gemini usage appears only when you configure a key.

The dashboard sends these options to `POST /api/sync-now`. The extension reads them from `GET /api/run-options` at the start of a scheduled browser session.

### Review-checker

A lightweight headless pass that refreshes helpful-vote counts and detects
reviews you posted from other devices — without a full order sync. It uses
the same login profile and the same HeadlessRunner lifecycle as auto-sync,
so setup is identical (install a browser, log in once, `autoSyncEnabled`).
Every `reviewCheckIntervalDays` (default 7) the server queues posted items
whose votes are stale plus unposted items from orders older than 2 days
(cap 20) and walks their Amazon review pages headlessly. Unposted items
beyond `reviewCutoffDays` (default 60, `0` disables) are skipped — posted
items still get their vote refreshes. Trigger a check manually with
`POST /api/review-check-now`.

**Removed-review detection.** Each visited review page also reports
a `page_state`. When a page that provably LOADED shows an empty review form
for an item your notes say is posted (with review content), the server
records a sighting; a captcha wall or error page is inconclusive and records
nothing. **Two consecutive empty sightings** confirm the removal: you get
one desktop notification, the dashboard shows a red `REVIEW MISSING` badge
(Orders rows and Reviews cards), and `/api/orders` meta lists the item
under `missingReviews`. A found review clears the flag, as does the badge's
dismiss (×) action (`POST /api/dismiss-missing`). Your note is never
modified — the review text stays, ready to repost.

### Review drafts and auto-fill

A draft is a starting point. Nothing is posted for you: you rewrite it from
your own experience of the product, set the rating you'd give it, and submit
it on Amazon yourself.

1. With a Gemini key configured, the server drafts a review for each
   delivered item that has none. The draft carries no star rating: that is
   yours to give. Without a key, or to start from scratch,
   type under the `> *Write your review for this item below...*` line in the
   note; the placeholder line is dropped on the next sync and your text kept.
2. Rewrite the draft in the dashboard's Reviews tab (title, text and
   star rating) and press **Save draft**, or edit the note. **Regenerate**
   writes a new draft at the rating you choose.
3. Press **Leave review on Amazon**. On Amazon's review page the extension
   fills in your saved title, text and rating; check them, then submit. It
   leaves the form empty while the review text is still word for word what the
   app wrote, and leaves the stars alone until you have chosen a rating.
4. On the next sync the extension finds the posted review and ticks
   `- [x] Posted to Amazon?`. Your own words stay as they are in the note. When
   it holds none, or only a draft that you have not changed, it gets the title
   and text from Amazon. Re-syncing never overwrites a checked box or what you
   typed next to it under **My Review**.

The app knows whose review it is by the link to Amazon above it, and where it
ends by the checkbox below it. A review can hold any text, also headings, lists
and `---` lines. A line with `**Rating:**` can stand above the words or below
them; the first one with stars in it counts. One that the app cannot read, such
as `8/10`, stays as you typed it, and the dashboard shows no stars. Within a
sentence such a label is one of your words. Another sign in the checkbox, such as
`[-]` or `[/]`, stays until the review is posted.

Before the app writes over a note, it compares the old text with the new one.
Everything of yours has to be in both, and with the same product: the words,
stars and ticks under **My Review**, what you typed around them, features you
changed, the ratings, votes and tones in the properties, and properties and
comments of your own. Otherwise the app leaves the note as it is and names the
line. A sync goes on with the next order. You find the reason in the dashboard,
the extension's activity list or the server log.

This happens when you have deleted so much that the app cannot tell which
product a line belongs to. It also happens when you type a line outside the
products, for example below the order's total, or put a picture or a file of your
own in the place of a product's. Put it under **My Review** instead, and it
stays. The order's number, date, total, status and address and the names, prices
and pictures of its products are written anew, so what you add to one of these
lines goes at the next sync. A line below a product's name stays.

The app looks at a note once more in the moment it writes to it. When an editor
or a sync program has changed, moved, deleted or replaced it by then, the app
starts again with what is there now. Windows lets no other program in between.
On Linux, a program that writes into the same file in that very moment can lose
what it wrote. While the app writes, all of the new text is also in a file such
as `Order-111-2222222-3333333 (copy).txt` beside the note. If you find one, the
app or the computer stopped in the middle, or the drive failed: compare the two,
then delete it.

Some backup tools keep a hard link, which is a second name for the same file.
Such a note gets a new file, and the backup keeps the old text. In this one case
another program can lose what it writes in that moment on Windows too.

A product that the order no longer lists, because you cancelled or returned it,
stays in the note below the others when it has a review, features or anything
else that can be yours. Delete its part of the note when you do not want it, from
its name to the `---` below its checkbox. At the next sync its values leave the
properties too.

The app keeps a fingerprint of each draft it writes, and of each review it gets
from Amazon, in `<notesPath>/.generated-drafts.json`. Only what it finds there
for the same product of the same order, or knows as one of its templates, makes
room for a newer text. Before it fills in Amazon's form it compares the letters
and digits.

The first time this version opens notes that already hold Gemini drafts, it
cannot tell which of them you have edited. It writes over none of them, but it
counts every draft that is not posted as unedited and leaves Amazon's form empty
for it. The dashboard says so on each one. Change a word in the ones you have
finished and save them. The same happens when the file is lost or damaged. While
it cannot be read, the extension fills in nothing, and a new draft that cannot
be recorded is not written; the dashboard shows the reason. If you sync the
notes folder between computers and your sync program keeps a second copy of the
file, the app reads both.

## Windows tray menu

- **Open dashboard**, **Review drafts** and **Sync controls and history** open the corresponding local views. Clicking a notification opens the dashboard.
- **Open notes folder** takes you to the archive. **Open extension folder** shows the directory for **Load unpacked**.
- **Review purchases on Amazon** opens Amazon in your browser. Double-clicking the tray icon does the same.
- **Sync now** starts a run. **Set up Amazon login** opens the dedicated browser profile.
- **Edit config.json**, **View server log** and **Restart server** let you inspect and apply changes.
- **Start with Windows** controls sign-in registration. **Quit and stop server** ends the tray app and local service.

## Troubleshooting on Windows

- **"could not start" toast** — read `server.log` and `tray.log`. Usually the port
  is in use (another program, or another copy serving the same notes folder) or
  `config.json` has a typo; fix it, then **Restart server**.
- **"No browser found" toast** — Brave/Edge/Chromium isn't in a standard place;
  set `"browserPath": "C:\\Users\\<you>\\AppData\\Local\\BraveSoftware\\Brave-Browser\\Application\\brave.exe"`.
- **Headless sync stalls / login errors** — tray → **Set up Amazon login…**
  again. To start over, quit the tray and delete
  `%LOCALAPPDATA%\amazon-order-sync\browser-profile`.
- **Toasts not showing** — Windows Focus Assist / notification settings for
  "AmazonOrderSync"; the balloon tips use the standard Windows toast channel.

## Security model

- **Host check:** a request whose `Host` header isn't `127.0.0.1:<port>` or
  `localhost:<port>` gets `403`. This stops DNS rebinding, where a website
  re-points its own name at 127.0.0.1 to read the API as a "same-origin" page.
- **Origin lock:** of the rest, the server answers only the dashboard's own
  page (an Origin of `http://127.0.0.1:<port>` or `http://localhost:<port>`),
  the extension (`chrome-extension://cikcnmangaegpkglmcfgbfbmknjmdifh`), and
  origin-less local tools such as curl and the tray app. The extension makes
  every request from its service worker, so pages on Amazon can't use the
  extension's access: their scripts carry an Amazon Origin, which gets `403`.
- **Localhost only:** the server binds `127.0.0.1` and is unreachable from the
  network.
- **Config permissions:** the config file (which may hold your Gemini key) is
  created with mode `0600`.
- **Path safety:** order IDs and ASINs arriving over HTTP are sanitized before
  any filesystem use.
- **Exact route matching:** every `/api/` route matches the parsed
  URL pathname exactly — lookalike paths such as `/api/checkAnything` get a
  404, not an alias of a real route.
- **Image download guards:** product images are fetched over http(s)
  only, the response must carry an `image/*` Content-Type from the same
  whitelist the asset server will serve (the saved extension is derived from
  the Content-Type, not the URL), and bodies are capped at 5 MB — anything
  else is skipped.
- Sync contacts Amazon and retrieves product images. A configured Gemini key enables external drafting. For a draft, Google may receive the product name, brand, listing features, up to three public reviews and up to three of your posted reviews. Use `styleExemplars: false` to omit personal examples. To disable Gemini, leave `geminiApiKey` empty and unset `GEMINI_API_KEY`.
- Keep the browser profile, order files, configuration, logs and exported files private. Back them up before an upgrade. Quit the tray app before running `import-old-notes.ps1`.

## Uninstall

On Windows run `.\install.ps1 -Uninstall` in the installation folder. It stops this copy and removes its own startup entry and shortcut. Review the files in that folder before removing them. On Linux run `bash ./install.sh --uninstall` from the extracted release folder. It removes the user service, program and packaged extension files.

Remove the unpacked extension in your browser. Both installers retain your notes, settings and the separate browser profile, which may still contain a signed-in Amazon session.
