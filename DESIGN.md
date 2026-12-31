# Daily Stock Analysis Design System

This document is the design contract for the Native Shell rewrite. Screens and
features use the official `nsh-ui` component library, the `nsh-icon-lucide`
icon set, and the semantic tokens in `theme.json`. `src/components` holds only
shared product compositions and domain components, never a renamed copy of a
library control.

## Product Intent

Daily Stock Analysis is a decision workspace, not a marketing dashboard. The
first screen should help a user answer three questions quickly:

1. What needs attention now?
2. What changed since the last review?
3. What is the next analysis or portfolio action?

The interface is calm, dense, and evidence-first. Structure comes from spacing,
typography, and hairlines before color. Red and green are reserved for market
direction and real status; primary teal identifies the current action or state.

The detailed page-by-page redesign and the NSH app references are in
[docs/UI_REDESIGN.md](docs/UI_REDESIGN.md). `nsh-ui` is the application's `ui`
layer: use its Button, Field, Select, Dialog, Sheet, DataTable, Command and
Toast directly. Its project skill in `.agents/skills/nsh-ui/` is the working
reference for components, props, variants, parts and theme tokens.

## Reference Direction

- **Longbridge Pro** is the primary workspace reference: persistent navigation,
  a dense main workspace, contextual detail, resizable panels, and an AI
  assistant attached to the current page.
- **Nex** is the reference for compact toolbars, tabs, command surfaces, and
  background activity.
- **Eta** is the reference for task state, approvals, agent runs, and artifacts.
- **VeloFiles** is the reference for wiring a full desktop workspace from
  resizable panels, toolbars, data tables, and dialogs. Its layout patterns
  transfer to NSH; its component imports do not.

## Visual Language

- **Desktop and web:** compact professional workspace with a persistent
  sidebar, an app-drawn title bar, a flexible main workspace, and an optional
  contextual panel. Data-heavy pages fill the available width; they do not use
  a narrow marketing-page column.
- **Mobile:** the sidebar becomes a left sheet. Controls remain at least 44pt
  tall on touch idioms, and page content has one scroll owner.
- **Surfaces:** flat by default. Use a 1pt border and a background token change.
  Elevation belongs to menus, dialogs, sheets, and toasts. Cards use 8pt or less
  radius and are never nested inside another card.
- **Typography:** system UI font for reading; monospace plus tabular numerals
  for prices, percentages, codes, and aligned figures. Body is 14pt on desktop
  and 16pt on touch-friendly mobile surfaces.
- **Icons:** `nsh-icon` with the `nsh-icon-lucide` set, tinted with semantic
  text tokens (`text-foreground`, `text-muted-foreground`, `text-primary`,
  `text-destructive`). Only the icons imported or referenced are compiled into
  the app. Do not use emoji, text arrows, or geometric Unicode glyphs as
  controls; a lone icon needs a `label` / `accessibilityLabel`.
- **Density:** 4pt base spacing grid. Common steps are 4, 8, 12, 16, 24, and
  32pt. Pointer controls use the compact theme scale: xs 24pt, sm/md 28pt,
  and lg 32pt; touch uses a separate 48pt target scale.

## Approved compact theme correction (user confirmed 2026-12-31)

