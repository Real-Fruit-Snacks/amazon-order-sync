"""Draw the usage guide illustration in docs/assets/slip-dark.svg and slip-light.svg.

A packing slip for a made-up order sits next to the note the server wrote for it. In a single pass a
scan runs down the next order's slip, each field lights as the scan reaches it, the frontmatter lines
that came from that field print, and the folder it was filed in appears above. Each scan takes under three seconds. The first order returns and stays on screen. The SVG's base styles are the first frame (the October order, complete), which is what a
viewer that skips the animation shows.

The slips come from tools/samples.json and the notes from docs/samples/, which
tools/make-samples.mjs writes by running the real server, so run that first when either changes.
Text is converted to paths from the page's fonts (docs/fonts), because an SVG shown through <img>
can't load fonts. Run from the repo root:

    python -m pip install -r tools/requirements-art.txt
    python tools/make-slip.py
"""
import json
import os
import sys

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FONTS = os.path.join(ROOT, "docs", "fonts")
OUT = os.path.join(ROOT, "docs", "assets")

# RFS Cyclorama Dawn v3.1.2 (LX 263 Dark and LX 512 Light). The slip is paper in both.
THEMES = {
    "dark": {"bg": "#050507", "line": "#333441", "file": "#08080B", "tab": "#14141A", "ink": "#F4F5F8", "mute": "#B3B5C0",
             "key": "#74B8E8", "yes": "#3DDC97", "no": "#FF5C6C", "ember": "#FF9254", "steel": "#1F547A", "beacon": "#F06E2B",
             "paper": "#F4F5F8", "pink": "#050507", "pmint": "#127247", "beam": "#FF9254", "hl": "#FFC247"},
    "light": {"bg": "#F5F7F9", "line": "#CBD3DD", "file": "#FFFFFF", "tab": "#E3E8EE", "ink": "#0D1016", "mute": "#474D59",
              "key": "#164669", "yes": "#127247", "no": "#B91C2E", "ember": "#AD3D0A", "steel": "#164669", "beacon": "#BD4811",
              "paper": "#FFFFFF", "pink": "#0D1016", "pmint": "#127247", "beam": "#AD3D0A", "hl": "#FFC247"},
}

W, H = 1000, 580
CYCLE = 14.0
SHOW = [0, 1]                 # the two orders in the illustration
SWITCH = [(2.5, 1), (9.0, 0)]  # (time, order index): a new slip arrives and is scanned
SCAN_DELAY, SCAN, LINE_GAP, SETTLE = 0.2, 1.9, 0.065, 0.45

# Which slip field each frontmatter key comes from (as on the page).
FIELD = {"type": "order_id", "order_id": "order_id", "date": "date", "total": "total", "status": "status", "ship_to": "ship_to"}

CODE39 = {"0": "000110100", "1": "100100001", "2": "001100001", "3": "101100000", "4": "000110001",
          "5": "100110000", "6": "001110000", "7": "000100101", "8": "100100100", "9": "001100100",
          "-": "010000101", "*": "010010100"}

_fonts, _glyphs = {}, {}


def font(file, **axes):
    key = (file, tuple(sorted(axes.items())))
    if key not in _fonts:
        _fonts[key] = instantiateVariableFont(TTFont(os.path.join(FONTS, file)), axes)
    return key


STENCIL = "big-shoulders-stencil-latin.woff2"
SANS = "albert-sans-latin.woff2"
MONO = "azeret-mono-latin.woff2"
F = {
    "route": font(STENCIL, wght=800),
    "label": font(MONO, wght=600),
    "value": font(SANS, wght=650),
    "mono": font(MONO, wght=400),
    "monob": font(MONO, wght=600),
}


def advance(s, size, fkey, ls=0.0):
    f = _fonts[fkey]
    cmap, hmtx, upm = f.getBestCmap(), f["hmtx"], f["head"].unitsPerEm
    return sum(hmtx[cmap[ord(c)]][0] for c in s) * size / upm + ls * size * (len(s) - 1)


