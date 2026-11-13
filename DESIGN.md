---
name: RelayDesk
description: 中转站到本地 AI 工具的安静、可靠的桥接桌面端
colors:
  relay-teal: "#126555"
  signal-teal: "#138b78"
  mist-teal: "#ddf3ec"
  morning-bg: "#f4f8f7"
  still-sidebar: "#edf5f2"
  paper-surface: "#ffffff"
  raised-fill: "#f2f7f5"
  hover-fill: "#e8f2ee"
  ink: "#213730"
  slate-muted: "#536b62"
  hairline: "#d5e3dc"
  settled-green: "#16704e"
  amber-pending: "#8b571b"
  alert-red: "#ba3449"
  night-bg: "#101b18"
  night-surface: "#192a23"
  night-ink: "#e4eee8"
  night-muted: "#a3b9ad"
  night-line: "#334d40"
  night-teal: "#80d7bb"
typography:
  title:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "24px"
    fontWeight: 600
    lineHeight: 1.25
    letterSpacing: "-0.5px"
  section:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "16px"
    fontWeight: 600
    lineHeight: 1.4
  body:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.6
  control:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "13px"
    fontWeight: 500
    lineHeight: 1.4
  caption:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
  stat:
    fontFamily: "RelayDesk Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei, sans-serif"
    fontSize: "27px"
    fontWeight: 600
    lineHeight: 1.2
    letterSpacing: "-0.8px"
    fontFeature: "tabular-nums"
rounded:
  chip: "5px"
  nav: "8px"
  control: "10px"
  card: "12px"
  panel: "18px"
spacing:
  "1": "4px"
  "2": "8px"
  "3": "12px"
  "4": "16px"
  "5": "20px"
  "6": "24px"
  "8": "32px"
components:
  button-secondary:
    backgroundColor: "{colors.raised-fill}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "8px 14px"
    size: "40px"
  button-secondary-hover:
    backgroundColor: "{colors.hover-fill}"
  button-primary:
    backgroundColor: "{colors.relay-teal}"
    textColor: "#ffffff"
    rounded: "{rounded.control}"
    padding: "8px 14px"
    size: "44px"
  button-primary-hover:
    backgroundColor: "#184c42"
  input:
    backgroundColor: "{colors.paper-surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "8px 12px"
    height: "40px"
  chip:
    backgroundColor: "{colors.raised-fill}"
    textColor: "{colors.slate-muted}"
    rounded: "{rounded.chip}"
    padding: "1px 6px"
  nav-item:
    backgroundColor: "transparent"
    textColor: "{colors.slate-muted}"
    rounded: "{rounded.nav}"
    padding: "9px 12px"
  nav-item-active:
    backgroundColor: "{colors.mist-teal}"
    textColor: "{colors.relay-teal}"
  card-target:
    backgroundColor: "{colors.paper-surface}"
    rounded: "{rounded.card}"
    padding: "20px"
---

# Design System: RelayDesk

## Overview

**Creative North Star: "The Relay Station"**

RelayDesk is a relay station: a signal arrives from the account, lands on one of several local tools, and the interface's job is to make that hand-off feel uneventful. Nothing in the chrome competes with the state it reports. The palette is morning teal on slate — cool, damp, quiet — and teal is reserved for the two moments that matter: the action the user is taking, and the current state of the relay.

The density is that of a desktop tool used daily, not a dashboard performing for a meeting. Content lives in continuous surfaces rather than a grid of floating cards; the sidebar is a blurred, glassy strip that stays out of the way, and the content area is a single column capped at 1180px. Numbers are set tabular and strong, labels stay small and muted, and status is always carried by color on a 12px caption rather than by decoration.

Motion is the station's only flourish: pages settle in with a short rise, popovers pop from their anchor, and the logo's planet and trail quietly drift. All of it is 120–300ms on one signature ease curve, and all of it disappears under `prefers-reduced-motion`.

**Key Characteristics:**
- Teal reserved for action and current state; everything else is slate, paper, and hairline.
- Continuous surfaces with hairline edges instead of floating card stacks.
- 12–14px working typography; hierarchy comes from weight and color, not size jumps.
- Status is semantic color on small text: settled green, pending amber, failed red.
- Motion is short, anchored, and optional.

## Colors

A teal-slate system in two full themes: daytime paper-and-morning-teal, and a deep-green night theme where teal glows instead of darkening.

### Primary
- **Relay Teal** (`#126555`, dark `#80d7bb`): the action color. Primary buttons, focus borders, the active nav label, balance figures. `--rd-action`, `--rd-teal`, `--rd-focus`.
- **Signal Teal** (`#138b78`): the brand accent, slightly brighter than Relay Teal. Logo ground, focus outline, toggles in the checked state, gradient accents. `--rd-brand`.
- **Mist Teal** (`#ddf3ec`, dark `#102a25`): the soft wash. Active nav background, current-state gradient start, tool icons on enabled targets. `--rd-soft`.

