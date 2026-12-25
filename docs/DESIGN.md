# Artwork and interface maintenance

## One source per asset

The parcel represents an Amazon order. Its receipt represents the note on disk. The small product icon keeps a simple silhouette at 16 px. The larger illustration adds the paper fold, shipping marks and reflection. The application and public page use the same artwork.

| Source | Outputs and consumers |
| --- | --- |
| `docs/icon.svg` | Website favicons and install icons, the server icon set, unpacked extension icons and `tray/app.ico` |
| `docs/assets/parcel.svg` | Hero on the website and local dashboard, cover art and social image |
| `docs/assets/afterglow-*-static.webp` | Local hero backgrounds for both themes |
| `docs/assets/cover.toml` | Product name, one-line description and cover layout |
| `tools/samples.json` | Sample orders, packing slips and real Markdown output |

Keep the adjacent [RFS brand repository](https://github.com/Real-Fruit-Snacks/rfs-brand) at `v3.3.2`, or set `RFS_BRAND_DIR` to that checkout. With its renderer dependencies installed, run these commands at the project root.

```bash
python tools/make-icons.py
python tools/cover.py
```

The cover renderer uses temporary landscape panels. Commit the two SVG covers, their PNG stills for reduced motion, and the dark social PNG. Keep intermediate renderings out of the website. Inspect the cover at a narrow link-preview size and check the ICO frames on both light and dark backgrounds.

## Interfaces

The website, extension and embedded dashboard start in dark mode. The theme button opts into light mode. All three load the shared palette before the component rules, then their local styles. Fonts, icons and artwork ship locally. The extension has its own copies because it loads unpacked. The server embeds the dashboard resources at compile time in `src/http.rs`.

For a visual change, review both themes, keyboard focus, long item names, multiple currencies, empty results and offline states. Test at narrow viewport widths, with reduced motion and in high contrast. Check the Windows tray icon and menu in the packaged app. A source preview alone cannot show missing executable resources.

## Samples and screenshots

Run the following after changing the note format, examples or field mapping.

```bash
cargo build --locked --release
node tools/make-samples.mjs
python -m pip install -r tools/requirements-art.txt
python tools/make-slip.py
```

The sample generator serves the four PNG illustrations from `docs/samples/Orders/assets` on a temporary local server and verifies that the cached copies match byte for byte. It updates `docs/samples`, the marked sections of `docs/index.html` and `docs/USAGE.md`. The slip illustration displays the complete first frame when reduced motion is enabled. Check the page by selecting each field, then compare the text you copy and the file you download with the corresponding sample.

Capture Overview and Orders at 1227 × 895 in both themes from an isolated profile. In that temporary profile, set `reviewCutoffDays` to `0` so all three unposted items appear in the review count. Sync only the fictional orders with their illustrative thumbnails, oldest first. Save each view as `docs/assets/dashboard-<view>-<theme>.webp`. Check that the browser frame, private filenames and live order history are absent.