def text(s, x, y, size, fkey, fill, ls=0.0, anchor="start"):
    """Paths for s with its baseline at y; ls is letter spacing in em."""
    f = _fonts[fkey]
    gs, cmap, upm = f.getGlyphSet(), f.getBestCmap(), f["head"].unitsPerEm
    if anchor != "start":
        x -= advance(s, size, fkey, ls) * (1 if anchor == "end" else 0.5)
    k, pen, uses = size / upm, 0.0, []
    for ch in s:
        if ord(ch) not in cmap:
            sys.exit(f"no glyph for {ch!r}")
        name = cmap[ord(ch)]
        gkey = (fkey, name)
        if gkey not in _glyphs:
            p = SVGPathPen(gs, ntos=lambda v: str(round(v)))
            gs[name].draw(p)
            _glyphs[gkey] = (f"g{len(_glyphs)}", p.getCommands())
        gid, d = _glyphs[gkey]
        if d:
            uses.append(f'<use href="#{gid}" x="{round(pen)}"/>')
        pen += gs[name].width + ls * upm
    return f'<g fill="{fill}" transform="translate({x:.1f} {y:.1f}) scale({k:.5f} {-k:.5f})">{"".join(uses)}</g>'


def barcode(s, x, y, w, h, fill):
    rects, pos = [], 0
    for ch in f"*{s}*":
        for i, bit in enumerate(CODE39[ch]):
            wd = 2 if bit == "1" else 1
            if i % 2 == 0:
                rects.append((pos, wd))
            pos += wd
        pos += 1
    total = pos - 1
    d = "".join(f"M{a} 0h{b}v1h-{b}z" for a, b in rects)
    return f'<path fill="{fill}" transform="translate({x} {y}) scale({w / total:.5f} {h})" d="{d}"/>'


def pct(t):
    return f"{t / CYCLE * 100:.3f}%"


def toggle(name, windows):
    """step-end keyframes that show an element only inside the (start, end) windows."""
    shown = lambda t: int(any(a <= t < b for a, b in windows))
    points = sorted({0.0} | {t for w in windows for t in w if 0 < t < CYCLE})
    return f"@keyframes {name}{{" + "".join(f"{pct(t)}{{opacity:{shown(t)}}}" for t in points) + f"100%{{opacity:{shown(0.0)}}}}}"


def flash(name, times, peak=1.0, fade=0.6):
    """Linear keyframes: jump to `peak` at each time, fade out over `fade` seconds."""
    ks = ["0%{opacity:0}"]
    for t in times:
        ks += [f"{pct(t - 0.001)}{{opacity:0}}", f"{pct(t)}{{opacity:{peak}}}", f"{pct(t + fade)}{{opacity:0}}"]
    return f"@keyframes {name}{{" + "".join(ks) + "100%{opacity:0}}"


def _tokenize_val(val):
    toks, i = [], 0
    while i < len(val):
        c = val[i]
        if c == '"':
            j = i + 1
            while j < len(val) and val[j] != '"':
                j += 2 if val[j] == "\\" else 1
            toks.append((val[i:j + 1], "ink")); i = j + 1
        elif c in "[],":
            toks.append((c, "mute")); i += 1
        elif val.startswith("true", i):
            toks.append(("true", "yes")); i += 4
        elif val.startswith("false", i):
            toks.append(("false", "no")); i += 5
        else:
            toks.append((c, "ink")); i += 1
    return toks


def note_lines(md):
    """The note's frontmatter and its first heading, as (field, [(token, kind)])."""
    out, fence = [], 0
    for line in md.split("\n"):
        if line == "---":
            fence += 1
            out.append(("order_id" if fence == 1 else "items", [(line, "rule")]))
            if fence == 2:
                continue
        elif fence == 1:
            key, _, val = line.partition(": ")
            field = FIELD.get(key, "items")
            if len(line) > 60 and val.startswith("[") and '", "' in val:
                parts = val.split('", "')
                indent = " " * (len(key) + 3)
                for idx, part in enumerate(parts):
                    if idx == 0:
                        seg = part + '",'
                        out.append((field, [(key, "key"), (": ", "ink")] + _tokenize_val(seg)))
                    else:
                        seg = '"' + part + ("," if idx < len(parts) - 1 else "")
                        out.append((field, [(indent, "ink")] + _tokenize_val(seg)))
            else:
                out.append((field, [(key, "key"), (": ", "ink")] + _tokenize_val(val)))
        elif fence >= 2 and line.startswith("# "):
            out.append(("body", [(line, "head")]))
            break
    return out


