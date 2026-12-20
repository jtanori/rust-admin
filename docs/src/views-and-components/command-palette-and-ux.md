# Command palette & keyboard UX

Rust-Admin is keyboard-first: navigation, search, roles, chaos mode and undo/redo
all have chords.

## Global shortcuts

| Chord | Action |
| :--- | :--- |
| `⌘K` / `Ctrl+K` | toggle the command palette |
| `↑` `↓` | move the palette selection |
| `Enter` | run the selected command |
| `Esc` | close the palette / drawer |
| `⌘Z` | undo the last mutation |
| `⌘⇧Z` | redo |
| `/` | focus the filter input (when not typing) |
| Double-click | inline edit a cell |
| `Enter` / `Tab` | commit an inline edit |
| `Esc` | cancel an inline edit |

`install_global_shortcuts` registers one window listener at the app root:

```rust
let shortcuts = ShortcutController::new();
install_global_shortcuts(shortcuts);
provide_context(shortcuts);
```

`ShortcutController` exposes:

```rust
shortcuts.command_palette     // RwSignal<bool>
shortcuts.register_undo(handler)
shortcuts.trigger_undo(redo: bool)
```

Resource pages register their own undo handler on mount, so `⌘Z` always targets the
visible resource.

> **🔒 Security invariant:** `/` and `c`-style chords are ignored while focus is in
> an `<input>`, `<textarea>` or `<select>`, so typing a filter never triggers a
> navigation command.

## The palette

```rust
let command_items = vec![
    CommandItem::new("nav:customers", "Go to Customers (100,000 rows)", "Navigation")
        .shortcut("G C"),
    CommandItem::new("rbac:viewer", "Switch role to Viewer (read-only)", "RBAC Security")
        .shortcut("R 3"),
    CommandItem::new("action:chaos", "Toggle simulated server error", "Chaos Engineering")
        .shortcut("⌘ E"),
];

view! {
    <CommandPalette
        is_open=Signal::derive(move || cmd_open.get())
        set_open=cmd_open.write_only()
        items=command_items
        on_select=Callback::new(move |id| match id.as_str() {
            "nav:customers" => set_active.set("customers".into()),
            "rbac:viewer"   => auth.switch_role(Role::Viewer),
            "action:chaos"  => set_simulate_error.update(|v| *v = !*v),
            _ => {}
        })
    />
}
```

Commands are plain strings, so the CLI can register new ones by patching a single
line. Filtering is case-insensitive across label, category and id.

### Federated search

`<CommandPalette />` accepts optional federated search props without changing
the behavior of existing local-only callers:

```rust
use admin_core::{SearchCaller, SearchResult};
use admin_rest::RestSearchProvider;
use std::collections::HashMap;
use std::sync::Arc;

let search_provider = Arc::new(
    RestSearchProvider::new(API_BASE)
        .with_credentials_signal(include_credentials)
        .with_role_signal(auth.role),
) as admin_core::SharedSearchProvider;

let labels = HashMap::from([
    ("customers".to_string(), "Customers".to_string()),
    ("orders".to_string(), "Orders".to_string()),
]);

view! {
    <CommandPalette
        is_open=Signal::derive(move || cmd_open.get())
        set_open=cmd_open.write_only()
        items=command_items.clone()
        on_select=handle_command
        search_provider=search_provider
        search_caller=Signal::derive(move || SearchCaller {
            role: auth.role.get(),
            subject: None,
        })
        resource_labels=labels
        on_open_search_result=Callback::new(move |result: SearchResult| {
            navigate.run(result.resource.clone());
        })
    />
}
```

While the palette is open and the trimmed query is non-empty, the component:

* debounces requests (`search_debounce_ms`, default `250` ms);
* discards stale responses using a monotonic request generation, and cancels
  in-flight work when the palette closes or the query changes;
* shows `Loading`, `Ready`, `Empty`, and sanitized `Error` states, with
  `role="status"` / `role="alert"` announcements;
* renders local commands first (unchanged filtering) and federated results in
  deterministic alphabetical resource groups (`group_search_results`);
* uses `role="listbox"` / `role="option"` / `aria-selected` / `aria-busy` and
  unified `↑` `↓` wrap-around navigation across local commands and grouped
  results, with `Enter`/click activation and `Esc` to close;
* routes a federated activation through `on_open_search_result`, while local
  activations still call `on_select(item.id)`.

