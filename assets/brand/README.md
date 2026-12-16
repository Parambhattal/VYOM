# VYOM brand

| File | What it is |
|---|---|
| `vyom-logo-on-dark.svg` | Wordmark with orbit, white letters (for dark backgrounds). Exported as `../vyom-logo-dark.png`. |
| `vyom-logo-on-light.svg` | Same, navy letters (for light backgrounds). Exported as `../vyom-logo-light.png`. |
| `vyom-cursor.svg` / `.png` | The companion cursor: a comet star whose long ray is the pointer tip (hotspot at 3,3 in a 28 pt box), inside a tilted orbit. |
| `vyom-icon.svg` / `vyom-icon-1024.png` / `vyom.ico` | App icon. `app/Resources/AppIcon.icns`, `docs/favicon.svg` and `clients/linux/packaging/vyom.svg` are made from it. |
| `vyom-og.svg` | Social preview, exported as `docs/og.png`. |

Colours: blue `#2563FF`, cyan `#14E0F5` / `#22D3EE`, deep `#1D3FD8`, night `#070B18`, navy ink `#0B1533`.

The cursor geometry is the same path in `app/Sources/VyomClient/UI/BuddyViews.swift` (`DropShape`), the menu-bar icon in `app/Sources/VyomApp/main.swift` (`StatusIcon`) and `vyom-cursor.svg`:

```
M3 3 C11.06 9.57 18.85 12.04 23.5 9.5 C20.34 13.53 20.72 19.23 24.5 24.5
     C19.23 20.72 13.53 20.34 9.5 23.5 C12.04 18.85 9.57 11.06 3 3 Z
```

To rebuild the PNGs, open an SVG in a browser and export it, or use any SVG renderer (for example `rsvg-convert -w 2160 vyom-logo-on-dark.svg > ../vyom-logo-dark.png`). To rebuild the `.icns` from the 1024 px PNG with Pillow: `python -c "from PIL import Image; Image.open('vyom-icon-1024.png').save('../../app/Resources/AppIcon.icns')"`.