def build(theme, orders, notes):
    c = THEMES[theme]
    o = [(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" role="img" '
          'aria-labelledby="order-title order-desc">'),
         '<title id="order-title">From packing slip to Markdown</title>',
         ('<desc id="order-desc">A sample order becomes a local note. The order date sets the folder. '
          'The note includes the price, delivery status and items.</desc>')]
    css, base = [], []

    sx, sy, sw = 40, 108, 340          # slip
    fx, fy, fw = 404, 108, 556         # file
    fh = H - 36 - fy
    tab = 44

    def field_layout(order):
        rows = [("order_id", 0, 98), ("row", 98, 58), ("status", 156, 58), ("ship_to", 214, 56)]
        items_h = 34 + 66 * len(order["items"])
        rows.append(("items", 270, max(items_h, fh - 270)))
        return rows

    # --- the desk, the file window ---
    o.append(f'<defs><clipPath id="plate"><rect x="0.5" y="0.5" width="{W - 1}" height="{H - 1}" rx="12"/></clipPath>'
             f'<linearGradient id="hz" x1="0" y1="0" x2="1" y2="0"><stop offset="0%" stop-color="{c["steel"]}"/><stop offset="100%" stop-color="{c["beacon"]}"/></linearGradient>'
             f'<clipPath id="win"><rect x="{fx}" y="{fy}" width="{fw}" height="{fh}" rx="6"/></clipPath>'
             f'<linearGradient id="fadev" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="{c["file"]}" stop-opacity="0"/><stop offset="1" stop-color="{c["file"]}"/></linearGradient></defs>')
    o.append(f'<rect x="0.5" y="0.5" width="{W - 1}" height="{H - 1}" rx="12" fill="{c["bg"]}" stroke="{c["line"]}"/>')
    o.append(f'<rect x="1" y="1" width="{W - 2}" height="3" fill="url(#hz)" clip-path="url(#plate)"/>')
    o.append(text("AMAZON ORDER SYNC", W - 40, 50, 11, F["label"], c["mute"], ls=0.1, anchor="end"))
    o.append(text("SAMPLE ORDERS", W - 40, 70, 11, F["label"], c["mute"], ls=0.1, anchor="end"))
    o.append(f'<rect x="{fx + .5}" y="{fy + .5}" width="{fw - 1}" height="{fh - 1}" rx="6" fill="{c["file"]}" stroke="{c["line"]}"/>')
    o.append(f'<g clip-path="url(#win)"><rect x="{fx}" y="{fy}" width="{fw}" height="{tab}" fill="{c["tab"]}"/></g>')
    o.append(f'<rect x="{fx}" y="{fy + tab}" width="{fw}" height="1" fill="{c["line"]}"/>')

    # --- timing ---
    scans = {}       # order index -> list of scan start times
    for t, i in SWITCH:
        scans.setdefault(i, []).append(t + SCAN_DELAY)
    shown_slip = {i: [] for i in SHOW}
    marks = [0.0] + [t for t, _ in SWITCH] + [CYCLE]
    owner = [0] + [i for _, i in SWITCH]
    for k in range(len(owner)):
        shown_slip[owner[k]].append((marks[k], marks[k + 1]))

    for i in SHOW:
        order = orders[i]
        rel = next(k for k in notes if k.endswith(f"/Order-{order['order_id']}.md"))
        folder, fname = rel.rsplit("/", 1)
        lines = note_lines(notes[rel])
        layout = field_layout(order)
        slip_h = fh
        win = shown_slip[i]
        cls = f"o{i}"

        # When does each field get scanned, and each line print?
        field_t = {}
        for name, top, _ in layout:
            for t0 in scans.get(i, []):
                names = ["date", "total"] if name == "row" else [name]
                for nm in names:
                    field_t.setdefault(nm, []).append(t0 + SCAN * (top + 12) / slip_h)
        line_t, count = [], {}
        for f_, _ in lines:
            ts = []
            for n, t0 in enumerate(field_t.get(f_, [])) if f_ != "body" else enumerate(scans.get(i, [])):
                if f_ == "body":
                    ts.append(t0 + SCAN + 0.15)
                else:
                    ts.append(t0 + LINE_GAP * count.get((f_, n), 0))
                    count[(f_, n)] = count.get((f_, n), 0) + 1
            line_t.append(ts)
        done = [t0 + SCAN + SETTLE for t0 in scans.get(i, [])]

        # visibility windows
        def visible_after(starts, win=win, i=i):
            """Visible from each start until the slip leaves; plus the opening frame if this order owns it."""
            w = []
            for a, b in win:
                if a == 0.0 and i == owner[0]:
                    w.append((a, b) if not any(a < s < b for s in starts) else (a, min(s for s in starts if a < s < b)))
                for s in starts:
                    if a <= s < b:
                        w.append((s, b))
            return w
        css.append(toggle(f"{cls}", win)); base.append((cls, win))
        for n, ts in enumerate(line_t):
            name = f"{cls}l{n}"; w = visible_after(ts)
            css.append(toggle(name, w)); base.append((name, w))
        for name, w in ((f"{cls}r", visible_after(done)), (f"{cls}s", visible_after(done))):
            css.append(toggle(name, w)); base.append((name, w))
        wr = [(a, d) for a in scans.get(i, []) for d in done if d > a and d - a < 3]
        wr = [(a - SCAN_DELAY, d) for a, d in wr]
        css.append(toggle(f"{cls}w", wr)); base.append((f"{cls}w", wr))
        for nm, ts in field_t.items():
            css.append(flash(f"{cls}h{nm}", ts, peak=0.6, fade=0.7))
        css.append("@keyframes " + f"{cls}scan{{0%{{opacity:0;transform:translateY(0)}}" + "".join(
            f"{pct(t0 - 0.001)}{{opacity:0;transform:translateY(0)}}{pct(t0)}{{opacity:1;transform:translateY(0)}}"
            f"{pct(t0 + SCAN)}{{opacity:1;transform:translateY({slip_h - 3}px)}}{pct(t0 + SCAN + 0.001)}{{opacity:0;transform:translateY({slip_h - 3}px)}}"
            for t0 in scans.get(i, [])) + "100%{opacity:0;transform:translateY(0)}}")

        # --- the route: the folder this note was filed in ---
        _, year, month = folder.split("/")
        x = 40
        parts = [("ORDERS", c["mute"]), ("/", c["ember"]), (year, c["mute"]), ("/", c["ember"]), (month.upper(), c["ink"])]
        g = []
        for s, col in parts:
            g.append(text(s, x, 76, 44, F["route"], col, ls=0.055))
            x += advance(s, 44, F["route"], 0.055) + 10
        o.append(f'<g class="{cls}r">' + "".join(g) + "</g>")

        # --- the slip ---
        g = [f'<g class="{cls}">', f'<rect x="{sx + 1}" y="{sy + 1}" width="{sw - 2}" height="{slip_h - 2}" rx="5" fill="{c["paper"]}" stroke="{c["pink"]}" stroke-width="2"/>']
        for name, top, h in layout:
            for nm in (["date", "total"] if name == "row" else [name]):
                hx, hw = (sx + 2, sw - 4)
                if name == "row":
                    hx, hw = (sx + 2, 186) if nm == "date" else (sx + 190, sw - 192)
                g.append(f'<rect class="{cls}h{nm}" x="{hx}" y="{sy + top + 2}" width="{hw}" height="{h - 2}" fill="{c["hl"]}" opacity="0"/>')
            if top:
                g.append(f'<rect x="{sx}" y="{sy + top}" width="{sw}" height="2" fill="{c["pink"]}"/>')
        g.append(f'<rect x="{sx + 188}" y="{sy + 98}" width="2" height="58" fill="{c["pink"]}"/>')
        lx = sx + 16
        g.append(text("ORDER NUMBER", lx, sy + 24, 10, F["label"], c["pink"], ls=0.08))
        g.append(f'<rect x="{sx + sw - 134}" y="{sy + 11}" width="118" height="19" rx="2" fill="none" stroke="{c["pink"]}" stroke-width="1.5"/>')
        g.append(text("SAMPLE ORDER", sx + sw - 75, sy + 24.5, 9.5, F["label"], c["pink"], ls=0.06, anchor="middle"))
        g.append(text(order["order_id"], lx, sy + 55, 21, F["monob"], c["pink"], ls=0.01))
        g.append(barcode(order["order_id"], lx, sy + 64, sw - 32, 22, c["pink"]))
        g.append(text("ORDER PLACED", lx, sy + 98 + 21, 9.5, F["label"], c["pink"], ls=0.08))
        g.append(text(order["date"], lx, sy + 98 + 44, 15.5, F["value"], c["pink"]))
        g.append(text("TOTAL", sx + 204, sy + 98 + 21, 9.5, F["label"], c["pink"], ls=0.08))
        g.append(text(order["total"], sx + 204, sy + 98 + 44, 15.5, F["value"], c["pink"]))
        g.append(text("STATUS", lx, sy + 156 + 21, 9.5, F["label"], c["pink"], ls=0.08))
        g.append(text(order["status"], lx, sy + 156 + 46, 16, F["value"], c["pink"]))
        g.append(text("SHIP TO", lx, sy + 214 + 21, 9.5, F["label"], c["pink"], ls=0.08))
        g.append(text(order["ship_to"], lx, sy + 214 + 44, 15.5, F["value"], c["pink"]))
        n = len(order["items"])
        g.append(text(f"{n} ITEM" + ("S" if n > 1 else ""), lx, sy + 270 + 21, 9.5, F["label"], c["pink"], ls=0.08))
        iy = sy + 270 + 45
        for k, it in enumerate(order["items"]):
            if k:
                g.append(f'<path d="M{lx} {iy - 15}H{sx + sw - 16}" stroke="{c["pink"]}" stroke-opacity=".55" stroke-dasharray="4 3"/>')
            g.append(text(f"{k + 1:02d}", lx, iy, 11, F["monob"], c["pink"]))
            g.append(text(it["name"], lx + 28, iy, 13.5, F["value"], c["pink"]))
            g.append(text(f'{it["brand"]} · {it["current_price"]} · {it["asin"]}', lx + 28, iy + 18, 10, F["mono"], c["pink"]))
            posted = it.get("is_reviewed") and it.get("review_title")
            badge, color = ("[ok]", c["pmint"]) if posted else ("[ ]", c["pink"])
            label = f'Reviewed · {it["review_rating"]} of 5' if posted else "No review yet"
            g.append(text(badge, lx + 28, iy + 38, 10, F["monob"], color))
            g.append(text(label, lx + 61, iy + 38, 10.5, F["mono"], c["pink"]))
            iy += 66
        g.append(f'<rect class="{cls}scan" x="{sx - 2}" y="{sy}" width="{sw + 4}" height="3" fill="{c["beam"]}" opacity="0"/>')
        g.append("</g>")
        o.append("".join(g))

        # --- the file tab: path, then Writing or Saved ---
        dirpart = folder + "/"
        tx = fx + 56
        g = [text("[md]", fx + 14, fy + 26, 11, F["monob"], c["key"]),
             text(dirpart, tx, fy + 26, 11, F["mono"], c["mute"]),
             text(fname, tx + advance(dirpart, 11, F["mono"]), fy + 26, 11, F["monob"], c["ink"])]
        o.append(f'<g class="{cls}">' + "".join(g) + "</g>")
        for state, color, mark, word in (("s", c["yes"], "[ok]", "Saved"),
                                         ("w", c["ember"], "[i]", "Writing")):
            label_size = 11
            gap, pad = 6, 9
            width = (advance(word, label_size, F["monob"]) + advance(mark, label_size, F["monob"])
                     + 2 * pad + gap)
            left = fx + fw - width - 12
            if tx + advance(dirpart + fname, 11, F["monob"]) > left - 12:
                raise ValueError("Leave a gap between the filename and its status")
            g = [(f'<rect x="{left:.1f}" y="{fy + 9}" width="{width:.1f}" height="26" '
                  f'rx="4" fill="{c["file"]}" stroke="{c["line"]}"/>'),
                 text(mark, left + pad, fy + 26, label_size, F["monob"], color),
                 text(word, left + width - pad, fy + 26, label_size, F["monob"], c["ink"], anchor="end")]
            o.append(f'<g class="{cls}{state}">' + "".join(g) + "</g>")

        # --- the note ---
        g = []
        ly, step, size = fy + tab + 24, 20.3, 12.4
        for n, (f_, toks) in enumerate(lines):
            x = fx + 16
            parts = []
            for s, kind in toks:
                col = {"key": c["key"], "ink": c["ink"], "mute": c["mute"], "yes": c["yes"], "no": c["no"], "rule": c["mute"], "head": c["ink"]}[kind]
                parts.append(text(s, x, ly + n * step, size, F["monob"] if kind == "head" else F["mono"], col))
                x += advance(s, size, F["mono"])
            g.append(f'<g class="{cls}l{n}">' + "".join(parts) + "</g>")
        o.append('<g clip-path="url(#win)">' + "".join(g) + "</g>")

    # Leave a dedicated footer below the outlined Markdown sample.
    o.append(f'<g clip-path="url(#win)"><rect x="{fx}" y="{fy + fh - 46}" width="{fw}" height="46" fill="url(#fadev)"/></g>')
    o.append(f'<rect x="{fx + 1}" y="{fy + fh - 39}" width="{fw - 2}" height="1" fill="{c["line"]}"/>')
    o.append(text("Each item has a section for features and your review.", fx + 16, fy + fh - 15,
                  12.5, F["value"], c["mute"]))

    rules = "".join(f".{k}{{animation:{k} {CYCLE}s step-end 1 both}}" for k, _ in base)
    for i in SHOW:
        rules += f".o{i}scan{{animation:o{i}scan {CYCLE}s linear 1 both}}"
        rules += "".join(f".o{i}h{nm}{{animation:o{i}h{nm} {CYCLE}s linear 1 both}}" for nm in ("order_id", "date", "total", "status", "ship_to", "items"))
    first = "".join(f".{k}{{opacity:{1 if any(a == 0.0 for a, _ in w) else 0}}}" for k, w in base)
    o.insert(3, f"<style>{first}@media (prefers-reduced-motion:no-preference){{{''.join(css)}{rules}}}</style>")
    defs = "".join(f'<path id="{gid}" d="{d}"/>' for gid, d in _glyphs.values() if d)
    o.insert(4, f"<defs>{defs}</defs>")
    o.append("</svg>")
    return "".join(o)


with open(os.path.join(ROOT, "tools", "samples.json"), encoding="utf-8") as fh:
    orders = json.load(fh)["orders"]
notes = {}
for dirpath, _, files in os.walk(os.path.join(ROOT, "docs", "samples", "Orders")):
    for name in files:
        if not name.endswith(".md"):
            continue
        p = os.path.join(dirpath, name)
        with open(p, encoding="utf-8") as fh:
            notes[os.path.relpath(p, os.path.join(ROOT, "docs", "samples")).replace(os.sep, "/")] = fh.read()
for theme in THEMES:
    _glyphs.clear()
    path = os.path.join(OUT, f"slip-{theme}.svg")
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(build(theme, orders, notes) + "\n")
    print(f"[ok] Wrote {os.path.relpath(path, ROOT)} ({os.path.getsize(path) // 1024} KB)")
