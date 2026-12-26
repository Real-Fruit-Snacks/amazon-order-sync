# Install and use Amazon Order Sync

The app consists of a local server and a browser extension. You can [inspect a fictional order](https://real-fruit-snacks.github.io/amazon-order-sync/#bench) before installing anything. For scheduling, reviews and advanced settings, see the [guide](guide.md) and [HTTP API](api.md).

## Install & Browser Extension

Download the Windows ZIP or Linux tarball and `SHA256SUMS.txt` from the [same release](https://github.com/Real-Fruit-Snacks/amazon-order-sync/releases/latest). You can copy these files to another computer. Setup uses local files. Sync requires a connection to Amazon.

### Windows x64

1. In the download folder, compare the output below with the entry for the ZIP in `SHA256SUMS.txt`. Stop if they differ.
2. Extract the archive into a permanent location such as `%LOCALAPPDATA%\Programs\amazon-order-sync`.
3. Open PowerShell in the extracted folder. Review `install.ps1` and run the second command below as your regular user.

```powershell
Get-FileHash .\amazon-order-sync-windows.zip -Algorithm SHA256
```

```powershell
.\install.ps1
```

The app starts in the tray. To skip the desktop shortcut or sign-in registration, use `-NoShortcut` or `-NoAutostart` when installing. If local policy prevents scripts, you can start `AmazonOrderSync.exe` directly. Save the extension from the same archive alongside it.

### Linux x64

From the download folder, compare the hash with the matching entry in `SHA256SUMS.txt`. After checking it, extract and install under your own account.

```bash
sha256sum amazon-order-sync-linux.tar.gz
```

```bash
tar -xzf amazon-order-sync-linux.tar.gz
cd amazon-order-sync
bash ./install.sh
```

The installer creates a systemd user service. If your session has no user service manager, start `~/.local/share/amazon-order-sync/amazon-order-sync serve` in a terminal and leave it open while using the app.

### Connect the browser

1. Open `brave://extensions`, `edge://extensions` or `chrome://extensions`.
2. Enable **Developer mode** and select **Load unpacked**. On Windows, use `browser-extension` from the installation folder. On Linux, choose `~/.local/share/amazon-order-sync/browser-extension`.
3. Sign in to Amazon and open **Your Orders**. Select **Sync current page** in the extension.
4. Choose **Open dashboard** or visit `http://127.0.0.1:27483`. Confirm the first order looks right. **Sync all pages** reads the remaining pages of the selected order history.

### Upgrade

Back up your notes and configuration. On Windows, choose **Quit and stop server** from the tray before replacing the application files in the same folder. On Linux, unpack the new release into a fresh directory. Run the matching installer again, reload the extension in your browser and refresh open dashboard tabs. Keep the server and extension on the same version.

## Where the Notes Go

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/slip-dark.svg">
  <img alt="The order date selects a monthly folder. The app writes the order number, total, recipient and items to a single Markdown file." src="assets/slip-light.svg" width="100%">
</picture>

The local server generated the [sample notes](samples) from three fictional orders. The project checks regenerate them and compare the results with the files in the repository.

The server wrote these notes and pictures for the three examples.

<!-- sample-files:begin -->
```text
~/AmazonOrders/Orders/2026/08-August/Order-114-6203318-0071592.md
~/AmazonOrders/Orders/2026/09-September/Order-113-0927751-3104428.md
~/AmazonOrders/Orders/2026/10-October/Order-112-4418203-6650917.md
~/AmazonOrders/Orders/assets/B0DCBL6062.png
~/AmazonOrders/Orders/assets/B0DLMP4207.png
~/AmazonOrders/Orders/assets/B0DNTB2213.png
~/AmazonOrders/Orders/assets/B0DSKL1035.png
```
<!-- sample-files:end -->

Each frontmatter array follows the order of the items. For the cable in the October order, the second brand, price and ASIN belong together. This excerpt shows the features and the review imported from the fictional order.

<!-- sample-item:begin -->
```markdown
#### Features
Nylon braid, aluminum ends
- 60 W charging

#### 📝 My Review
[✍️ Leave a Review on Amazon](https://www.amazon.com/review/create-review?asin=B0DCBL6062)

**Title:** Long enough to reach the sofa
**Review:** Both still work after three months of being stepped on. The ends are a little bulky for my phone case.
- [x] Posted to Amazon?

---
```
<!-- sample-item:end -->

When you sync again, the server updates the order details and preserves reviews, saved drafts and checked boxes.

## What's In It

| Part | Purpose |
|---|---|
| `src/` | The program, in Rust: the server (writes the notes, caches images, serves the dashboard and the API at `http://127.0.0.1:27483`) and, on Windows, the tray app around it (notifications, menu for sync, login, notes and logs) |
| `server/dashboard.*` | Local dashboard with spend by month, orders, price drops, repeat purchases, review drafts, sync status, CSV/JSON export, backfill import. Built into the program, with its fonts and icons |
| `browser-extension/` | Reads your Amazon order pages and sends them to the server; fills Amazon's review form from a draft you have edited, for you to check and post |
| `install.ps1`, `install.sh` | Installers for Windows (tray app, start with Windows) and Linux (systemd user service) |
| Headless sync | On a schedule the server runs your browser headless with the extension, after a one-time login |
| Review drafts | Optional. With a Gemini key, a draft review per item that you rewrite in your own words before posting |

## Configuration

The config file is `%APPDATA%\amazon-order-sync\config.json` on Windows and `~/.config/amazon-order-sync/config.json` on Linux; set `AMAZON_SYNC_CONFIG` to use another. The installer creates it on first run and never overwrites it.

| Key | Default | Meaning |
|---|---|---|
| `notesPath` | `~/AmazonOrders` | Folder for the notes and images |
| `port` | `27483` | The extension expects this port; change both or neither |
| `autoSyncEnabled` | `false` | Headless sync on a schedule, every `autoSyncIntervalHours` (24) |
| `marketplace` | `amazon.com` | The Amazon store that headless runs open, such as `amazon.de` |
| `browserPath` | autodetect | Browser for headless runs; Brave, Edge and Chromium are tried before Chrome |
| `geminiApiKey` | empty | Turns on review drafts; `GEMINI_API_KEY` also works |

Every key, including notifications, review checks and Gemini limits, is in [guide.md#configuration](guide.md#configuration). On Windows, use the tray menu's **Edit config.json**, then **Restart server**.

## Tested On

The test suite runs on Windows and Ubuntu. It covers order storage, the HTTP API, the original file format and installer scripts. Headless tests that need a POSIX shell run on Linux. The samples use simulated data and a local image server. Live order pages vary by region.

## Known Issues

- Google Chrome ignores `--load-extension` since version 137, so headless sync can't load the extension there. Use Brave, Edge or Chromium for headless runs; manual sync from the popup works in Chrome.
- The extension reads Amazon's pages as they are today. When Amazon changes its order or review pages, sync or auto-fill can break until the extension is updated.
- The extension reads order dates written like `August 1, 2026` and totals that start with `$`, `£`, `€` or `¥`. An order page in another language or format still syncs, but without the date or total, and a note without a date is filed directly under `Orders`.
- When you edit a note by hand, keep each item's heading, its link to Amazon and its `Posted to Amazon?` line. The app finds your review by them. When it cannot tell which item a review belongs to, it leaves the whole note as it is and tells you why.
- Keep the folder structure intact when moving notes. Version 3.1 writes image links relative to the note file. Re-sync a note from an older version to refresh its links. Existing files stay untouched until you sync them.
- The headless browser profile holds a signed-in Amazon session. It stays on your computer, in `%LOCALAPPDATA%\amazon-order-sync\browser-profile` or `~/.local/share/amazon-order-sync/browser-profile`; delete it to sign out.
