# amazon-order-sync

Save Amazon orders as local Markdown notes

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="docs/assets/cover-light.png">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/cover-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <img src="docs/assets/cover-dark.svg" alt="Amazon Order Sync. A receipt rises from an open parcel above an alpine lake." width="100%">
</picture>

[Explore a sample order](https://real-fruit-snacks.github.io/amazon-order-sync/#bench) · [Downloads](https://github.com/Real-Fruit-Snacks/amazon-order-sync/releases/latest) · [Install and upgrade](docs/USAGE.md)

## Get started

Download the archive for your system and compare it with [SHA256SUMS.txt](https://github.com/Real-Fruit-Snacks/amazon-order-sync/releases/latest/download/SHA256SUMS.txt), as the [install guide](docs/USAGE.md) shows. Extract it and run the command below in the folder containing the installer.

**Windows x64** · [ZIP](https://github.com/Real-Fruit-Snacks/amazon-order-sync/releases/latest/download/amazon-order-sync-windows.zip) · Keep the extracted folder in place.

```powershell
.\install.ps1
```

**Linux x64** · [tar.gz](https://github.com/Real-Fruit-Snacks/amazon-order-sync/releases/latest/download/amazon-order-sync-linux.tar.gz) · The installer sets up a systemd user service.

```bash
bash ./install.sh
```

Open the extensions manager in Brave, Edge, Chromium or Chrome. Enable **Developer mode**, choose **Load unpacked** and select the `browser-extension` folder the installer prints.

Sign in to Amazon, open **Your Orders** and choose **Sync current page** in the extension. Select **Open dashboard** to check your archive.

## Your archive

- Open one note per order in any Markdown editor, filed by year and month.
- Search past purchases, compare monthly spending by currency and export CSV or JSON.
- Keep your review drafts and posted reviews when you sync an order again.
- Import Amazon’s order history CSV or schedule updates with a separate browser profile.

Sync connects to Amazon. Your notes stay on your device. Optional Gemini drafts send product details and review examples to Google when you configure a key. Read the [data settings](docs/guide.md#security-model) before enabling drafts.

## Documentation

[Guide](docs/guide.md) · [HTTP API](docs/api.md) · [Known issues](docs/USAGE.md#known-issues) · [Changes](CHANGELOG.md)

[Contribute](https://github.com/Real-Fruit-Snacks/amazon-order-sync/blob/main/CONTRIBUTING.md) · [Report a bug](https://github.com/Real-Fruit-Snacks/amazon-order-sync/issues) · [Security](https://github.com/Real-Fruit-Snacks/amazon-order-sync/security/policy)

## License

[MIT](LICENSE). Bundled fonts use the [SIL Open Font License](docs/fonts/OFL.txt). Independent of Amazon.
