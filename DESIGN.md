# `devspot` Design Specification

Extracted from Stitch project **Devspot macOS Command Palette** (`projects/17102266639308758414`) — *devspot — macOS Sonoma/Sequoia Dark Vibrancy*.

---

## 1. Native Window & Vibrancy Materials

- **Window Container:** Borderless, non-activating floating `NSPanel` (`.nonactivatingPanel`, `.borderless`, `.fullSizeContentView`), window level `.floating`, collection behavior `[.canJoinAllSpaces, .fullScreenAuxiliary, .transient]`, `isOpaque = false`, `backgroundColor = .clear`, `hasShadow = true`.
- **Dimensions:** Fixed **`680pt` width**, **`460pt` max height** (460pt fixed when contextual action popover is visible), centered on the active screen (`Option + Space` global hotkey toggle). No window title bar, no traffic light buttons, no sidebars.
- **Outer Panel Material:** Replace opaque hex fills with native **`NSVisualEffectView`** using `.hudWindow` material (`blendingMode = .behindWindow`, `state = .active`, dark appearance `.darkAqua`), approximating `#1C1C1E` at ~82% opacity with native macOS backdrop blur.
- **Contextual Action Popover Material:** Native **`NSVisualEffectView`** using `.popover` material (`blendingMode = .withinWindow` or `.behindWindow`, `state = .active`, `.darkAqua`) with subtle `#2C2C2E` tint (`92%` equivalence), `10pt` corner radius, `1px` inner border (`white @ 12%`), and ambient drop shadow.
- **Hairline Borders & Dividers:**
  - Outer panel border: `1px` `rgba(255, 255, 255, 0.12)`
  - Internal section/menu dividers: `1px` `rgba(255, 255, 255, 0.08)`
  - Pill/keycap border: `1px` `rgba(255, 255, 255, 0.08)`

---

## 2. Color Tokens

| Token | Hex / RGBA | SwiftUI / AppKit Usage |
|---|---|---|
| `primary` | `#005DB8` | Primary brand blue |
| `on-primary` | `#FFFFFF` | Foreground on primary |
| `system-blue` | `#0A84FF` | Search caret, active action popover row fill, `docker` mode prefix icon & pill text, `docker` prefix pill background (`#0A84FF` @ 20%) |
| `system-green` | `#30D158` | Running container dot, `Running` badge text & background (`#30D158` @ 15%) |
| `system-gray` | `#8E8E93` | Stopped container dot, inactive search/row icons, secondary header labels |
| `surface-dim` | `#0D0D0F` | Reference dim scrim behind panel (browser/preview only) |
| `surface` | `#1C1C1E` | Reference dark vibrancy base (replaced by `.hudWindow` `NSVisualEffectView`) |
| `surface-container` | `#2C2C2E` | Keycaps (`ESC`, `↵`, `Tab`, `⌘K`), manifest pills (`Cargo.toml`, `go.mod`), `Stopped` pill, breadcrumb chip |
| `on-surface` | `#FFFFFF` | Primary row titles, search query text, active popover row text |
| `on-surface-muted` | `#AEAEB2` | Subtitles, mono file paths, container metadata, category labels, keycap text, footer hints |
| `on-surface-variant` | `#8E8E93` | Placeholder text, subdued metadata |
| `outline` | `#3A3A3C` | Structural outline token |
| `row-selected` | `rgba(255, 255, 255, 0.10)` | Highlighted search/Docker result row fill |
| `row-hover` | `rgba(255, 255, 255, 0.06)` | Hovered result row fill; popover hover `rgba(255, 255, 255, 0.08)` |
| `hairline-outer` | `rgba(255, 255, 255, 0.12)` | Outer HUD panel & popover `1px` stroke |
| `hairline-inner` | `rgba(255, 255, 255, 0.08)` | Search bar bottom divider, footer top divider, popover separator, pill borders |

---

## 3. Typography (Native macOS Mapping)

Stitch uses `Inter` (SF Pro Display substitute) and `Source Code Pro` (SF Mono substitute). In native macOS SwiftUI, map directly to system SF Pro (`.system(...)`) and SF Mono (`.system(..., design: .monospaced)`):

