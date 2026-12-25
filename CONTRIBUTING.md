# Contributing to Amazon Order Sync

Describe the user-visible change and how to reproduce it. Use fictional orders in examples, screenshots and issue reports.

## Compatibility

- Rust provides the local server and Windows tray. Each dependency ships to users and needs a license entry in `THIRD-PARTY-LICENSES.txt`. See `about.toml`.
- Keep the dashboard and extension in plain JavaScript. Send extension requests to the local app through `browser-extension/background.js`. The manifest key and `EXTENSION_ID` in `src/http.rs` must agree.
- Preserve edits when refreshing a note. Include a repeat purchase and a note from a previous release in storage changes. The compatibility tests compare legacy routes with the Node.js server at tag `v2.3.0`.
- Test the Windows scripts on Windows PowerShell 5.1 and PowerShell 7. Use UTF-8 for configuration and preserve the byte order mark on scripts that contain non-ASCII text.

## Checks

Use the versions pinned in `tools/versions.json`. On Windows, install the MSVC build tools and Windows SDK for linking and resource compilation.

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
cargo build --locked --examples
node --test tests/server.test.js
npm ci --prefix tests/extension
node --test tests/extension/*.test.js
npx --prefix tests/extension eslint -c tests/extension/eslint.config.mjs browser-extension server docs tools tests
ruff check tools
shellcheck install.sh
```

While you work, `cargo build --profile fast` gives an optimized program sooner than the release build. Check with the release build before you open a pull request.

The extension and dashboard tests run in made-up pages and need [jsdom](https://github.com/jsdom/jsdom) from npm. They skip when it is not installed. Pages in `tests/extension/pages` hold invented orders and only the structure the extension reads. When Amazon changes a page, update the matching file by hand. Never save a real page there.

On a POSIX shell with the `v2.3.0` tag available, compare the common API and notes with the earlier server.

```bash
AOS_SERVER_BIN=target/release/amazon-order-sync AOS_FAKE_BROWSER_BIN=target/debug/examples/fake_browser \
  node --test --test-concurrency=1 tests/parity.test.js
```

Follow [Artwork and interface maintenance](docs/DESIGN.md) to regenerate icons, covers and sample output. Commit only the deliverables. Keep test profiles, local instructions, credentials and intermediate files out of Git.

## Developing offline

Download the Windows x64 development kit and `SHA256SUMS.txt` from the same release. Verify the archive, extract it and read `offline\README.md` for the required tools. The kit includes the release source, vendored crates, Python wheels and PSScriptAnalyzer. Install Rust, the Windows build tools, Node.js and Python separately.

In PowerShell, review the setup script and run it from the extracted kit.

```powershell
.\offline\setup.ps1
```

The script checks the toolchains, points Cargo to the bundled crates, sets up the Python environment and prints the build and test commands. The separate brand renderer is only needed for new icons or covers. `tools/build-dev-kit.ps1` assembles the kit. Update dependency pins in `tools/versions.json` and `tools/requirements-art.txt`.

## Publishing a release

Update Cargo metadata and lockfile, extension and tray manifests, version checks, the website and the changelog together. Verify the version in the Windows executable resources.

Run the **release** workflow on the reviewed revision. It tests the app and produces `aos-windows` and `aos-linux` artifacts. The last job checks the three archives against `SHA256SUMS.txt` and signs a record of the workflow run that built them. Verify all three archives against `SHA256SUMS.txt` and test an upgrade with a disposable profile. The maintainer publishes the matching tag and four files after the checks succeed. Confirm the public download links and project page before closing the release. For a downloaded archive, `gh attestation verify <file> --repo Real-Fruit-Snacks/amazon-order-sync` confirms it came from this workflow.
