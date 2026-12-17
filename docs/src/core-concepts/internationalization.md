# Internationalization (i18n)

RustAdmin splits localization across two layers so server crates and tests stay
free of DOM dependencies:

- **`admin-core::i18n`** — the `Locale` enum (`EnUs`, `DeDe`, `FrFr`, `EsEs`,
  `JaJp`), BCP-47 parsing (`from_id`, `from_id_or_language`), locale-aware
  number/integer/count/date formatting, single-pass `{placeholder}`
  interpolation, `TranslationOverrides`, JSON helpers for multi-locale fields,
  and the built-in 5-locale translation catalog.
- **`admin-ui::i18n`** *(re-exported from `admin-leptos`)* — the reactive
  `I18nController`, `<I18nProvider />`, context hooks (`provide_i18n`,
  `try_use_i18n`, `use_i18n`), `<LocalesMenuButton />`, and
  `density_label` / `aggregation_label` helpers.
- **`admin-ui::translatable`** — `<TranslatableFieldTabs />` for editing
  `BTreeMap<Locale, String>` record fields.

## Providing `I18nController`

Provide one controller near the root of your application. `from_preferences()`
loads `WorkspacePreferences.locale` from `rust-admin:preferences:v1` (falling
back to `en-US`) and updates `<html lang="...">` on `wasm32`:

```rust,ignore
use admin_ui::{provide_i18n, I18nController};

let i18n = provide_i18n(I18nController::from_preferences());
```

Or wrap the subtree with `<I18nProvider />`:

```rust,ignore
use admin_ui::{I18nController, I18nProvider};

let controller = I18nController::from_preferences()
    .with_available_locales(vec![Locale::EnUs, Locale::EsEs, Locale::FrFr]);

view! {
    <I18nProvider controller=controller>
        <App />
    </I18nProvider>
}
```

Use `.without_persistence()` for isolated previews or tests that should not
touch `localStorage`. On non-`wasm32` targets, DOM and storage helpers are safe
no-ops.

### Reading translations & formatting values

Call `use_i18n()` once during component setup (not inside a reactive closure).
If no provider is mounted, it returns an unpersisted `en-US` fallback.

- `i18n.t("action.save")` / `i18n.t_untracked("action.save")` — look up a key.
- `i18n.tf("action.select_rows", &[("count", &n)])` / `tf_untracked` — single-pass
  `{name}` interpolation (replacement text is never re-scanned).
- `i18n.format_count(u64)`, `i18n.format_integer(i64)`, `i18n.format_number(f64, digits)`,
  `i18n.format_date(CivilDate)` — reactive locale formatting.

### Host overrides

Pass a `TranslationOverrides` map to `.with_overrides(...)`. Lookups check the
requested locale's override, then its built-in catalog entry, then the `en-US`
override, then the `en-US` built-in catalog entry, and finally the key itself.

```rust,ignore
use admin_core::i18n::{Locale, TranslationOverrides};
use std::collections::HashMap;

let mut overrides = TranslationOverrides::new();
overrides.insert(
    Locale::EsEs,
    HashMap::from([("crm.welcome".into(), "Bienvenido".into())]),
);

let i18n = I18nController::from_preferences().with_overrides(overrides);
```

## `<LocalesMenuButton />` & `<AppShell />`

`<LocalesMenuButton />` renders a WAI-ARIA menu button (`role="menu"`,
`role="menuitemradio"`, `lang` per option, `ArrowUp`/`ArrowDown`/`Home`/`End`,
`Escape` restoring trigger focus, `Tab` close, and outside-click dismissal).
When a user selects a locale, `set_locale` re-reads `WorkspacePreferences`
before saving so unrelated preferences (theme, accent, density, column layout)
are preserved.

`<AppShell />` automatically renders `<LocalesMenuButton />` in the header when
an `I18nController` is present in context. Pass `show_locale_switcher=false` to
hide it. The `/settings` panel's **Locale** selector stays synchronized with the
controller in both directions without writing duplicate `localStorage` entries.

## `<TranslatableFieldTabs />`

Use `<TranslatableFieldTabs />` to edit per-locale record text stored as a
`BTreeMap<Locale, String>`:

```rust,ignore
use admin_core::i18n::Locale;
use admin_ui::TranslatableFieldTabs;
use leptos::prelude::*;
use std::collections::BTreeMap;

let (title, set_title) = signal(BTreeMap::from([
    (Locale::EnUs, "Starter plan".to_string()),
]));

view! {
    <TranslatableFieldTabs
        label="Plan title"
        values=title
        on_change=Callback::new(move |next| set_title.set(next))
        required_locales=vec![Locale::EnUs]
    />
}
```

Set `multiline=true` (and optional `rows`) for a `<textarea>`. When a column
stores translations as a JSON object keyed by BCP-47 IDs, convert at the form
boundary with `admin_core::i18n::parse_localized_json` and
`serialize_localized_json`.

## Adding or changing strings

All built-in keys live in `crates/admin-core/src/i18n.rs`. Unit tests verify
that every `Locale` in `Locale::ALL` covers the exact same key set as `en-US`,
with no duplicates and consistent `{placeholder}` names.
