---
name: nsh-ui-density-normalization
description: Use when an NSH app's nsh-ui components have inconsistent control sizes or density — normalize them globally with theme.json size/touch tokens, remove hard-coded height overrides in the shared component layer, and prove the result with headless layout-bound and touch-target regression tests.
allowed-tools:
  - Bash
  - Read
  - Edit
  - Write
  - Grep
  - Glob
---

# nsh-ui density normalization

Normalize inconsistent control sizes and density in an NSH app that uses `nsh-ui`, NSH's official styled component library on `nsh/base`. Set the density once in the app's theme, remove fixed-height overrides from the shared UI layer, and prove the result with measured layout and touch-target tests.

This skill works **alongside the `nsh` skill** and the nsh-ui library references: the rest of nsh-ui usage (which component, how to compose, theming, tests) still applies and is summarized below. Resolve `references/` paths relative to this skill's directory. The references are generated from the library's specs; never invent an API: look a name up in its reference, then in the project's types or source.

## Detect the project

- **Uses the library**: `nsh.json` `"dependencies"` has `"nsh-ui"`, `Cargo.toml` depends on `nsh-ui`, or code imports from `"nsh-ui"` / `use nsh_ui::…`.
- **Mode**: as the `nsh` skill decides it: TSX (`nsh.json` has no `"rust"` and no nshm in `ext/`), mixed (a TSX entry with Rust nshm crates in `ext/`), Rust (`"rust"` and `"root"`). One Rust crate; components and props are the same in every mode.
- **Theme file**: `nsh.json` `"theme"` names it (a `cssVars` object with `theme`, `light` and `dark`), usually `theme.json`.
- **Shared UI layer**: `src/ui/` or `src/components/ui.tsx`, as the app's design doc names it.
- **Install** (only when the user asked for the library): `nsh add nsh-ui` takes the newest release from crates.io (0.2.0), adds `"nsh-ui": "^0.2.0"` to `nsh.json` and pins `nsh.lock`; a Rust app also gets `nsh-ui = "0.2.0"` in `Cargo.toml` (a crate alone depends on `nsh-ui = "0.2"`). `nsh add nsh-ui@0.2.0` takes a release; `nsh add github:native-shell/nsh-ui` takes the newest release tag, `--rev main` the default branch. Requires NSH 0.11.0 or a later 0.11.x; older NSH versions need the release line or commit its README's [NSH versions](https://github.com/native-shell/nsh-ui#nsh-versions) names. The web build compiles the Rust components into `nsh.wasm`, which needs Rust's `wasm32-unknown-unknown` target and LLVM's `clang` and `llvm-ar`.

## The library is the app's `ui` layer

The `nsh` skill has an app create `src/ui/` with its core styled controls on `nsh/base` before the first screen. In an app with nsh-ui, **this library is that layer**:

- **Use a library component wherever one fits.** Do not write a Button, Input, Select, Dialog or any other control the library has over `nsh/base`, and do not wrap a library component only to rename it or fix its props. Check [components.md](references/components.md), including its "Not for" column, before building anything.
- **Change the look through tokens** (Theming, below): the app's theme file for the whole app, a `ThemeScope` for a region, `class` / `style` for one instance. Never copy a component to restyle it, and add no variant for one screen.
- **The app's own `src/ui/` holds** what the library does not: compositions the app repeats (a settings row of `Field` and `Switch`, a page header, a toolbar of icon `Button`s, an empty state), the app's domain components, and the few controls the library lacks, built as the `nsh` skill says (on their `nsh/base` counterpart, with tokens). Features import library components directly or through these compositions, never `nsh/base` controls the library also has.
- **A wrapper must not force a size.** A fixed height, padding or type class on a library control in `src/ui/` hides the theme's size ladder and makes it disagree with every other one. Keep the wrapper's focus ring, placeholder and width; let tokens set the size.
- **Everything else in the `nsh` skill still applies**: semantic tokens and no raw colors, motion inventories for screens (library components bring their own motion), accessibility and keyboard, tests that press every overlay and control, and the check, test and run loop.

## Workflow

