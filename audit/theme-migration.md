# Theme token migration (issue #11)

Status: **PARTIAL** — the shell and core primitives are migrated to semantic
`var(--ra-*)` tokens; the remaining components still carry literal Tailwind
colours and are listed below with counts. This matches the RECONCILIATION
decision: "Token system + presets + configurator; shell/primitives migrated,
older zinc classes reported PARTIAL".

Counts are lines containing `zinc-*` / `indigo-*` / `gray-*` / `neutral-*` /
`rose-*` utilities, measured after the migration commit.

## What drives the tokens

* `admin_core::theme::Theme` = accent + radius + font scale + surface preset
  (`shadcn` default, `material` optional — pure data, no JS runtime dependency).
* `admin_ui::theme::apply_preferences` resolves the color mode
  (light / dark / `system` via `prefers-color-scheme`, watched live), sets the
  `dark` class and writes every `--ra-*` variable — accent, radius, font scale
  and the mode's surface palette — onto `document.documentElement`. Inline
  custom properties outrank the stylesheet's `.dark` rule, so surfaces are
  rewritten on every mode change.
* The stylesheet `:root` / `.dark` blocks in the host `input.css` remain the
  no-JS fallback for the default shadcn preset.
* Host apps map the tokens in `tailwind.config.js`
  (`surface`, `panel`, `muted`, `line`, `ink`, `subtle`, `positive`,
  `warning`, `danger`, `accent*`).

## Migrated (no literal colour classes remain)

| File | Notes |
| :--- | :--- |
| `admin-ui/src/app_shell.rs` | Sidebar, header, nav, role switcher, audit chip. Brand chips (`bg-ink text-surface`) invert with the theme. |
| `admin-ui/src/button.rs` | All five variants: primary is `bg-ink text-surface` (shadcn's near-black default, exact in the shadcn preset), secondary `bg-muted`, destructive `bg-danger` (= rose-600 exactly). |
| `admin-ui/src/input.rs` | Inputs, textarea, segmented control, steppers; checked fills use `bg-accent` (follows the accent picker); error states use `danger`. |
| `admin-ui/src/label.rs` | `text-subtle`. |
| `admin-ui/src/badge.rs` | Neutral/outline/danger variants; success/warning variants were already semantic. |

Accepted shade deltas (no token exists for the exact literal, difference is
≤ ~15/255 per channel): inactive nav text uses `text-subtle`; the segmented
control track uses `bg-surface` with `bg-panel` active (dark active/base
relationship inverted vs the old literals but always visible); dividers use
`border-line/50`. Status colours (`positive`/`warning`/`danger`) live in the
stylesheet only — presets do not restyle them. Filled danger surfaces pair
with `--ra-danger-fg` (white in light, near-black in dark) because the dark
danger red only reaches 2.69:1 against white; status *text* uses
`--ra-danger-text` / `--ra-positive-text` (700-level in light) because the
600-level fills fail 4.5:1 as small text on their own 10% tints.
`badge.rs` keeps literal `emerald-*`/`amber-*`/`sky-*` for its
Success/Warning/Info variants — those literals are the contrast-passing
originals and are listed here rather than silently migrated. The core
controls (Button, Input/Textarea and friends) now round via
`rounded-[var(--ra-radius)]` instead of a fixed `rounded-md`, so the
Settings radius slider actually shapes them; intentionally circular
controls stay `rounded-full`.

## Not migrated (PARTIAL — remaining literal-count by file)

| File | Lines |
| :--- | :--- |
| `admin-ui/src/import_modal.rs` | 35 |
| `admin-ui/src/setup_wizard.rs` | 34 |
| `admin-ui/src/select.rs` | 30 |
| `admin-ui/src/states.rs` | 27 |
| `admin-ui/src/auth_views.rs` | 16 |
| `admin-ui/src/reference.rs` | 15 |
| `admin-ui/src/bulk_toolbar.rs` | 13 — always-dark floating bulk-edit panel (zinc/indigo by design, like the debug strip); its Destructive button override was removed so it uses the paired `danger`/`danger-fg` tokens. |
| `admin-ui/src/revision_history.rs` | 14 |
| `admin-ui/src/array_input.rs` | 13 |
| `admin-ui/src/kanban.rs` | 12 |
| `admin-ui/src/form_layouts.rs` | 12 |
| `admin-ui/src/skeleton.rs` | 10 |
| `admin-ui/src/command_palette.rs` | 10 |
| `admin-ui/src/saved_views.rs` | 9 |
| `admin-ui/src/visual_filter.rs` | 8 |
| `admin-ui/src/sheet.rs` | 8 |
| `admin-ui/src/file_upload.rs` | 8 |
| `admin-ui/src/toast.rs` | 6 |
| `admin-ui/src/form_item.rs` | 5 |
| `admin-ui/src/utils.rs` | 1 |
| `admin-ui/src/presence.rs` | 1 |
| `admin-ui/src/autosave.rs` | 1 |
| `crm-demo/src/main.rs` | 7 — the always-dark backend/debug strip; its `rose-400` counters would flip incorrectly through `danger` in light mode, so literals stay until the strip gets explicit dark styling. |

`settings_panel.rs` reports one match only because its module doc mentions
`zinc-*` in prose; the panel itself is fully semantic.

## Persistence

`WorkspacePreferences` gained `theme_mode`, `theme_radius_px`,
`theme_font_scale_pct` and `theme_preset`, all `#[serde(default)]` (the
container default keeps pre-configurator stored JSON loading with the old
values — an empty `theme_mode` follows the legacy `dark_mode` flag). The
configurator's Export/Import JSON uses `admin_core::theme::ThemeExport`.