`admin_core::InMemorySearchProvider` is available for tests, examples, and small
local datasets. `admin_rest::RestSearchProvider` calls
`GET /api/_admin/search` and mirrors `RestDataProvider`'s cookie credentials and
development `x-admin-role` header. The caller passed to `search_provider` is
context only — authorization is enforced server-side (see
[Federated search](../backend-and-cli/axum-crud-router.md#federated-search)).

## The smart query DSL

The filter input accepts structured predicates in addition to free text:

```text
status:Active amount:>5000 -stage:Lost acme
```

| Token | Meaning |
| :--- | :--- |
| `field:value` | equality (case-insensitive, numeric when both sides parse) |
| `-field:value` | negation |
| `field:>N` | numeric greater-than |
| `field:<N` | numeric less-than |
| `field:~text` | case-insensitive contains |
| `bare words` | free text across `searchable` columns |

Parsing is pure:

```rust
use admin_core::ParsedSmartQuery;

let query = ParsedSmartQuery::parse("status:Active amount:>5000 acme");
assert!(query.matches(&customer));
let filtered = query.filter(&rows);
```

`resource_page` splits the work: free-text terms go to the provider (`search=`),
structured predicates are applied locally. That way the DSL works against any
backend without teaching it a query language.

### Saved views

```rust
use admin_core::SavedViewPreset;

let views = load_saved_views("rust-admin:views:customers"); // localStorage
set_views.update(|list| list.push(SavedViewPreset::new("vip", "VIP accounts", "amount:>50000")));
persist_saved_views("rust-admin:views:customers", &views.get_untracked());
```

The bar ships with defaults (`All`, `Active`, `Pending`, `High Value > $50k`);
custom presets are appended and persisted. `on_delete_view` removes one.

## Guided tour overlay

`<GuidedTourOverlay />` walks new users through selector-bound steps with a
spotlight cutout, clamped tooltip, focus trap, and `localStorage` progress
persistence. No third-party tour library is required.

```rust
use admin_ui::{GuidedTourOverlay, TourCloseReason, TourPlacement, TourStep};
use leptos::prelude::Callback;

let steps = vec![
    TourStep::new("nav", "[data-tour=\"nav\"]", "Navigate", "Switch resources here.")
        .placement(TourPlacement::Right),
    TourStep::new("grid", "[data-tour=\"grid\"]", "Grid", "Sort and edit inline."),
];

view! {
    <GuidedTourOverlay
        steps=steps
        is_open=move || tour_open.get()
        on_close=Callback::new(move |reason: TourCloseReason| {
            if reason == TourCloseReason::Completed {
                // Show a completion toast or update onboarding state.
            }
            set_tour_open.set(false);
        })
    />
}
```

- **Selectors and fallback:** each step queries its `selector` on the DOM,
  scrolls the target into view, and measures its bounding rect. When the target
  is missing or has zero area, the step still renders centered with a
  `tour.target_missing` note instead of pointing at another element. Scroll and
  resize events (capture phase) keep the spotlight aligned.
- **Placement:** `TourPlacement::Auto` tries bottom, top, right, then left.
  Explicit placements flip to the opposite side when clipped, and the tooltip is
  always clamped inside the viewport margins (`12px`). The tooltip is capped to
  the viewport height (`calc(100vh - 24px)`) and scrolls internally so long
  steps never push Back/Skip/Next/Finish out of reach; rendered size is
  re-measured on resize without moving focus.
- **Focus and keyboard:** the overlay is modal (`role="dialog"`,
  `aria-modal="true"`), marks itself with `data-dialog-open="true"` and
  `data-guided-tour="open"` so existing sheets, dialogs, and the command palette
  treat it as a higher overlay (palette shortcuts including `Cmd/Ctrl+K` are
  ignored while the tour is open, and `ConfirmDialog` defers `Escape`/`Tab`),
  traps `Tab`/`Shift+Tab` inside the tooltip, closes with `Skipped` on `Escape`
  or Skip, and restores focus to the previously focused element on close or
  component disposal.
- **Persistence:** completed steps, finished, and skipped flags are stored
  best-effort under `rust-admin:guided-tour:v1` (override with `storage_key`).
  Progress is scoped to the storage key, not the step list, so hosts mounting
  multiple independent tours should pass a distinct `storage_key` for each one.
  Writes merge monotonically with the stored snapshot (completed step ids are
  unioned and `finished`/`skipped` are never cleared), so a stale tab cannot
  erase a peer tab's completion. Progress is decoded with a version probe;
  malformed/unsupported entries do not trap the user, and an unsupported newer
  version is never overwritten. `is_tour_completed(key)` reports whether the
  tour finished or was skipped.
- **Labels:** default labels resolve through `I18nController` (`action.back`,
  `action.next`, `action.skip`, `action.finish`, `tour.step_progress`,
  `tour.target_missing`); override any of them via `labels=TourLabels { .. }`.
  Mount standalone without an `I18nProvider`? Labels fall back to an
  unpersisted en-US controller.

## Time-travel undo

Unlike a timer-based "undo window", Rust-Admin keeps reversible snapshots:

```rust
pub struct UndoCommand<T> {
    pub label: String,
    pub before_rows: Vec<T>,
    pub after_rows: Vec<T>,
    pub affected_ids: Vec<RecordId>,
}
```

`UndoRedoController<T>` keeps two stacks (20 entries by default). Undo:

1. pops the command,
2. restores `before_rows` into the visible `Vec<T>`,
3. sends a compensating `update` (or re-inserts deleted rows),
4. pushes the command onto the redo stack,
5. toasts the label.

Redo does the mirror image. Both run at 0 ms in the UI; the backend calls are
fire-and-forget.

## Toasts

```rust
let toaster = expect_context::<ToastController>();
toaster.success("Saved Customers #42", "Committed by Sarah Connor (Admin)");
toaster.error("Rollback", "HTTP 403 — UI restored.");
toaster.info("Undo", "Update Customers #42");
toaster.warning("Export large", "…");
```

Toasts auto-dismiss after 3.8 s and the stack keeps at most four entries.

## Theme

`toggle_dark_mode()` toggles the `dark` class on `<html>`; `set_dark_mode(bool)` and
`is_dark_mode()` are available for persistence. Tailwind is configured with
`darkMode: "class"`.

---

Next: [Analytics dashboard →](analytics-dashboard.md)
