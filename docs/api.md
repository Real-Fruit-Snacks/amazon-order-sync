# HTTP API

The server listens on `http://127.0.0.1:27483` (the `port` setting). It answers only requests addressed to `127.0.0.1:<port>` or `localhost:<port>`, and of those only the dashboard's own page, the extension's service worker and origin-less local tools such as curl and the tray app. See [Security model](guide.md#security-model).


| Route                        | Purpose                                                          |
| ---------------------------- | ---------------------------------------------------------------- |
| `GET /api/check?order_id=`   | Whether an order note exists and is complete (extension).        |
| `GET /api/get-review?asin=`  | Fetch one item's saved review draft (extension auto-fill). 404 with the reason while the text is still as the app wrote it. |
| `POST /api/sync`             | Create/update an order note (5 MB limit). Answers 500 with the reason, and leaves the note as it is, when something you typed in it would be lost or would go to another product. |
| `GET /api/archive-summary`   | Local note count and latest file modification time, `{count, modified}`. The timestamp is in Unix milliseconds or `null` for an empty archive. No order details are returned. |
| `GET /api/orders`            | Parsed JSON of every order note (dashboard). Meta includes `lastSyncAt`, `syncReminderDays`, `priceDrops`, `missingReviews` (confirmed removed reviews: `asin`, `name`, `orderId`, `since`), `gemini` (`used`, `limit`, `remaining`, `day`), `reviewCutoffDays`, and `headless` (`enabled`, `running`, `loginBlocked`, `runStartedAt`, `lastRunAt`, `lastResult`, `lastError`, `ordersSynced`, `intervalHours`, `browserFound`, `history`, `lastReviewCheckAt`, `lastOptions`, `guidance`); items include `helpfulVotes`, `tone`, `listingPrice`, `repeatCount`, `reviewMissing`, `beyondCutoff`, `unedited` while a draft's words are still the app's, and `unclear` when the note does not say where the review of the product begins and ends; that review is then left out. `draftProblem` says why the app cannot read or write its record of drafts. `marketplace` names the configured Amazon store when it is not `amazon.com`. |
| `POST /api/mark-posted`      | Tick/untick an item's `Posted to Amazon?` checkbox. This route, `save-review` and `regenerate-review` answer 404 when the note does not say clearly where the review of the product is, and 500 with the reason when the change would lose something else you typed. |
| `POST /api/save-review`      | Rewrite one item's draft title/body, checkbox preserved. Answers `unedited: true` when the text is still as the app wrote it. |
| `POST /api/regenerate-review`| Regenerate the AI draft at a chosen `rating` (1-5). Without one it uses the rating in the note, or answers 400 when there is none; optional `tone` (`balanced`, `concise`, `enthusiastic`, `critical`; default `balanced`). Answers 409 and keeps what the note says when the review was changed or marked as posted while the draft was being written. |
| `POST /api/import-backfill`  | Import "Request My Data" CSV exports (raw `text/csv` or JSON `{files:[...]}`, 50 MB limit). |
| `GET /api/export.csv`        | Flat RFC-4180 CSV of all items (download).                       |
| `GET /api/export.json`       | Full parsed structure incl. review text (download).              |
| `POST /api/sync-now`         | Trigger a headless sync; responds when the run finishes (409 while running). Optional JSON body `{mode, maxOrders, timeBudgetSec, refresh:{prices,votes,details}}` — invalid fields fall back to defaults individually. |
| `GET /api/headless-run?token=` | `{active}`: whether a scheduled run with this token is in progress. The extension asks before it acts on a `#aos-autosync-<token>` or `#aos-reviewcheck-<token>` address. |
| `GET /api/run-options`       | The in-flight run's effective options, or the last used ones (`{options}`). |
| `GET /api/logs?after=N`      | Daemon log ring buffer `{lines:[{i,t,text}], next}`; no cursor → last 100. |
| `POST /api/logs/clear`       | Empty the log ring buffer (200 `{ok:true}`); the monotonic index keeps running, so cursors stay valid and only new lines stream. |
| `POST /api/sync-stop`        | Abort the active headless run as `cancelled` (409 when idle).  |
| `POST /api/headless-complete`| Completion ping from the headless-run extension (409 when idle). |
| `POST /api/headless-setup`   | Open a visible browser window for the one-time Amazon login (clears the login-block gate, v1.8.2). |
| `GET /api/review-check-queue`| ASINs due for a vote refresh / posted-review detection (cap 20). |
| `POST /api/review-check-result` | Apply one review-check scrape: real review -> note + checkbox + votes, or votes-only. Words of your own in the note stay, and only the checkbox and the votes change. Answers 500 with the reason when it changes nothing, or when the votes have no place in the note and it saved only the review. Optional `page_state` (`loaded`/`captcha`/`error`, default `loaded`) drives removed-review detection; non-loaded pages record nothing. |
| `POST /api/dismiss-missing`  | Clear one missing-review flag `{asin}` (re-detection starts fresh; 404 unknown). |
| `POST /api/review-check-now` | Trigger a review check; instant ok on an empty queue, 409 while any run is active. |
| `POST /api/client-log`       | Extension log forwarding: `{lines:[1..100 strings]}`, appended to the daemon log ring buffer with an `[ext] ` prefix. |
| `GET /api/notifications?after=N` | Notification ring buffer that the Windows tray app shows as toasts. |
| `POST /api/shutdown`         | Clean exit: stops any headless browser and releases the notes-folder lock (tray Quit, installer). |
| `GET /api/gemini-usage`      | Today's Gemini request count and limit. |
| `GET /api/health`            | `{ok, version, pid, platform, notesPath, browserFound, headlessRunning}`; the tray app polls it. |

### Selecting a purchase

`POST /api/save-review`, `POST /api/regenerate-review` and `POST /api/mark-posted` accept an optional `orderId` alongside the product `asin`. Pass the order number to apply the change to that purchase only. Older callers that omit `orderId` use the most recent matching order.

### Local resources

`GET /assets/<file>` serves cached product images from `Orders/assets/`. The dashboard styles, scripts and artwork are bundled under `/ui/`. Fonts come from `/fonts/` and icons from `/favicon.ico` and `/icons/`. These resources work without a CDN.
