"""Build the README and social artwork with the adjacent RFS cover renderer."""
import importlib.util
import os
from pathlib import Path
import tempfile
import tomllib

REPO = Path(__file__).resolve().parents[1]
BRAND = Path(os.environ.get("RFS_BRAND_DIR", REPO.parent / "rfs-brand"))
ASSETS = REPO / "docs" / "assets"


def main():
    source = BRAND / "tools" / "make-cover.py"
    if not source.is_file():
        raise SystemExit("[x] Set RFS_BRAND_DIR to a checkout of Real-Fruit-Snacks/rfs-brand.")
    spec = importlib.util.spec_from_file_location("rfs_cover", source)
    cover = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(cover)
    cfg = tomllib.loads((ASSETS / "cover.toml").read_text(encoding="utf-8"))

    # The shared tool wraps hyphenated repository slugs. Break the product
    # name at its first space to keep the two words 'Order Sync' together.
    def layout(name):
        lines = name.upper().split(" ", 1)
        width = max(cover.advance("display", part, 1, cover.TRACK_DISPLAY) for part in lines)
        return lines, min(cover.NAME_MAX, int(cover.V2_COL / width))

    cover.name_lines = layout
    scene = (ASSETS / "parcel.svg").read_text(encoding="utf-8")
    foreground = scene.split("</title>", 1)[1].rsplit("</svg>", 1)[0]
    with tempfile.TemporaryDirectory() as directory:
        for mode, suffix in (("dark", ""), ("light", "-light")):
            landscape = BRAND / "docs" / "assets" / f"cover-art{suffix}.svg"
            panel = Path(directory) / f"landscape-{mode}.svg"
            panel.write_text(landscape.read_text(encoding="utf-8").rstrip() + "\n" + foreground,
                             encoding="utf-8", newline="\n")
            output = ASSETS / f"cover-{mode}.svg"
            svg = cover.compose(cfg, mode, directory)
            clean = "\n".join(line.rstrip() for line in svg.splitlines()) + "\n"
            output.write_text(clean, encoding="utf-8", newline="\n")
            print(f"[ok] Wrote {output.name}")
        cover.render_png(cover.compose(cfg, "dark", directory, social=True), str(ASSETS / "social-dark.png"))
        print("[ok] Wrote social-dark.png")


if __name__ == "__main__":
    main()