1. **Confirm the baseline** with the user and screenshots: compact controls that already look right (sidebar, filter bar, tabs) are the reference. Bring outliers down; never enlarge the rest.
2. **Inventory** theme tokens, shared-layer height overrides and call-site `size` props.
3. **Remove hard-coded heights** from the shared UI layer.
4. **Set the pointer density once** in the app theme file.
5. **Fix touch targets** on phone/pad idioms if touch is in scope; leave desktop unchanged.
6. **Add regression fixtures/tests** (TDD: write failing assertions first) for measured layout sizes and touch targets.
7. **Run** `nsh check` and the focused test files; unblock the toolchain safely if needed.
8. **Verify real rendering** (light/dark, window sizes, overlays) and touch simulation; report unverified items.
9. **Record** the policy in `DESIGN.md` and an acceptance report.

## Confirm the baseline

The usual defect is an outlier: a create button in a `sm` page header with no `size` (default `md`), a form `Input` next to `sm` filters, or a wrapper forcing `h-11` (44pt) onto default controls.

- **One density for the app.** The default ladder suits a spacious, touch-leaning app; a compact ladder suits a dense desktop tool (sidebar, toolbar, tables, split panes). Do not mix them.
- **When compact controls already look right, they are the baseline.** Bring outliers down to them; never enlarge the rest. Do not lower the existing `sm` / `xs` steps to reach a compact base height.
- **Write the decision in `DESIGN.md`**: the density, the exact tokens, and which components keep a local `size` (e.g. `xs` in a context panel, `sm` in a toolbar or search field).

Size ladder (`size` sets height, type, icon and padding together; there is no height prop):

| `size` | pointer, default | pointer, compact (`control-height: 28`) | control type |
|---|---:|---:|---:|
| `xs` | 24 | 24 (pinned) | 12 |
| `sm` | 28 | 28 (pinned) | 14 |
| `md` (default) | 32 | 28 | 14 |
| `lg` | 36 | 32 | 16 |

## Inventory sizes

- **Fixed heights on library controls**: `h-11`, `h-10`, `h-9`, `h-8`, `min-h-*`, and constants such as `CONTROL_H = "h-11"` that a wrapper applies to default `Button` / `Input` / `Select`, or to every `NumberInput` regardless of `size`. A forced height wins over the theme for those components only: that is how a 44pt button appears in a 28pt toolbar.
- **Explicit `px-*`, `gap-*`, `text-*` or icon sizes** that the `size` prop should own (`gap-2.5 px-2` on a `sm` nav button, a fixed `16` icon beside `text-sm`).
- **`size` props**: on nearly every call site (the app wants a theme, not a prop), or on none while the app reads compact (the default `md` is 32, not 28).
- **Non-control heights are not on the ladder**: leave a status bar's `h-7`, a skeleton, an icon box alone. Local `size` (`xs` in a context panel, `sm` in a search field or toolbar) stays.
- **Read the theme's current values** (`control-height`, `control-height-xs`, `control-height-sm`, `control-height-touch`, `touch-target`, `text-control`) to see whether the theme or an override is wrong.

## Remove hard-coded overrides in the shared layer

- Delete the class or constant that injects a fixed height onto default `Button`, `Input`, `Select`, and the unconditional height on `NumberInput`.
- Remove the constant (`CONTROL_H`) when its last reference is gone; grep the workspace to confirm.
- Keep the wrapper's useful behavior: focus visibility, placeholder text, width/min-width, Select content constraints, event handling.
- Keep intentional local `size` uses.
- Check screens directly for remaining control height overrides.
- Review the shared file's diff and keep unrelated in-flight fixes intact (for example a Select `maxWidth` removal).

## Set the pointer density once in the theme

Set the seed in the app's theme file (`nsh.json` `"theme"`), not with `size="sm"` on every call site:

```json
{
  "cssVars": {
    "theme": {
      "control-height": "28px",
      "control-height-xs": "24px",
      "control-height-sm": "28px",
      "text-control": "14px"
    }
  }
}
```