### Neutral
- **Morning Background** (`#f4f8f7`): the canvas; a faint teal-tinted near-white. `--rd-bg`.
- **Still Sidebar** (`#edf5f2`): the sidebar strip, rendered at 90% over a 20px backdrop blur. `--rd-sidebar`, `--rd-sidebar-glass`.
- **Paper Surface** (`#ffffff`): cards, dialogs, inputs, menus. `--rd-surface`.
- **Raised Fill** (`#f2f7f5`): secondary buttons, chips, help blocks. `--rd-raised`.
- **Ink** (`#213730`, dark `#e4eee8`): body and heading text; a green-black, never pure black. `--rd-text`.
- **Slate Muted** (`#536b62`, dark `#a3b9ad`): captions, placeholders, secondary labels. `--rd-muted`.
- **Hairline** (`#d5e3dc`, dark `#334d40`): every 1px border and divider in the system. `--rd-line`.

### Tertiary — Status
- **Settled Green** (`#16704e`), **Pending Amber** (`#8b571b`), **Alert Red** (`#ba3449`): success/synced, warning/pending, failure/danger. Soft variants at `#ddf2e6` / `#f8ecd6` / `#f9e1e5` back badges and alerts.

### Named Rules
**The Teal Rarity Rule.** Teal appears only on actions and current state. It is never used to decorate a heading, a border, or an illustration. A screen with three teal moments is already busy; the rarity is what makes them read.

**The Semantic-Only Rule.** Status colors come only from `--rd-success` / `--rd-warning` / `--rd-danger`. Status backgrounds are always `color-mix(in srgb, <semantic> 8%, var(--rd-raised))` with a 25–30% border mix — never a solid fill.

## Typography

**Display / Body Font:** RelayDesk Inter (with -apple-system, Segoe UI, PingFang SC fallbacks)
**Label/Mono Font:** system monospace stack for paths, keys, and model IDs

**Character:** One family does all the work, which matches the tool's temperament — no display face, no pairing to admire. Hierarchy is built from weight (400/500/600) and color before it is built from size, so the interface stays compact at small window sizes and in Chinese, where Inter hands over to PingFang.

### Hierarchy
- **Stat** (600, 27px, 1.2, tabular-nums, -0.8px): metric figures in the summary strip — balance, usage, model counts.
- **Title** (600, 24px, 1.25, -0.5px): page header `h1`, one per page.
- **Section** (600, 16px, 1.4): card headings and settings section titles.
- **Body** (400, 14px, 1.6): dialog body, session content, model names in lists.
- **Control** (500, 13px, 1.4): buttons, inputs, selects, sidebar labels, the global body size.
- **Caption** (400, 12px, 1.5): statuses, metadata, helper text, page-header description.

### Named Rules
**The Caption Rule.** Everything that is state or explanation is 12px muted. If a piece of text needs to be read to make a decision, it may be 13–14px and ink; everything else stays caption-sized so the one important number owns the screen.

## Layout

A fixed desktop workspace: a 34px draggable titlebar, a 212px sidebar (64px collapsed) with 20px backdrop blur, and a flexible main column. The main column is a 94px page header (title, one-line description, right-aligned header actions) separated by a hairline from scrolling content with 24px × 30px padding. Content that is forms or settings caps at 880px centered; catalogs and routing use the full width up to the 1180px page max.

Spacing follows the 4/8/12/16/20/24/32 ladder. Controls are 40px tall; primary action buttons are 44px. The sidebar is one continuous blurred strip, not a card; nav items are 46px rows with a 3px left indicator bar on the active item, offset 6px outside the row.

Responsive behavior is app-scale, not marketing-scale: below 760px the quick-bar stacks vertically; the sidebar collapses rather than the layout reflowing into a different composition.

## Elevation & Depth

Depth is a hybrid of tonal layering and one breathing shadow. Surfaces are flat at rest and separated by hairline borders and the glass sidebar. Cards carry `--rd-card-edge` (a 1px dark-teal hairline at 5% plus a 1–2px ambient shadow); the focus target card adds a teal border and a 2px teal ring at 25%. Dialogs and menus are the only lifted elements: 16px radius on paper, with a 0 10px 30px shadow under menus.

In the dark theme shadows lose visibility; the system replaces them with inset highlights (`--rd-card-edge` becomes an inset teal-white hairline). No element uses pure-black drop shadows.

