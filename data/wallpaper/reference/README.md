# halfling wallpaper (bar field)

A field of short rounded bars, mostly dark gray with a few in the accent color,
fading out toward the top left. The halfling logo sits in the bottom-right corner.

## Files

| File | What it is |
| --- | --- |
| `halfling-wallpaper.svg` | The wallpaper at 3840x2160 with the default accent `#F5A524`. |
| `generate_wallpaper.py` | The generator. Python 3, standard library only. |
| `halfling-logo.svg` | The logo the generator places in the corner (wordmark already converted to outlines). |
| `preview.png` | A 1920x1080 render of the wallpaper. |

## Changing the accent color

The accent is set in exactly one place: the `color` of the root `<svg>` element.

```xml
<svg ... color="#F5A524" style="color: var(--accent, #F5A524)">
```

- Every accent shape (the accent bars and the orange half of the logo) uses `fill="currentColor"`.
- Lighter and darker accent tones are the same accent with a white or black overlay
  at some opacity, so the tones follow whatever accent is set.

Three ways to restyle:

1. **Rewrite the file in place.** Replace both occurrences of the hex value on the
   first line, for example:
   `sed -i '1s/#F5A524/#3FA7F5/g' halfling-wallpaper.svg`
   (If the accent has already been changed, match the current value instead.)
2. **Regenerate.** `python3 generate_wallpaper.py --accent "#3FA7F5"`
3. **CSS, where the SVG is inlined in HTML.** Set the custom property `--accent` on an
   ancestor element. Renderers that do not support `var()` (librsvg, for example)
   ignore the `style` and use the `color` attribute, so options 1 and 2 work everywhere.

## Generator options

```
python3 generate_wallpaper.py [--width 3840] [--height 2160] [--accent "#F5A524"]
                              [--seed 3] [--logo halfling-logo.svg] [-o halfling-wallpaper.svg]
```

- `--width` / `--height`: output size. The layout is authored on a 1080-unit-tall
  canvas and scaled, so any aspect ratio works; wider screens get more bars per row.
- `--seed`: the arrangement. The shipped wallpaper is seed 3. The same seed and size
  always produce the same file.
- `--logo`: any SVG with a `viewBox`. Fills of `#F5A524` in it are converted to
  `currentColor` so they follow the accent.

The tunable design values (bar height, row spacing, bar widths, share of accent bars,
tone range, grays, logo size and margins) are constants at the top of the script.

## Notes

- The SVG uses only plain rectangles, groups, and opacity: no filters, gradients, or
  scripts, so it renders quickly and the same way in browsers and in librsvg.
- The background is `#0b0c0f`; the non-accent half of the logo is `#ECEAE4`.
- The wordmark is IBM Plex Sans SemiBold, converted to outlines. IBM Plex is licensed
  under the SIL Open Font License 1.1.