- `control-height` is `md`; the pointer ladder moves with it. Lowering the base from 32 to 28 would move `xs` 24 → 20 and `sm` 28 → 24, so **pin `control-height-xs` and `control-height-sm`** to the steps the app already uses.
- The touch ladder is separate (`control-height-touch`, library default 40) and is not moved by pointer changes; keep the app's touch value unless touch verification fails.
- This is the app's policy, not the library default: write it in `DESIGN.md` with which components keep a local `size`.
- The app's own Tailwind classes see only tokens its theme file has: copy a library token's entry there to use `bg-button-default` in app code.

## Touch targets

Touch heights and hit areas are separate from pointer sizes; verify them before declaring done. Facts from the library source:

- With `control-height-touch` 44 (a common app value), measured touch heights are default/md 44, `sm` 40, `xs` 36. `touch-target` defaults to 44; hit slop is `(touch-target - height) / 2` per side (`foundation/size.rs`).
- `Input` and `Select` add vertical hit slop (`components/input.rs`); `NumberInput` has none (`components/number_input.rs`), and its stepper buttons are field height − 8 (`components/field.rs`).
- iOS: a 44pt target works for `Button` (clicks at center ±21.75 hit, ±22.25 miss).
- Android needs **48dp**: with a 44pt target, clicks 23.75pt from center (inside 48dp) miss for every size (4 failures). NumberInput steppers measure 36×36 (`md`), 32×32 (`sm`), 28×28 (`xs`).
- Headless iOS/Android both report `phone` idiom, `desktop=false`, 390×844 viewport.

Fix the touch tokens (desktop stays 28/28/24):

```json
{
  "cssVars": {
    "theme": {
      "control-height-touch": "48px",
      "control-height-touch-xs": "48px",
      "control-height-touch-sm": "48px",
      "touch-target": "48px"
    }
  }
}
```