The approved minimum UI fix keeps the existing TSX + Rust extension structure,
dependencies, palette, sidebar sizing, focus treatment, Chinese placeholders,
width/min-width behavior, and interactions. `theme.json` is the single source
for the compact control scale: `control-height: 28px`, explicit
`control-height-xs: 24px`, `control-height-sm: 28px`, and `text-control: 14px`;
md remains 28px and lg derives to 32px. The separate touch scale is 48pt for
xs/sm/md (explicit `control-height-touch-xs/sm: 48px`, `touch-target: 48px`),
with lg deriving to 56pt. This corrects the earlier 44pt touch target that
missed the Android 48dp boundary. `NumberInput` uses 48×48pt steppers and
end controls on phone/tablet idioms; desktop keeps its existing arrangement.
The project-local `rust-toolchain.toml` selects the already installed Rust
1.97.1 without changing the global default. `nsh check` and the compact
regression tests pass. Real AppKit offscreen rendering verified both reminder
buttons at 28pt, aligned form controls, light/dark appearances and the
1280×820 and 960×640 layouts. The Select popup width cap was removed after a
real render showed a 360pt popup below a 462pt trigger. Touch bounds were
verified in NSH's iOS/Android platform simulation, not on physical devices;
native text-field coordinate hit testing remains unverified. Detailed results
and coverage limits are in `docs/reports/2026-12-31-compact-ui-acceptance.md`.

`src/components/ui.tsx` must not force `h-11` on default Button, Input, Select,
or NumberInput. It keeps only shared focus visibility, localized placeholders,
width/min-width behavior, and existing interaction details. `CONTROL_H` has no
remaining consumers and is removed rather than replaced with another fixed
height. Existing explicit `size="sm"`/`size="xs"` uses remain unchanged; no
page-specific size additions or sidebar changes are part of this fix.

## Semantic Token Map

`theme.json` is the only source of color values. Light and dark values have
the same roles.

| Role | Use |
| --- | --- |
| `background`, `foreground` | Window and page base |
| `card`, `card-foreground` | Repeated content surfaces |
| `sidebar*` | Persistent navigation region |
| `popover`, `popover-foreground` | Menus, popovers, dialogs, sheets |
| `primary` | Primary action and brand emphasis |
| `secondary`, `accent`, `muted` | Secondary/supporting surfaces and hover washes |
| `border`, `input`, `ring` | Structural lines and focus |
| `destructive` | Delete, failure, and destructive confirmation |
| `up` | Price rise under Chinese market convention (red) |
| `down` | Price fall under Chinese market convention (green) |
| `flat` | Unchanged market value |
| `success`, `warning`, `info` | Non-market system status |
| `*-soft` | Quiet status backgrounds, never decoration |
| `chart-1` ... `chart-5` | Data series |

Color is never the only signal. Directional values include a signed number or
label and icon/text context.

## Geometry

- Base radius: `--radius = 8px`; compact controls use ` --radius-sm = 6px`.
- `nsh-ui` derives component radii from the `radius` seed. `theme.json` pins
  `radius-xl` to `8px` so `card-radius` stays at 8px instead of the library
  default of `radius + 4 = 12px`; `button-radius` follows the explicitly
  configured `radius-md = 8px`,
  `dialog-radius` is `radius-lg = 8px`, and `popover-radius` is `radius-md`.
- Pointer control scale: xs 24pt, sm/md 28pt, lg 32pt. Icon buttons retain
  a square frame and a stable focus ring; runtime bounds still require verification.
- Sidebar width: 224pt, collapsible to 56pt. Title bar: 40pt visible content
  row, expanded by `TitleBar` where system controls require room.
- Main workspace: flexible with a 640pt working minimum. Contextual panel:
  320-420pt and collapsible. Page padding: 16pt on narrow screens and 24pt from
  the `md` breakpoint.
- Window structure: title/toolbar, sidebar, main workspace, optional contextual
  panel, and status bar. Do not put a single 1120pt page column inside a
  data-heavy workspace.
- Focus ring: 3pt ring using `ring` at 40% opacity. Outline is never removed.

## Component Rules

`nsh-ui` is the component library and the application's `ui` layer. Its official
skill (`.agents/skills/nsh-ui/SKILL.md`) and component index
(`.agents/skills/nsh-ui/references/components.md`) govern what to use; this
section records the project decisions on top of them.

### Component sources