### Shadow Vocabulary
- **Card edge** (`0 0 0 1px rgb(25 62 47 / 5%), 0 1px 2px rgb(25 62 47 / 5%)`): all resting cards at desktop width.
- **Sm** (`0 2px 5px rgb(25 62 47 / 4%)`): primary buttons and lightweight lift.
- **Md** (`0 8px 28px rgb(25 62 47 / 6%)`): raised panels.
- **Menu** (`0 10px 30px #0002`): popovers and menus only.
- **Lg** (`0 24px 64px rgb(12 42 31 / 16%)`): full-height overlays.
- **Pressed** (`inset 0 2px 4px rgb(0 0 0 / 12%)`): the momentary press on a button.

### Named Rules
**The Hairline Rule.** A surface is separated from its background by a 1px hairline first and a shadow second. If a shadow is doing the separating, it's too strong.

## Shapes

Corners are gently curved and deliberately inconsistent by level: chips 5px, nav rows 8px, buttons and inputs 10px, cards 12px, panels 16–18px. The logo mark sits in a 10px-rounded square. Nothing is pill-shaped and nothing is sharp; there are no clipped corners or cut-outs.

The system's recurring geometry is the left indicator bar — a 3px rounded vertical bar offset outside the active nav item, and the same gesture repeated on the current-state strip. The logo's planet-and-trail mark is the only organic form; it does not migrate into icons or illustration.

## Components

### Buttons
- **Shape:** gently curved (10px), 40px minimum height for secondary, 44px for primary.
- **Primary:** Relay Teal ground, white text, weight 600, small shadow. Hover darkens to `#184c42`.
- **Secondary:** Raised Fill ground, hairline border, ink text, weight 500. Hover fills `--rd-hover` and strengthens the border to `--rd-control-line`. Press shows an inset pressed shadow.
- **Ghost/text:** no border or ground, muted text, for dialog close and inline "forget" actions.
- **Focus:** 2px `--rd-focus` outline, offset 3px, everywhere. Disabled drops to 45–55% opacity; no position shift on hover or press.

### Chips
- **Style:** 12px caption text, muted, raised ground with a hairline border, 5px radius, max 130px with ellipsis.
- **State:** statuses are text plus a semantic-colored icon, never a filled chip; the group chips in the catalog stay neutral so model names lead.

### Cards / Containers
- **Corner Style:** cards 12px, summary strips 16px, settings panels 18px.
- **Background:** Paper Surface on the morning canvas; dialogs Paper Surface.
- **Shadow Strategy:** the card edge only (see Elevation).
- **Border:** 1px hairline, always.
- **Internal Padding:** 20px for target cards, 17px × 20px for metrics.

### Inputs / Fields
- **Style:** 40px tall, Paper Surface ground, 10px radius, border in `--rd-control-line` so the field is findable on paper.
- **Focus:** border shifts to `--rd-focus` plus a 2px 15% teal ring. No box-shadow-heavy glow.
- **Error:** inline `.rd-alert.error` block in Alert Red over a 7% wash; the field border stays neutral unless the message is field-specific.
- **Disabled:** opacity 0.55, never a different background.

### Navigation
- **Style:** a static sidebar list, no hover translate or scale. 46px rows, 8px radius, lucide icons at 18px, labels in Control type.
- **Default / hover / active:** muted label; hover is a 5% ink wash; active is a 9% teal wash with a 3px left bar and weight 600. Collapsed shows icons only, with `title` tooltips.

### Status Line (signature)
A single 12px caption where icon and color carry the whole state: settled green "已同步", amber "待同步", red with the stored reason for a failure, teal for in-flight. The same component appears in cards, dialogs, and the page kicker, which is what makes a RelayDesk screen scannable without reading.

### Dialogs
Paper surface, 16px radius, 24px padding, max 520px, header with title and a ghost close button, a muted description, and a footer where the primary action sits last and right. Dialogs pop in from their anchor in 220ms.

## Do's and Don'ts

### Do:
- **Do** route every status color through the semantic tokens; use the 8% soft wash for badge and alert backgrounds.
- **Do** separate surfaces with a 1px hairline before reaching for a shadow.
- **Do** hold teal to actions and current state; keep everything else slate, paper, and hairline.
- **Do** give every interactive element a visible 2px focus ring with 3px offset.
- **Do** set metric figures tabular and strong; keep the label above them 12px muted.
- **Do** honor `prefers-reduced-motion` for every animation, including the logo mark.

### Don't:
- **Don't** add hover translate, scale, or transition to sidebar nav items.
- **Don't** use pure black, pure gray, or pure-white-on-pure-black text; the palette is green-tinted throughout.
- **Don't** stack floating cards on the canvas; content lives in continuous surfaces.
- **Don't** use filled status blocks, emoji, or exclamation marks; status is an icon plus a caption, and copy states what happened, what it affects, and what to do next.
- **Don't** use the mark's planet or trail as a decorative motif anywhere but the logo.