`md` derives 48 and `lg` follows its seed + 8 derivation. Then, in the shared `NumberInput` wrapper, only on touch idioms — `platform.idiom === "phone" || platform.idiom === "pad"` (`pad` is the current API's tablet idiom; `terminal` is excluded):

- add `min-w-(--touch-target) min-h-(--touch-target)` to both stepper buttons, keeping caller classes;
- force left/right stepper layout on touch; desktop keeps `props.controlsRight`;
- keep the existing focus, width and `inputClass` merging.

**Do not** raise the touch base height to 56 to let 56 − 8 = 48 steppers fit: it enlarges every touch control and inverts the ladder (`md` 56 vs `lg` 52 in the trial). That trial was reverted; use per-idiom min sizes on the steppers.

Cautions: a trial using `pointer_touch(...)` string tokens for input heights did not change the rendered frames — verify token changes with layout tests, not by reading tokens; record touch text sizes (Button text 14pt, `xs` 12pt) as a separate observation rather than bundling them into this fix.

## Regression tests

### Desktop layout fixture

- Render default, `size="sm"` and `size="xs"` `Button`, `Input`, `Select` and `NumberInput`, and run light and dark via the existing `colorScheme` API.
- Assert each control's height measured from `onLayout` (not class names), with exact values — so a re-added `h-11` or an edited token fails a test instead of a screenshot review.
- Expected with the compact theme: default Button 28, sm 28, xs 24; default Input 28; default Select 28; default NumberInput 28.

### Touch fixture

- Phone/pad: assert touch heights and targets are 48.
- Force headless hit routing through a `pointerEvents: none` sentinel probe. `app.press(input)` returns `no pressable view` for native input fields, so it is not hit evidence; use edit/focus APIs for fields and center-coordinate probes for buttons.
- Press NumberInput steppers at their center and assert the value changes (12 → 11 → 12); open the Select from an extended coordinate, choose an option, keep the value, close with `app.back()`.
- Never accept `test.fails` as a pass: the runner counts it as passed. Fix the defect (TDD: expect RED first, then GREEN) or report the gap.

### Press behavior and pitfalls

For every library overlay and control a feature adds, press it by its label and wait for the result:

```tsx
await app.press("label:Fruit");      // a Select's accessibilityLabel
await app.press("Banana");           // the option's title
await app.waitFor("Banana");
await app.press("Delete");           // a button opening an AlertDialog
await app.press("Continue");         // its AlertDialogAction
await app.press("Undo");             // the toast's action
```

Parts a test cannot reach by label have test ids (`Select`'s `triggerTestID` and `searchTestID`, `Combobox`'s `inputTestID`, a toast's `testID` and `actionTestID`); `testID` is on each component's root.

Pitfalls:

- Measurement labels containing `:` are parsed as a selector prefix; query them with the `text:` prefix.
- Avoid `any` and custom layout event types in fixtures; use `ViewProps["onLayout"]` and `JSX.Element`.

## Real rendering and touch verification

Headless layout bounds are not visual acceptance. Render the real page (e.g. AppKit in the background) and inspect:

- Light and dark screenshots at a normal and a small window size (e.g. 1280×820 and 960×640): alignment, no clipping, no oversized outlier — both a `sm` page-header create button and an empty-state action should measure 28pt in the compact theme.
- Overlays: a Select's dropdown list must be at least as wide as its trigger. A shared `maxWidth` (360 while the trigger was 462) made it narrower — remove the cap so the list matches the trigger width.
- Interactions: type in inputs, open and choose with Select, and close overlays layer by layer with Esc.
- If the app auto-starts a server on a random port, use isolated mocked responses in the verification harness; never touch real data or rules.

Touch verification is NSH's headless iOS/Android platform simulation: no UIKit/Android native views, no emulator, no real device. Real touch, soft keyboard, gesture conflicts, system fonts and assistive tech remain unverified.

## Unblock toolchain and type checks safely

- If `nsh check` / `nsh test` fails because a dependency's `rust-version` is above the installed `rustc` (e.g. rig crates require 1.97.1 while the machine defaults to 1.97.0), do not upgrade global Rust or downgrade dependencies. Check `rustup toolchain list` for an already-installed compatible version and pin only this project:

  ```toml
  # rust-toolchain.toml
  [toolchain]
  channel = "1.97.1"
  ```

  The active toolchain comes from the project file, without changing the global default or downloading anything. Re-run checks.
- A local vendor accessibility role table may lack a role the local types require (e.g. `splitter`); add the missing role minimally instead of weakening types.
- Report remaining warnings, library debug warnings (e.g. Select signal-in-effect) and API record notices (e.g. 19 Rust warnings, 3 API record notices) without expanding cleanup or patching the library.
- If no compatible toolchain is installed, report the blocker, run static checks instead (theme tokens, removed classes, no `CONTROL_H` references), and say plainly that rendered sizes, light/dark screenshots and touch targets are unverified.

## Record and report

- Update `DESIGN.md` with the confirmed policy and exact tokens; fix stale density/fixed-height statements; note pointer/touch separation.
- Keep a short acceptance report (e.g. `docs/reports/<date>-compact-ui-acceptance.md`) with command results, exact light/dark desktop and touch measurements, fixes, and unverified items.
- Run the focused commands per the project's request (not the whole suite or all-platform builds unless asked):

```sh
nsh check
nsh test CompactControls.test.tsx
nsh test TouchControls.test.tsx
git diff --check
```

`nsh test <file>` runs one test file. `nsh check` makes TSX declarations in `.nsh/types`.
- Do not commit, install/upgrade dependencies, publish, or enable harness unless asked. Keep the fixtures and regression tests as deliverables; leave no temporary scripts.

## Theming

[references/theming.md](references/theming.md) has the tiers, theme files and scopes in full.

- **Three tiers.** Seeds (`radius`, `spacing`, `text-control`, `control-height`, `control-height-touch`, `touch-target`, `duration`) reshape every component in proportion (`control-height` moves the whole size ladder: see above); semantic tokens (`primary`, `border`, `input`, `ring`, `destructive`, `success`, …) restyle a role; component tokens (`button-radius`, `button-default`; each reference lists its component's) restyle one kind. A token left unset derives from the tier below, so hover, press and focus follow a changed color.
- **The app's theme** is the file `nsh.json` `"theme"` names (a `cssVars` object with `theme`, `light` and `dark`), holding only what the app changes. The library's `themes/default.json` has every token at its default and its style registry (`registry/`, served at `https://ui.nsh.dev/r/<name>.json`) has styles (`nsh`, the look of nsh.dev, and `compact`) and color themes (`longbridge`, `violet`, `blue`) to start from, one of each at most; with none, the look is neutral.
- **A region**: `<ThemeScope tokens={{ "button-radius": "0px", "control-height": 28 }} appearance="dark" surface>` scopes the library's components inside it, overlays opened from it included. A Rust component that wraps library components calls `provide_theme_scope(tokens)` (a `ScopeTokens`) in its body instead of adding a view.
- **One instance**: `class` and `style` reach the root, merged last; `<part>Class` / `<part>Style` reach a part named in the reference's Parts table (`labelClass`, `iconClass`, `contentClass`). States are variants in the classes (`hover:`, `disabled:`), never props. `class` is not a sizing back door: a height there is outside the ladder.
- **No raw colors**: token classes (`text-muted-foreground`, `bg-primary/90`) and token values only, as the `nsh` skill requires, even where a spec example shows a palette class to point at a part.

## Choosing and composing components

[references/components.md](references/components.md) lists each component by what it is for and what to use instead; each component's reference (`references/<name>.md`) has its usage, props, events, parts and examples. The rules agents most often get wrong:

- **Forms are `Field`s.** Each labelled control sits in a `Field` with a `FieldLabel`, the control, then a `FieldDescription` and a `FieldError`; `FieldGroup` stacks fields, `FieldSet` with a `FieldLegend` titles a set, `orientation="horizontal"` with a `FieldContent` puts a setting beside its `Switch` or `Checkbox`. Set `invalid` and `disabled` on the `Field` once: it hands them, and its description or error, to the control. `Field` draws; the validation and form state are the app's code. NSH has no "labelled by", so still give the control an `accessibilityLabel` with the label's words.
- **`Label` vs children.** `Label` names a field (`htmlFor` its ref focuses it); the words beside a `Checkbox`, `Switch` or `RadioGroupItem` are their children, not a `Label`.
- **One value from a set**: `RadioGroup` for two to five options worth seeing; `Select` for a fixed list (options as `items` data: `SelectItem` `{ value, title, group?, disabled?, keywords? }`); `Combobox` when the user types to filter a long list, picks several (`multiple`) or makes new ones (`creatable`). Commands are a `DropdownMenu` (a few, from a button) or a `Command` (many, searched; `CommandDialog` for a ⌘K palette), not a `Select`.
- **`ToggleGroup` vs `Tabs`**: `Tabs` (`TabsList`, `TabsTrigger`, `TabsContent`) switch views of one page; `ToggleGroup` picks values from a few toggles (alignment, view mode; its `value` is an array). Neither navigates between pages, and a form's labelled choice is a `RadioGroup`.
- **`AlertDialog` vs `Dialog`**: `AlertDialog` (`AlertDialogCancel` and `AlertDialogAction`) is a question that must be answered; `Dialog` holds a form or a message; `Popover` is a small panel next to its button. An undoable action is done at once and offers Undo in a toast, not a confirmation: `const { action } = await toast("Deleted", { action: { id: "undo", label: "Undo" } }); if (action === "undo") undo();` (`<Toaster />` once at the app's root).
- **`Table` vs `DataTable`**: `Table` for a few rows the app lays out (totals, controls in cells); `DataTable` for thousands of rows, sorting, resizing and fixed columns.
- **`Tooltip` only for hints the user can do without** (it hardly shows on touch screens): an icon button's name again, a truncated label's full text, a shortcut. Attach it with the `tooltip` host prop (`tooltip={<Tooltip>Add</Tooltip>}`); in Rust, on a `view()` around the component. A preview of what a mention or a link points at is a `HoverCard`: the keyboard focus opens nothing and a press opens it on touch screens, so it only repeats what the trigger leads to.
- **Icon-only controls need `accessibilityLabel`**: `<Button variant="ghost" iconOnly icon="plus" accessibilityLabel="Add" />`; so do a `Checkbox` or `Switch` without children, a `Select`, a `RadioGroup`, a `TabsList`.
- **`variant` and `size`, not classes**: variants have the usual names (`default`, `secondary`, `outline`, `ghost`, `destructive`, `link`; each component has only those it needs); `size` is `xs`, `sm`, `md` (the default) or `lg` and sets height, type, icon and padding together. There is no height prop; a fixed `h-*` class on a control breaks the ladder (above).
- **Overlays take a `trigger` slot**: `<Dialog trigger={<Button>Edit</Button>}>`, the same for `AlertDialog`, `Sheet`, `Popover`, `HoverCard` and `DropdownMenu`; there is no `DialogTrigger` part. `CommandDialog` has none: the app opens it with `open` from its shortcut or its own button.
- **Controlled pairs, payloads as objects**: `value` + `onChange({ value })`, the field named after the prop (`checked`, `pressed`, `page`); `open` + `onOpenChange({ open, reason })`; `defaultValue` / `defaultOpen` where the component can keep its own state (`Checkbox`, `Switch` and `Toggle` are controlled only). Write `onChange={({ checked }) => done.set(checked)}`, never `onChange={(v) => …}`. Press events pass a `PressEvent`.
- **Names shared with `nsh/base`**: `Input`, `Button`, `Select`, `Dialog` and others exist in both. Import the library's; when a file needs both, rename one: `import { Input as BaseInput } from "nsh/base"`. In Rust do not glob-import both crates' builders (`nsh_ui::input` and NSH's `input`), and name `nsh_ui::PressEvent` by its path next to NSH's prelude.

## TSX and Rust

- **TSX**: `import { Button, Field, type SelectItem } from "nsh-ui"`; props and events in camelCase (`iconOnly`, `onOpenChange`); a ref type per component (`InputRef`, `CheckboxRef`).
- **Rust**: `use nsh_ui::{ButtonVariant, IconName, Size, button};`. Each component `Foo` has a builder `foo()` with snake_case setters (`.icon_only(true)`, `.on_change(|checked: &bool| ..)`), its `FooProps`, `FooEvent`, choice enums (`ButtonVariant::Ghost`) and a ref API `FooApi` (`ComponentRef::api::<FooApi>()`). Press listeners take the event: `.on_press(move |_: &_| ..)`. Dates are `nsh_ui::chrono`'s.
- **Known gaps**:
  - An element that refers to an element after it keeps the ref in a signal, since JSX reads a plain variable once: `const name = signal<InputRef>(); <Label htmlFor={name()}>Name</Label> <Input ref={name} … />`.
  - Cut text with `class="truncate"`: `numberOfLines` is not read on a Rust component.
- **The library's own words** ("Loading", "Close", month names, "Pick a date") are English by default: translate them with `setTranslator((key) => … ?? null)` from `"nsh-ui"` (kebab-case keys: `"loading"`, `"pick-a-date"`), or `nsh_ui::set_translator` in Rust. Call it again when the language changes.
- **Icons**: `icon`, `iconEnd` and `<Icon name="trash-2" />` take an `IconName`, a fixed set of lucide names the library ships; check the name in the types (`IconName`) before using it. An icon outside that set is an element child from the app's one SVG icon family, which the library places beside the label.

## Documentation

- [references/components.md](references/components.md), one reference per component (`references/<name>.md`) and [references/theming.md](references/theming.md), generated from the specs on the library's main branch.
- The version the app uses: TSX declarations in `.nsh/types` (`nsh check` makes them); in Rust the crate's source (`cargo metadata` gives its path). Each component's full spec (states, accessibility, tokens, NSH gaps, decisions) is `docs/components/<name>.md` in the repository, at the revision `nsh.lock` pins; each reference links it.
- Library source for sizing and touch: `foundation/size.rs` (ladder, `touch-target`), `components/input.rs` (hit slop), `components/number_input.rs` (no hit slop), `components/field.rs` (stepper geometry).
- Online: [github.com/native-shell/nsh-ui](https://github.com/native-shell/nsh-ui) and the gallery, [ui.nsh.dev](https://ui.nsh.dev/), which shows every component and makes theme files.