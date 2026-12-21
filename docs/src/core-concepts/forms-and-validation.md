# Forms & validation

`admin-forms` is a headless form engine in the spirit of React Hook Form: field
state lives in signals, validation is a pure function, and dirtiness is derived.

## The three pieces

```rust
pub type FieldErrors = HashMap<String, Vec<String>>;

pub trait FormValidator<T> {
    fn validate(&self, data: &T) -> Result<(), FieldErrors>;
}

pub struct ValidationCollector { /* fluent accumulator */ }
```

Any `Fn(&T) -> Result<(), FieldErrors>` implements `FormValidator`, so plain
functions work:

```rust
fn validate_invoice(invoice: &Invoice) -> Result<(), FieldErrors> {
    let mut v = ValidationCollector::new();

    v.check("title", invoice.title.trim().chars().count() >= 3,
            "Title must be at least 3 characters");
    v.check("amount", invoice.amount > 0.0,
            "Amount must be greater than 0");
    v.check("status",
            matches!(invoice.status.as_str(), "Draft" | "Sent" | "Paid"),
            "Status must be one of: Draft, Sent, Paid");

    v.finish()
}
```

The macro generates exactly this shape as `T::validate_resource`.

## Creating a form

```rust
use admin_forms::use_form;

let engine = use_form(record.clone(), Some(Invoice::validate_resource));
let form = engine.form;             // FormContext<Invoice>
let submit = engine.handle_submit;  // Callback<Callback<Invoice>>
```

Wire it to a `<form>`:

```rust
view! {
    <form on:submit=move |ev| {
        ev.prevent_default();
        submit.run(Callback::new(move |valid: Invoice| {
            // persist `valid` (optimistic update, provider call, toast…)
        }));
    }>
        {Invoice::render_form(form.clone())}

        <button disabled=move || form.is_submitting.get()>
            {move || if form.is_submitting.get() { "Saving…" } else { "Save" }}
        </button>
    </form>
}
```

`handle_submit` validates first. On failure it marks every errored field as
touched (so messages appear) and never calls your callback.

## `FormContext<T>` API

| Member | Type | Purpose |
| :--- | :--- | :--- |
| `values` / `set_values` | `ReadSignal<T>` / `WriteSignal<T>` | current snapshot |
| `errors` / `set_errors` | `ReadSignal<FieldErrors>` | full error map |
| `touched` / `set_touched` | `ReadSignal<HashSet<String>>` | fields the user has visited |
| `is_submitting` | `ReadSignal<bool>` | submit in flight |
| `is_dirty` | `Memo<bool>` | `values != baseline` (initially `initial_values`, updated by `mark_clean`) |
| `initial_values` | `T` | immutable snapshot originally passed to `FormContext::new` |
| `get_field_error(field)` | `Option<String>` | first visible error (touched only) |
| `set_field_touched(field)` | `()` | marks a field visited |
| `validate_field(field)` | `()` | re-runs the validator, updates that field's errors |
| `validate_all()` | `Result<T, FieldErrors>` | full validation + touch errored fields |
| `check_valid()` | `bool` | runs the validator without modifying `touched` or `errors` |
| `mark_clean(saved)` | `()` | advances the clean baseline without overwriting newer edits in `values` |
| `replace_values(next)` | `()` | replaces `values` without moving the baseline; clears `errors` and `touched` |
| `reset()` | `()` | restore the latest clean baseline, clear errors/touched/submitting |

### Live validation

The generated form calls `validate_field` from every `on_input` / `on_change` /
`on_blur`. That gives immediate feedback without re-rendering sibling fields:

```rust
<Input
    value=Signal::derive({ let form = form.clone(); move || form.values.get().title.clone() })
    on_input=Callback::new({
        let form = form.clone();
        move |value: String| {
            form.set_values.update(|record| record.title = value);
            form.validate_field("title");
        }
    })
    on_blur=Callback::new({ let form = form.clone(); move |_| form.set_field_touched("title") })
    has_error=Signal::derive({ let form = form.clone(); move || form.get_field_error("title").is_some() })
/>
<FormMessage error=Signal::derive({ let form = form.clone(); move || form.get_field_error("title") })/>
```

