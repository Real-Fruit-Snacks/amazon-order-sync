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

    cover.TRACK_DISPLAY = 0.055
    cover.name_lines = layout
    scene = (ASSETS / "parcel.svg").read_text(encoding="utf-8")
    foreground = scene.split("</title>", 1)[1].rsplit("</svg>", 1)[0]
    # Put the parcel in front of the sky's reading gradient at both aspect ratios.
    field = cover.landscape_field

    def parcel_field(colors, theme, w, h, kind, supplied):
        backdrop = field(colors, theme, w, h, kind, supplied)
        size = h / cover.V2_PH * 0.71
        left = w * 0.632 - 266 * size
        return (backdrop + f'<g transform="translate({left:.3f} {h * 0.192:.3f}) '
                f'scale({size:.7f})">{foreground}</g>')

    cover.landscape_field = parcel_field
    with tempfile.TemporaryDirectory() as directory:
        for mode, suffix in (("dark", ""), ("light", "-light")):
            landscape = BRAND / "docs" / "assets" / f"cover-art{suffix}.svg"
            panel = Path(directory) / f"landscape-{mode}.svg"
            # Crop the sky uniformly. Its left edge must remain behind the title veil.
            sky = landscape.read_text(encoding="utf-8").rstrip()
            # The standard right-hand flock would be clipped on the taller social card.
            if sky.count('<g class="birds"') != 1:
                raise ValueError(f"Check the flock in {landscape.name}")
            sky = sky.replace('<g class="birds"', '<g class="birds" transform="translate(-297 55)"', 1)
            panel.write_text(
                f'<g transform="translate(60.24 -20.16) scale(1.09)">{sky}</g>\n',
                encoding="utf-8",
                newline="\n",
            )
            output = ASSETS / f"cover-{mode}.svg"
            svg = cover.compose(cfg, mode, directory)
            clean = "\n".join(line.rstrip() for line in svg.splitlines()) + "\n"
            output.write_text(clean, encoding="utf-8", newline="\n")
            cover.render_png(clean, str(output.with_suffix(".png")))
            print(f"[ok] Wrote {output.name} and its PNG still")
        cover.render_png(cover.compose(cfg, "dark", directory, social=True), str(ASSETS / "social-dark.png"))
        print("[ok] Wrote social-dark.png")


if __name__ == "__main__":
    main()