| Token | Font Family | Size | Weight | Line Height | Tracking | Usage |
|---|---|---|---|---|---|---|
| `headline-md` | SF Pro | `16pt` | Medium (`500`) | `22pt` | `-0.2` | Search input query text |
| `title-sm` | SF Pro | `14pt` | Semibold (`600`) | `18pt` | `-0.1` | Selected row title, Docker running container title |
| `body-sm` | SF Pro | `13pt` | Regular (`400`) | `18pt` | `0` | Unselected row titles, action menu item labels |
| `label-md` | SF Pro | `12pt` | Medium (`500`) | `16pt` | `0` | Right-aligned category tag (`Repo`, `App`, `File`, `Config`), breadcrumb title, container count |
| `label-sm` | SF Pro | `11pt` | Medium (`500`) | `14pt` | `0` | `Running`/`Stopped` badges, footer status/hints, popover section header (`ACTIONS FOR ...`) |
| `mono-sm` | SF Mono | `12pt` | Regular (`400`) | `16pt` | `0` | File/repo paths, Docker metadata line (tabular digits), `docker` prefix pill |
| `mono-xs` | SF Mono | `11pt` | Medium (`500`) | `14pt` | `0` | Keycaps (`ESC`, `↵`, `Tab`, `⌘K`, `↑↓`), manifest pills (`Cargo.toml`, `go.mod`), row action hints (`↵ Stop`, `↵ Start`) |

---

## 4. Spacing Grid, Corner Radii & Motion

- **4pt Base Grid:**
  - `grid-1 = 4pt`, `grid-2 = 8pt`, `grid-3 = 12pt`, `grid-4 = 16pt`, `grid-5 = 20pt`, `grid-6 = 24pt`.
- **Corner Radii:**
  - `keycap`: `4pt`
  - `pill`: `6pt` (badges, prefix pills, manifest pills, popover action rows)
  - `row`: `8pt` (main result rows)
  - `popover`: `10pt` (contextual actions floating menu)
  - `panel`: `14pt` (outer floating HUD)
  - `dot`: `9999pt` (capsule/circle, `8×8pt` status dot)
- **Motion:**
  - `row-select`: `80ms` ease-out
  - `panel-appear`: `160ms` cubic-bezier `(0.2, 0, 0, 1)`
  - No decorative looping animations.

---

## 5. Screen-by-Screen Layout Specifications

### Screen 1: Default Mixed Search (`devspot — Default Mixed Search`)
1. **Top Search Bar (`56pt` height, `16pt` horizontal padding, `12pt` item spacing, `1px` bottom hairline `white @ 8%`):**
   - Leading `20×20pt` SF Symbol (`magnifyingglass`, `system-gray` `#8E8E93`).
   - Borderless `TextField` (`headline-md`, `#FFFFFF` text, `#0A84FF` cursor/tint, placeholder `#8E8E93`).
   - Trailing `ESC` keycap button (`8pt` H / `2pt` V padding, `4pt` radius, `#2C2C2E`, `1px` `white @ 8%`, `mono-xs`, `#AEAEB2`).
2. **Results List (`8pt` vertical padding, `8pt` horizontal list padding, `2pt` row spacing):**
   - Single-line rows: **`44pt` height**, `12pt` horizontal padding, `8pt` corner radius (`white @ 10%` when selected, `white @ 6%` on hover).
   - Leading `16×16pt` SF Symbol icon (`folder` / `app` / `doc.text` / `gearshape`; `#FFFFFF` when selected, `#8E8E93` when unselected).
   - Middle (`12pt` from icon): `title-sm` (selected) or `body-sm` (unselected) title + `8pt` gap + truncated `mono-sm` path (`#AEAEB2`).
   - Trailing (`12pt` gap): optional manifest badge pill (e.g., `Cargo.toml`, `go.mod` in `#2C2C2E`, `6pt` radius, `1px` `white @ 8%`, `mono-xs`) + `44pt` right-aligned `label-md` category tag (`Repo`, `App`, `File`, `Config` in `#AEAEB2`).
3. **Bottom Footer Bar (`34pt` height, `16pt` horizontal padding, `1px` top hairline `white @ 8%`):**
   - Left: `label-sm` plugin status (`5 plugins ready` in `#AEAEB2`, tabular digits).
   - Right (`16pt` group spacing): `↵` keycap + `Open`, and `Tab` `/` `⌘K` keycaps + `Actions`.

