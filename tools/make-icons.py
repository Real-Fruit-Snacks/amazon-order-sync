#!/usr/bin/env python3
"""Generate all Amazon Order Sync product icons, favicons, extension icons, and Windows tray ICO
from docs/icon.svg ([dwg] rfs-06 Cyclorama Dawn parcel + Markdown sync mark).

Usage:
    python tools/make-icons.py

Writes:
    docs/{favicon.ico, apple-touch-icon.png, icon-192.png, icon-512.png, icon-maskable-512.png}
    server/icons/{icon.svg, favicon.ico, apple-touch-icon.png, icon-192.png, icon-512.png}
    browser-extension/icon-{16,48,128}.png
    tray/app.ico

Requires: resvg-py, pillow.
"""
import io
import os
import xml.etree.ElementTree as ET

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SVG_NS = "http://www.w3.org/2000/svg"
ET.register_namespace("", SVG_NS)


def _local(el):
    return el.tag.split("}", 1)[-1] if "}" in el.tag else el.tag


def square_svg(svg_str: str, inner_scale: float) -> str:
    root = ET.fromstring(svg_str)
    out = ET.Element(root.tag, dict(root.attrib))
    fg = ET.Element(
        f"{{{SVG_NS}}}g",
        {"transform": f"translate(32 32) scale({inner_scale:.4f}) translate(-32 -32)"},
    )
    for child in list(root):
        tag = _local(child)
        if tag in ("defs", "title", "desc"):
            out.append(child)
        elif tag == "rect" and child.attrib.get("width") == "64" and child.attrib.get("fill") != "none":
            c = ET.fromstring(ET.tostring(child, encoding="unicode"))
            c.attrib["rx"] = "0"
            out.append(c)
        elif tag == "rect" and child.attrib.get("fill") == "none" and float(child.attrib.get("width", "0")) >= 60:
            continue
        else:
            fg.append(child)
    out.append(fg)
    return ET.tostring(out, encoding="unicode")


def render_png(svg_str: str, px: int):
    import resvg_py
    from PIL import Image

    scale = 4 if px <= 128 else 2
    raw = bytes(
        resvg_py.svg_to_bytes(
            svg_string=svg_str, width=px * scale, height=px * scale, skip_system_fonts=True
        )
    )
    im = Image.open(io.BytesIO(raw)).convert("RGBA")
    return im.resize((px, px), Image.Resampling.LANCZOS) if scale > 1 else im


def save_ico(svg_str: str, rel: str, sizes: list[int]):
    p = os.path.join(ROOT, rel)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    frames = [render_png(svg_str, s) for s in sizes]
    frames[-1].save(p, format="ICO", sizes=[(s, s) for s in sizes], append_images=frames[:-1])


def main():
    svg_path = os.path.join(ROOT, "docs", "icon.svg")
    svg_src = open(svg_path, encoding="utf-8").read().strip() + "\n"
    svg_apple = square_svg(svg_src, 0.92)
    svg_mask = square_svg(svg_src, 0.78)

    # docs/ GitHub Pages kit
    save_ico(svg_src, "docs/favicon.ico", [16, 32, 48])
    render_png(svg_apple, 180).save(os.path.join(ROOT, "docs/apple-touch-icon.png"), optimize=True)
    render_png(svg_src, 192).save(os.path.join(ROOT, "docs/icon-192.png"), optimize=True)
    render_png(svg_src, 512).save(os.path.join(ROOT, "docs/icon-512.png"), optimize=True)
    render_png(svg_mask, 512).save(os.path.join(ROOT, "docs/icon-maskable-512.png"), optimize=True)

    # server/icons/ local dashboard kit
    with open(os.path.join(ROOT, "server/icons/icon.svg"), "w", encoding="utf-8", newline="\n") as fh:
        fh.write(svg_src)
    save_ico(svg_src, "server/icons/favicon.ico", [16, 32, 48])
    render_png(svg_apple, 180).save(os.path.join(ROOT, "server/icons/apple-touch-icon.png"), optimize=True)
    render_png(svg_src, 192).save(os.path.join(ROOT, "server/icons/icon-192.png"), optimize=True)
    render_png(svg_src, 512).save(os.path.join(ROOT, "server/icons/icon-512.png"), optimize=True)

    # browser-extension/ & tray/app.ico
    for px in (16, 48, 128):
        render_png(svg_src, px).save(os.path.join(ROOT, f"browser-extension/icon-{px}.png"), optimize=True)
    save_ico(svg_src, "tray/app.ico", [16, 20, 24, 32, 40, 48, 64, 128, 256])
    print("[ok] regenerated docs/, server/icons/, browser-extension/, and tray/app.ico from docs/icon.svg")


if __name__ == "__main__":
    main()