| Need | Source |
| --- | --- |
| Button, icon button, button group | `nsh_ui::button` / `button_group` |
| Input, textarea, number input, input group | `nsh_ui::input` / `textarea` / `number_input` / `input_group` |
| Form field, label, description, error | `nsh_ui::field` + the control, `nsh_ui::label` |
| Select, combobox, radio group | `nsh_ui::select` / `combobox` / `radio_group` |
| Checkbox, switch, toggle, toggle group, slider | `nsh_ui::checkbox` / `switch` / `toggle` / `toggle_group` / `slider` |
| Tabs, segmented view switch | `nsh_ui::tabs` (views) / `toggle_group` (values) |
| Menu, context menu, command palette | `nsh_ui::dropdown_menu` / `context_menu` / `command` |
| Dialog, alert dialog, sheet, popover, tooltip | `nsh_ui::dialog` / `alert_dialog` / `sheet` / `popover` / `tooltip` |
| Toast | `nsh_ui::toast` + one `Toaster` at the app root |
| Table, data grid | `nsh_ui::table` (few rows) / `nsh_ui::data_table` (sorting, resizing, many rows) |
| Card, badge, alert, empty, skeleton, spinner, progress | `nsh_ui::card` / `badge` / `alert` / `empty` / `skeleton` / `spinner` / `progress` |
| Resizable panels, scroll area, separator | `nsh_ui::resizable_panel_group` / `scroll_area` / `separator` |
| Date and time | `nsh_ui::date_picker` / `calendar` / `time_field` |
| Charts | `nsh_base::plot` (the library has no chart component) |
| Icons | `nsh-icon-lucide`: `icon(Lucide::…)`, `labeled_icon(Lucide::…, "…")` |

`nsh_base` is the behavior layer underneath `nsh-ui`. Import a `nsh_base`
control only where `nsh-ui` has no counterpart (for example plot, canvas, and
Markdown `TextView`), not to duplicate a component the library ships.

### Project rules

- Do not copy a `nsh-ui` component to restyle or rename it. Change its look
  through `theme.json`, a `ThemeScope`, or one instance's `class` / `style`.
- Do not use `View + onPress` to build a button, menu row, tab, or dialog
  trigger that `nsh-ui` already provides.
- `variant` and `size` name the look; callers do not pass height, padding,
  radius, or color overrides. Sizes are `xs`, `sm`, `md` (default), `lg`.
- Use the library's variant names (`default`, `secondary`, `outline`, `ghost`,
  `destructive`, `link`) rather than inventing parallel names.
- Icon-only controls need `accessibilityLabel` (and a tooltip where the label is
  not self-evident). Overlays put the trigger in the `trigger` prop/slot.
- Library-owned strings ("Loading", "Close", month names) are translated through
  `set_translator` / `setTranslator`; pass a key-to-localized-text lookup so
  `zh-CN` does not fall back to English.
- Feature code imports `nsh-ui` components directly or through a shared
  composition in `src/components/`. It keeps only compositions that recur
  across pages (`PageHeader`, `SectionHeading`, `StatTile`, `SignedNumber`,
  `ErrorAlert`, `DisabledAlert`, `LoadingCard`), domain components, and the
  few controls `nsh-ui` lacks, built on their `nsh/base` counterpart with
  tokens. A composition with no caller is deleted instead of kept "for later".
- The pre-migration `src/ui/` scaffold built on `nsh/base` has been removed;
  every page and composition is built on `nsh-ui`. Do not reintroduce custom
  Button/Select/Dialog variants.
- `UiGallery` is the review surface for every `nsh-ui` variant, size, and state
  in both appearances, plus the project's own domain components.

### Theme tokens

`nsh-ui` reads three token tiers from `theme.json`: seeds (`radius`, `spacing`,
`text-control`, `control-height`, `control-height-touch`, `duration`), semantic
roles (colors plus geometric roles such as `radius-xl` and `ring-width`), and
component tokens (`button-radius`, `card-radius`, `dialog-radius`,
`popover-radius`, `sheet-radius`). Unset tokens derive from the tier below.