Errors are only *displayed* once a field is touched, so a new form is not red on
arrival.

## Building fields by hand

`admin-ui` provides the shadcn primitives:

```rust
<FormItem>
    <Label for_id="invoice-title">"Title"</Label>
    <Input
        id="invoice-title"
        placeholder="Quarterly retainer"
        value=Signal::derive(move || title.get())
        on_input=Callback::new(move |value| title.set(value))
        has_error=Signal::derive(move || show_error.get())
    />
    <FormMessage error=Signal::derive(move || error_message.get()) />
</FormItem>
```

`Input` props: `value`, `on_input`, `on_blur`, `on_keydown`, `placeholder`,
`input_type`, `has_error`, `id`, `class`, `disabled`, `readonly`.
Reactive boolean props are `Option<Signal<bool>>`, so pass `Signal::derive(…)`
(or use `admin_ui::always(true)` for constants).

## Wizard and tabbed layouts

Long enterprise records can be split without losing state, because the form
context stays mounted across steps:

```rust
let step = RwSignal::new(0usize);

view! {
    <WizardForm
        steps=vec![
            FormStepMeta::new("General", "Name, owner, status"),
            FormStepMeta::new("Billing", "Amount, currency, terms"),
            FormStepMeta::new("Review", "Confirm and save"),
        ]
        active_step=step
        can_advance=Signal::derive(move || { /* per-step validity */ true })
        on_submit_final=Callback::new(move |_| { /* submit */ })
    >
        {move || match step.get() {
            0 => view! { /* fields */ }.into_any(),
            1 => view! { /* fields */ }.into_any(),
            _ => view! { /* summary */ }.into_any(),
        }}
    </WizardForm>
}
```

`TabbedForm` has the same shape with `tabs: Vec<&'static str>`.

## Autosave & unsaved-changes guard

`ResourcePage<T>` wires debounced autosave, draft recovery, and unsaved-changes
confirmation into its slide-over edit `<Sheet>` automatically.

### Configuring autosave

Provide an optional `AutoSaveConfig` in Leptos context (defaults to
`AutoSaveMode::Draft` with a `1000 ms` debounce; delays below `200 ms` are
clamped):

```rust
use admin_forms::AutoSaveConfig;
use leptos::prelude::*;

// Save drafts to localStorage (default)
provide_context(AutoSaveConfig::draft(1_000));

// Quietly commit valid, dirty edits through the DataProvider without closing the drawer
provide_context(AutoSaveConfig::auto_commit(1_500));

// Disable background persistence and draft recovery (manual Save only)
provide_context(AutoSaveConfig::off());
```

* **`Draft`** saves a versioned (`v1`) envelope to `localStorage` under a
  collision-free key scoped by resource, `RecordId` variant, and signed-in
  `user.id` (even while partially invalid so half-finished work survives a
  reload). The form stays dirty until explicitly saved.
* **`AutoCommit`** checks validity via `FormContext::check_valid` without
  touching untouched fields, commits pessimistically without toast spam, and
  advances the clean baseline via `mark_clean` once committed. On error it
  surfaces a **Retry** control on `<AutoSaveIndicator />`. It pauses if the
  active data source generation changes while the drawer is open.
* Both modes are skipped when the active role cannot edit (`!role.can_edit()`).

### Draft recovery & clearing

When reopening a record with a stored draft that differs from the current
record, `ResourcePage<T>` displays a recovery banner with **Restore** (calls
`replace_values`, keeping the baseline on the server record) and **Discard**.
Drafts survive reloads and failed saves, and are removed once a matching save
succeeds (single-tab best-effort `clear_form_draft_if_matches`, skipped in
`AutoSaveMode::Off`), when the user reverts edits back to the clean baseline
(for drafts written in the current session), or when the user explicitly
discards the draft or confirms discarding changes in the drawer. Drafts written
by an unsupported schema version are preserved untouched and are not overwritten
by older bundles (save manually instead).

### Guarding drawer dismissal & app navigation

