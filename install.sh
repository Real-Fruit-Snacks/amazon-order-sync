#!/usr/bin/env bash
set -euo pipefail

# Amazon Order Sync - Linux installer / upgrader.
#
# Run from the folder the release tarball was extracted into (the one holding
# the amazon-order-sync program and browser-extension/), or from a source
# checkout with Rust installed (it builds the program first). It installs both
# into ~/.local/share/amazon-order-sync, writes a default config on first run,
# and runs the server as a systemd user service. Rerun to upgrade;
# --uninstall removes it (notes, config and the browser login are kept).

APP_NAME="amazon-order-sync"
# The systemd unit runs %h/.local/share/amazon-order-sync/amazon-order-sync.
INSTALL_DIR="$HOME/.local/share/$APP_NAME"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"
UNIT_NAME="$APP_NAME.service"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/$APP_NAME"
CONFIG_FILE="$CONFIG_DIR/config.json"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Only installed payloads belong to the app. Extra files, browser profiles and
# notes may live here too, especially after several upgrades.
extension="browser-extension"
assets=(
    manifest.json background.js content.js popup.html popup.css popup.js
    icon-{16,32,48,128}.png afterglow-{dark,light}.webp
    rfs.css rfs-components.css rfs-motion.js rfs-icons.svg
    fonts/{albert-sans,azeret-mono,big-shoulders-stencil}-latin.woff2 fonts/OFL.txt
)
# Files earlier versions installed and this one does not.
retired=(afterglow-{dark,light}.png)
for folder in "$INSTALL_DIR" "$INSTALL_DIR/$extension" "$INSTALL_DIR/$extension/fonts"; do
    if [[ -L "$folder" ]]; then
        echo "[x] Check the linked installation folder $folder before continuing." >&2
        exit 1
    fi
done

uninstall() {
    echo "[i] Removing Amazon Order Sync"
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user disable --now "$UNIT_NAME" >/dev/null 2>&1 || true
    fi
    rm -f "$SYSTEMD_USER_DIR/$UNIT_NAME"
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi
    rm -f "$INSTALL_DIR/$APP_NAME"
    for file in "${assets[@]}" "${retired[@]}"; do
        rm -f "$INSTALL_DIR/$extension/$file"
    done
    rmdir "$INSTALL_DIR/$extension/fonts" "$INSTALL_DIR/$extension" "$INSTALL_DIR" 2>/dev/null || true
    echo "[ok] Removed the app, packaged extension files and user service."
    echo "[i] Kept your notes, $CONFIG_FILE, browser profile and other files."
}

if (( $# > 1 )) || [[ -n "${1:-}" && $1 != --uninstall ]]; then
    echo "[x] Usage: ./install.sh [--uninstall]" >&2
    exit 2
fi

if [[ "${1:-}" == "--uninstall" ]]; then
    uninstall
    exit 0
fi

# --- The program --------------------------------------------------------------
BIN="$SCRIPT_DIR/$APP_NAME"
if [[ ! -x "$BIN" ]]; then
    if [[ -f "$SCRIPT_DIR/Cargo.toml" ]] && command -v cargo >/dev/null 2>&1; then
        echo "[i] Building Amazon Order Sync from source"
        (cd "$SCRIPT_DIR" && cargo build --release --locked)
        BIN="$SCRIPT_DIR/target/release/$APP_NAME"
    else
        echo "[x] Cannot find $BIN." >&2
        echo "Run this from the folder the release tarball was extracted into," >&2
        echo "or from a source checkout with Rust installed (https://rustup.rs)." >&2
        exit 1
    fi
fi

# --- Install files ----------------------------------------------------------
for file in "${assets[@]}"; do
    if [[ ! -f "$SCRIPT_DIR/$extension/$file" ]]; then
        echo "[x] The release is incomplete. Missing $extension/$file." >&2
        exit 1
    fi
done
if [[ ! -f "$SCRIPT_DIR/$UNIT_NAME" ]]; then
    echo "[x] Extract the full Linux archive. Missing $UNIT_NAME." >&2
    exit 1
fi
version="$("$BIN" --version)"
echo "[i] Installing Amazon Order Sync $version"
mkdir -p "$INSTALL_DIR/$extension/fonts" "$SYSTEMD_USER_DIR"

# Install beside the current executable. A running process keeps its old
# inode until the service restart picks up the complete new copy.
staging="$(mktemp "$INSTALL_DIR/.$APP_NAME.XXXXXXXX")"
trap 'rm -f -- "$staging"' EXIT
install -m 0755 "$BIN" "$staging"
mv -f "$staging" "$INSTALL_DIR/$APP_NAME"
trap - EXIT
for file in "${assets[@]}"; do
    install -m 0644 "$SCRIPT_DIR/$extension/$file" "$INSTALL_DIR/$extension/$file"
done
for file in "${retired[@]}"; do
    rm -f "$INSTALL_DIR/$extension/$file"
done
install -m 0644 "$SCRIPT_DIR/$UNIT_NAME" "$SYSTEMD_USER_DIR/$UNIT_NAME"

# --- Default config (0600) --------------------------------------------------
if [[ ! -f "$CONFIG_FILE" ]]; then
    mkdir -p "$CONFIG_DIR"
    cat > "$CONFIG_FILE" <<'EOF'
{
  "notesPath": "~/AmazonOrders",
  "geminiApiKey": "",
  "port": 27483
}
EOF
    chmod 0600 "$CONFIG_FILE"
    echo "[ok] Created $CONFIG_FILE"
fi

# The notes folder and port the server will use, read by the program itself.
INFO="$(AMAZON_SYNC_CONFIG="$CONFIG_FILE" "$INSTALL_DIR/$APP_NAME" config)"
NOTES_PATH="$(printf '%s\n' "$INFO" | sed -n 's/^notesPath=//p')"
PORT="$(printf '%s\n' "$INFO" | sed -n 's/^port=//p')"
HEALTH_URL="http://127.0.0.1:${PORT:-27483}/api/health"
DASHBOARD_URL="http://127.0.0.1:${PORT:-27483}/"

# --- Enable and start -------------------------------------------------------
if command -v systemctl >/dev/null 2>&1 && systemctl --user daemon-reload; then
    systemctl --user enable "$UNIT_NAME"
    systemctl --user restart "$UNIT_NAME"
else
    echo "[!] The systemd user service is unavailable. Start the app manually."
    echo "    $INSTALL_DIR/$APP_NAME serve"
    echo "[i] Dashboard at $DASHBOARD_URL"
    echo "[i] Load $INSTALL_DIR/$extension unpacked in your browser."
    exit 0
fi

# A different service could already be using this port.
for _ in {1..12}; do
    if health="$(curl -fs --max-time 1 --noproxy '*' "$HEALTH_URL" 2>/dev/null)" &&
        [[ "$health" == *"\"version\":\"$version\""* && "$health" == *'"ok":true'* && "$health" == *'"notesPath":'* ]]; then
        echo "[ok] Dashboard running at $DASHBOARD_URL"
        echo "[i] Orders are saved in $NOTES_PATH"
        echo "[i] Settings are in $CONFIG_FILE"
        echo "[i] Enable Developer mode in your browser and load $INSTALL_DIR/$extension unpacked."
        exit 0
    fi
    sleep 0.5
done
echo "[x] Could not verify Amazon Order Sync $version at $HEALTH_URL." >&2
echo "[i] Check the service with journalctl --user -u $UNIT_NAME -e" >&2
exit 1