- Project seed `radius` is `8px`, with `radius-xs/sm/md/lg/xl` pinned to
  `4/6/8/8/8px` so no surface exceeds the 8px radius rule.
- `control-height` is `28px`; explicit `control-height-xs: 24px` and
  `control-height-sm: 28px` preserve the existing small pointer controls.
  The pointer scale is `24/28/28/32px` for `xs` through `lg`.
  `text-control` is explicitly `14px`. The separate touch scale is
  `48/48/48/56px` for `xs` through `lg`; `control-height-touch`,
  `control-height-touch-xs`, `control-height-touch-sm` and `touch-target`
  are all explicitly `48px`. This is a project override of the library's
  smaller touch defaults, verified against the Android 48dp boundary.
  Light/dark layout regressions confirm the desktop controls above; AppKit
  offscreen screenshots cover the alerts page and form. Touch interaction
  and boundary checks use platform simulation, not physical devices. See
  `docs/reports/2026-12-31-compact-ui-acceptance.md` for measured results.
- `duration` is the library's motion seed in milliseconds; `duration-fast` and
  `duration-slow` derive from it. The project's `duration-instant`,
  `duration-base`, `ease-*`, and `press-scale` tokens remain for app-level CSS,
  with `press-scale` matching the library's `scale-active`.
- Color roles stay as mapped in the Semantic Token Map; `theme.json` is the
  only source of color literals.

## Workspace Patterns

- **Home:** decision workbench with attention items, market overview, recent
  analysis, data-source health, and a right-hand context panel. No welcome
  hero and no decorative stat-card grid.
- **Market and watchlist:** watchlist rail, chart workspace, quote/detail
  inspector, and tabular data with fixed numeric lanes.
- **Analysis:** input and template on the left, progress/report in the center,
  evidence and agent follow-up on the right.
- **Screening, portfolio, backtest, and alerts:** toolbar plus virtualized table
  or chart, with a detail inspector instead of nested cards.
- **Settings and plugin center:** grouped settings navigation and schema-driven
  forms. Plugin state, permissions, dependencies, and failures are visible.
- **AI assistant:** attached to the current page where it has context; results
  include real quotes, charts, tables, and citations rather than plain text
  mockups.

## Motion Tokens

Motion is defined once in `theme.json`:

| Token | Value | Role |
| --- | --- | --- |
| `duration-instant` | 120ms | pointer hover wash |
| `duration-fast` | 180ms | press and compact state changes |
| `duration-base` | 240ms | selected indicator and progress |
| `duration-slow` | 450ms | content and overlay entrance |
| `ease-standard` | `cubic-bezier(0.22, 1, 0.36, 1)` | press and controls |
| `ease-enter` | `cubic-bezier(0, 0, 0.2, 1)` | arriving content |
| `ease-exit` | `cubic-bezier(0.4, 0, 1, 1)` | leaving content |
| `press-scale` | `0.97` | whole-control press feedback |

`nsh-ui` reads `duration` (default 150ms) and derives `duration-fast` and
`duration-slow` from it. Keep `duration` in `theme.json` in sync with the
project's `duration-fast` / `duration-slow` intent: set `duration` so the
library's fast/slow transitions match the table above. `duration` is `270`, so
the library derives `duration-fast = 180ms` and `duration-slow = 450ms`.

Every `motion-reduce:` path removes transforms, pulsing, and width animation.
Overlay primitives switch to their own immediate reduced-motion behavior.

## Written Motion Checklist

This checklist is written before screen implementation and must be verified in
the running app before completion.

### Application shell