* Inside `ResourcePage<T>`, closing a dirty `<Sheet>` (backdrop click, **✕**,
  **Cancel**, or `Escape`), switching to another record, or restoring a history
  revision prompts for confirmation before discarding unsaved edits.
* At the application root, create and provide an `UnsavedChangesGuard`, install
  `install_beforeunload_guard`, wrap route/logout transitions in
  `confirm_or_run`, and mount `<UnsavedChangesDialog />`:

```rust
use admin_leptos::{install_beforeunload_guard, UnsavedChangesDialog, UnsavedChangesGuard};

let unsaved_guard = UnsavedChangesGuard::new();
install_beforeunload_guard(unsaved_guard);
provide_context(unsaved_guard);
```

## AI-assisted text input

`PredictiveTextInput` resolves its provider from an explicit `provider` prop
first, then from `AiProviderContext` in Leptos context. A `SharedAiProvider`
registered directly with `provide_context` is not found (the input shows
"No AI provider configured"); call `provide_ai_provider(provider)` or provide
`AiProviderContext::new(provider)` explicitly. When one mounted input instance
is reused across records or fields, bind its improvement recovery and in-flight
requests to the current identity:

```rust
use admin_ui::{PredictiveTextInput, PredictiveTextInputPropsInternal};
use leptos::prelude::*;

let value = RwSignal::new(String::new());
let record_id = RwSignal::new("42".to_string());
let props = PredictiveTextInputPropsInternal::new(
    value,
    Callback::new(move |next: String| {
        // Persist into your FormContext / on_input handler.
        let _ = next;
    }),
)
.with_identity(Signal::derive(move || {
    format!("customers:{}:bio", record_id.get())
}));

view! { <PredictiveTextInput props=props /> }
```

Changing the identity signal cancels pending completions, discards in-flight
improvement results and restores drafts only for the current identity.
Remounting the component per record (for example with a keyed view or
conditionally replacing it) is an equivalent alternative when no identity
signal is available.

## Markdown and JSON editors

`admin-ui` exports controlled `MarkdownInput` and `JsonEditor` components, plus
`MarkdownPreview` and the `MarkdownField` display wrapper. The editors take a
`Signal<String>` and `Callback<String>`, so bind the value to your form state
and route changes through the same update path as other fields:

```rust,ignore
// `form` is the FormContext returned by `use_form`.
let markdown_form = form.clone();
let markdown_value = Signal::derive({
    let form = form.clone();
    move || form.values.with(|values| values.description.clone())
});
let markdown_on_input = Callback::new(move |value: String| {
    markdown_form.set_values.update(|values| values.description = value);
    markdown_form.validate_field("description");
});

view! {
    <FormItem>
        <Label for_id="description">"Description"</Label>
        <MarkdownInput
            id="description"
            value=markdown_value
            on_input=markdown_on_input
        />
    </FormItem>
}
```

Use the same controlled-value pattern for `JsonEditor`, and `MarkdownField` to
display a stored value through `MarkdownPreview`. The form
callback is responsible for updating the relevant value and calling
`form.validate_field("field_name")`; `FormItem` and `FormMessage` can then
present the field's touched validation error. This keeps submission, dirty
tracking, and validation in the ordinary `FormContext` lifecycle.

Markdown supports headings, paragraphs, unordered lists, emphasis, inline code,
and links. `Edit`, `Preview`, and `Split` switch the editor layout; toolbar
buttons append useful starter syntax at the current end of the value. Preview
escapes raw HTML and only creates links for `http`, `https`, `mailto`, and
fragment destinations. JSON keeps invalid intermediate text intact and shows
live parse feedback; validate again at submission using your form's validation
rules. These are lightweight editors, not a WYSIWYG or syntax-highlighted editor.

---

## Validation checklist

* **Pure functions only.** Validators must not read signals; they receive `&T`.
* **Field keys are strings.** Use the struct field names so `FormMessage` and the
  generated form agree.
* **Return every error, not the first.** `ValidationCollector` accumulates.
* **Numeric "required" means > 0** in the generated rules; if zero is legal, use
  only `sortable` and no `required` on that field.

---

Next: [SWR cache & optimistic UI →](swr-and-optimistic-ui.md)