### Screen 2: Docker Controller Mode (`devspot — Docker Controller Mode`)
1. **Top Search Bar (`56pt` height):**
   - Leading `20×20pt` container/cube SF Symbol (`shippingbox`, `#0A84FF`).
   - Mode prefix pill (`docker` in `#0A84FF` @ 20% fill, `6pt` radius, `8pt` H / `2pt` V padding, `mono-sm`, `#0A84FF` text).
   - Filter input (`headline-md`, e.g., `pg`).
   - Trailing `label-md` count (`2 containers`, `#AEAEB2`, tabular digits).
2. **Results List (`8pt` vertical padding, `8pt` horizontal padding, `2pt` row spacing):**
   - Two-line rows: **`48pt` height**, `12pt` horizontal padding, `8pt` corner radius.
   - Leading `8×8pt` circular status dot (`#30D158` for `Running`, `#8E8E93` for `Stopped`).
   - Middle (`12pt` from dot, `VStack` `2pt` spacing):
     - Line 1: `title-sm` (selected) / `body-sm` (unselected) container name (`#FFFFFF`).
     - Line 2: `mono-sm` truncated metadata (`<image> · id: <short_id> · <status>`, `#AEAEB2`, tabular digits).
   - Trailing (`12pt` gap):
     - Status pill (`Running`: `#30D158` @ 15% fill + `#30D158` `label-sm` text; `Stopped`: `#2C2C2E` fill + `#AEAEB2` `label-sm` text; `8pt` H / `2pt` V padding, `6pt` radius).
     - `52pt` right-aligned `mono-xs` action hint (`↵ Stop` or `↵ Start`, `#AEAEB2`).
3. **Bottom Footer Bar (`34pt` height):**
   - Left: `Docker Engine` (`label-sm`, `#AEAEB2`).
   - Right: `↵` `Toggle Start/Stop` and `⌘K` `Container Actions`.

### Screen 3: Contextual Actions Menu (`devspot — Contextual Actions Menu`)
1. **Top Search Bar (`56pt` height):**
   - Leading magnifying glass (`#8E8E93`).
   - Muted query text (`headline-md`, `#AEAEB2`) + `12pt` gap + selected-item breadcrumb chip (`8pt` H / `2pt` V padding, `6pt` radius, `#2C2C2E`, `1px` `white @ 8%` border, `label-md` `#FFFFFF` title + `mono-xs` `#AEAEB2` `· <subtitle>`).
   - Trailing `ESC` keycap.
2. **Dimmed Background List + Bottom-Right Floating Popover (`460pt` panel height):**
   - Background result list is dimmed to **`35%` opacity** and non-interactive (`allowsHitTesting(false)`).
   - Floating popover (`280pt` wide, anchored bottom-right with **`12pt` right and bottom insets**, `10pt` corner radius, `8pt` internal padding, `.popover` `NSVisualEffectView` + `1px` `white @ 12%` border + shadow):
     - Header (`8pt` H, `4pt` top, `8pt` bottom padding): uppercase `label-sm` with tracking (`ACTIONS FOR <ITEM>`, `#8E8E93`).
     - Action rows (`32pt` height, `8pt` H padding, `6pt` corner radius, `2pt` vertical gap):
       - Highlighted/selected row: solid **`#0A84FF`** fill, white `16×16pt` icon, white `body-sm` label, white `mono-xs` trailing shortcut (`↵`).
       - Unselected row: transparent (hover `white @ 8%`), `#AEAEB2` icon, `#FFFFFF` `body-sm` label, `#AEAEB2` `mono-xs` trailing shortcut (`⌘T`, `⌘⇧O`, `⌘R`, `⌘C`, etc.).
       - `1px` hairline divider (`white @ 8%`, `4pt` vertical margin) separating primary actions from utility/destructive actions (`Reveal in Finder` / `Copy Path` / `Remove Container`).
3. **Bottom Footer Bar (`34pt` height):**
   - Left: `Esc` keycap + `Back to results`.
   - Right: `↑↓` `Navigate` and `↵` `Run Action`.