| Change | Motion | Reduced motion |
| --- | --- | --- |
| Sidebar row hover and press | Background/text color transition, `duration-instant`, `ease-enter`; press scale `press-scale`, `duration-fast`, `ease-standard` | Colors change immediately; scale is 1 |
| Current sidebar row changes | Current row background and icon tint use `duration-fast`, `ease-standard`; no shared sliding indicator because each row owns a distinct navigation target and label width | Immediate |
| Page title and detail switch | Immediate replacement; desktop peer navigation should not slide across the whole window | Immediate |
| Mobile navigation sheet opens/closes | Native `Sheet` slide from left with backdrop fade | Native immediate show/hide |
| Top-bar appearance segmented control | Native `ToggleGroup` keyboard focus; pressed background transition `duration-fast` | Immediate |
| Locale select opens/closes | Native `Select` popup/sheet motion | Native immediate |
| Theme or locale changes | Immediate repaint; no whole-window crossfade to avoid flashing data and charts | Immediate |

### Home

| Change | Motion | Reduced motion |
| --- | --- | --- |
| Analysis button press | Scale to `press-scale`, background transition `duration-fast` | Scale 1 |
| Submit a local analysis draft | Status line changes immediately; no simulated progress because no backend job exists yet | Immediate |
| Market direction badge | Static semantic color + signed value; no pulse | Same |
| Loading skeleton demo (when data loading is connected) | Native `animate-pulse`, no transform | `animate-none` |

### UiGallery

| Change | Motion | Reduced motion |
| --- | --- | --- |
| Buttons and toggles | Color/scale feedback using the shared Button/Toggle styles | Scale 1; colors immediate |
| Tabs change | One native `Tabs` indicator springs to the selected tab | Native indicator jumps |
| Segmented value changes | Pressed fill changes with `duration-fast` | Immediate |
| Checkbox and switch change | Native control state changes; switch thumb uses `transition-transform` when enabled | Immediate/native reduced-motion path |
| Progress value changes | Indicator width uses `duration-base`, `ease-standard` | Width changes immediately |
| Skeleton | Native pulse | Static muted block |
| Dialog opens/closes | Native dialog slide/fade | Native immediate |
| Left sheet opens/closes | Native sheet slide/fade | Native immediate |
| Tooltip, menu, popover | Native anchored overlay entrance/exit; UI layer sets shared surface styling | Native immediate |
| Toast example | Static demonstration in the gallery; live toast usage inherits native `ToastStack` motion | Native immediate |

## 2027-01-01 audit-fix motion inventory

The compact pointer/touch size policy is unchanged. Domain-specific pre-code
inventories are retained in the dated agent, research, settings, shared and
portfolio fix notes under `docs/reports/`. The combined policy is:

| Changed interaction | Motion / owner | Reduced motion |
| --- | --- | --- |
| Agent sidebar on a narrow viewport | Library `Sheet` entrance/exit, focus returns to its opener; no whole-page slide | Library immediate path; focus behavior unchanged |
| Schema controls change | Existing Switch/NumberInput/Input state feedback, no simulated saving ceremony | Immediate state, no decorative transform |
| Config and legacy import final decision | Library `AlertDialog`; cancel preserves draft/preview | Immediate open/close, same decision/focus contract |
| Wide portfolio/backtest table scrolling | Scroll follows input; no added animation or resize of peer cells | Same direct scrolling |
| Markdown report arrives / scrolls | Semantic TextView with immediate data refresh; no per-line entrance or ticker | Same static readable document |
| Disclosure and Tabs state | Library transition and selected/expanded state; control owns focus | Immediate style, semantics preserved |
| Risk status and value text | Static semantic colors plus explicit normal/near/triggered labels, no pulse | Identical |

Execution evidence and any unverified animation/accessibility items belong in
`docs/reports/2027-01-01-ui-fixes.md`; an inventory is not a passing result.

## Verification

Before completion:

1. Run `nsh check`.
2. Run `nsh test` for navigation, preferences, gallery interactions, and the
   narrow-viewport mobile sheet.
3. Build desktop and web targets.
4. Review light and dark appearance and the reduced-motion path on the gallery.
5. Confirm the built web bundle is emitted and report its size.
