#!/usr/bin/env python3
"""Generate the halfling "bar field" wallpaper as an SVG.

The wallpaper is a field of short rounded bars (like code seen from far away),
mostly dark gray with a few bars in the accent color, fading out toward the
top-left corner. The halfling logo sits in the bottom-right corner.

Standard library only. Example:

    python3 generate_wallpaper.py                       # 3840x2160, default accent
    python3 generate_wallpaper.py --accent "#3FA7F5"    # bake in another accent
    python3 generate_wallpaper.py --width 3440 --height 1440 --seed 7 -o ultrawide.svg

How the accent works
--------------------
The accent is set exactly once, as the `color` of the root <svg> element.
Every accent-colored shape uses fill="currentColor". Lighter and darker accent
tones are the same accent with a white or black overlay at some opacity, so
they follow whatever accent is set. To restyle an existing file without
regenerating it, rewrite the one `color="#RRGGBB"` attribute (and the matching
fallback inside `style="color: var(--accent, #RRGGBB)"`) on the first line.
Where the SVG is inlined in HTML, setting the CSS custom property `--accent`
on an ancestor also works.
"""

import argparse
import random
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent

# Design units: the layout is authored on a 1080-unit-tall canvas and scaled.
BASE_H = 1080

BACKGROUND = "#0b0c0f"
GRAYS = ["#1b1e24", "#22262d", "#2a2f37"]   # bar grays, picked at random per bar
LOGO_INK = "#ECEAE4"                        # the non-accent half of the logo

# Bar field parameters (design units).
BAR_HEIGHT = 12
ROW_PITCH = 26            # distance from one row's top to the next
BAR_GAP = 12              # horizontal gap between bars in a row
BAR_WIDTHS = (40, 70, 110, 160, 220)
SIDE_PADDING = 60
ROW_INDENTS = (0, 0, 40, 80)
FILL_PROBABILITY = 0.8    # chance that a slot in a row actually gets a bar
ROW_BREAK_PROBABILITY = 0.12   # chance that a row stops early after any bar
ACCENT_PROBABILITY = 0.07      # share of bars drawn in the accent color
ACCENT_TONE_RANGE = (-0.6, 0.25)   # <0 darkens with black, >0 lightens with white

# Logo placement (design units).
LOGO_WIDTH = 300
LOGO_MARGIN_RIGHT = 90
LOGO_MARGIN_BOTTOM = 80
LOGO_CLEAR_X = 50         # keep bars this far away from the logo
LOGO_CLEAR_Y = 40


def load_logo(path):
    """Return (viewBox string, width, height, inner markup) of the logo SVG.

    The logo file uses #F5A524 for its accent parts; those become currentColor
    so the logo follows the wallpaper's accent.
    """
    text = Path(path).read_text()
    view_box = re.search(r'viewBox="([^"]+)"', text).group(1)
    _, _, width, height = (float(v) for v in view_box.split())
    inner = re.search(r"<svg[^>]*>(.*)</svg>", text, re.S).group(1)
    inner = re.sub(r"<title>.*?</title>", "", inner, flags=re.S)
    inner = re.sub(r"#F5A524", "currentColor", inner, flags=re.I)
    return view_box, width, height, inner


def build(width, height, accent, seed, logo_path):
    scale = height / BASE_H
    design_w = width / scale            # canvas width in design units
    rng = random.Random(seed)

    view_box, logo_w, logo_h, logo_inner = load_logo(logo_path)
    logo_height = LOGO_WIDTH * logo_h / logo_w
    logo_x = design_w - LOGO_MARGIN_RIGHT - LOGO_WIDTH
    logo_y = BASE_H - LOGO_MARGIN_BOTTOM - logo_height

    radius = min(BAR_HEIGHT / 2, max(4, BAR_HEIGHT * 0.36))
    left, right = SIDE_PADDING, design_w - SIDE_PADDING
    parts = []

    for y in range(40, BASE_H - 20, ROW_PITCH):
        x = left + rng.choice(ROW_INDENTS)
        while x < right - 30:
            w = min(rng.choice(BAR_WIDTHS), right - x)

            # Fade: 0 at the top-left corner, 1 toward the bottom right.
            diagonal = (x / design_w) * 0.6 + (y / BASE_H) * 0.4
            opacity = max(0.0, min(1.0, (diagonal - 0.15) * 1.5))

            near_logo = (x + w > logo_x - LOGO_CLEAR_X
                         and y + BAR_HEIGHT > logo_y - LOGO_CLEAR_Y)

            if not near_logo and rng.random() < FILL_PROBABILITY and opacity > 0.03:
                geo = (f'x="{x:.0f}" y="{y}" width="{w:.0f}" '
                       f'height="{BAR_HEIGHT}" rx="{radius:.0f}"')
                if rng.random() < ACCENT_PROBABILITY:
                    bar = f'<g opacity="{opacity:.2f}"><rect {geo} fill="currentColor"/>'
                    tone = rng.uniform(*ACCENT_TONE_RANGE)
                    if abs(tone) > 0.08:
                        overlay = "#fff" if tone > 0 else "#000"
                        bar += f'<rect {geo} fill="{overlay}" opacity="{abs(tone):.2f}"/>'
                    parts.append(bar + "</g>")
                else:
                    parts.append(f'<rect {geo} fill="{rng.choice(GRAYS)}" '
                                 f'opacity="{opacity:.2f}"/>')

            x += w + BAR_GAP
            if rng.random() < ROW_BREAK_PROBABILITY:
                break

    logo = (f'<svg x="{logo_x:.0f}" y="{logo_y:.0f}" width="{LOGO_WIDTH}" '
            f'height="{logo_height:.0f}" viewBox="{view_box}">{logo_inner}</svg>')

    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {design_w:.0f} {BASE_H}" '
        f'width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice" '
        f'color="{accent}" style="color: var(--accent, {accent})">\n'
        f'<!-- halfling wallpaper (bar field). The accent is the root "color": change the '
        f'color attribute above. Accent shapes use currentColor; lighter and darker tones '
        f'are white or black overlays, so they follow the accent. -->\n'
        f'<rect width="{design_w:.0f}" height="{BASE_H}" fill="{BACKGROUND}"/>\n'
        f'<g id="bars">\n' + "\n".join(parts) + "\n</g>\n"
        f'<g id="logo">{logo}</g>\n'
        f"</svg>\n"
    )


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--width", type=int, default=3840)
    ap.add_argument("--height", type=int, default=2160)
    ap.add_argument("--accent", default="#F5A524", help="accent color as #RRGGBB")
    ap.add_argument("--seed", type=int, default=3, help="arrangement seed")
    ap.add_argument("--logo", default=str(HERE / "halfling-logo.svg"),
                    help="logo SVG to place in the bottom-right corner")
    ap.add_argument("-o", "--output", default="halfling-wallpaper.svg")
    args = ap.parse_args()

    if not re.fullmatch(r"#[0-9a-fA-F]{6}", args.accent):
        ap.error("--accent must look like #RRGGBB")

    svg = build(args.width, args.height, args.accent, args.seed, args.logo)
    Path(args.output).write_text(svg)
    print(f"wrote {args.output} ({args.width}x{args.height}, accent {args.accent}, seed {args.seed})")


if __name__ == "__main__":
    main()
