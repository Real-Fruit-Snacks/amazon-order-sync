"""Rebuild the website, server, extension and Windows icons from one SVG."""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BRAND = Path(os.environ.get("RFS_BRAND_DIR", ROOT.parent / "rfs-brand"))
GENERATOR = BRAND / "tools" / "make-app-icon.py"


def main():
    if not GENERATOR.is_file():
        print("[x] Set RFS_BRAND_DIR to a checkout of Real-Fruit-Snacks/rfs-brand.", file=sys.stderr)
        return 1

    command = [
        sys.executable, "-X", "utf8", str(GENERATOR),
        "--svg", "docs/icon.svg", "--out", "docs", "--favicon-pngs",
        "--desktop-ico", "tray/app.ico",
    ]
    for size in (16, 32, 48, 128):
        command.extend(["--extra-png", f"browser-extension/icon-{size}.png:{size}"])
    subprocess.run(command, cwd=ROOT, check=True)
    # The Rust dashboard embeds the website icons directly at build time.
    print("[ok] Rebuilt the extension, local dashboard, website and Windows icons")
    return 0


if __name__ == "__main__":
    sys.exit(main())
