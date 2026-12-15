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
| `is_dirty` | `Memo<bool>` | `values != initial_values` |
| `initial_values` | `T` | baseline for reset/dirty |
| `get_field_error(field)` | `Option<String>` | first visible error (touched only) |
| `set_field_touched(field)` | `()` | marks a field visited |
| `validate_field(field)` | `()` | re-runs the validator, updates that field's errors |
| `validate_all()` | `Result<T, FieldErrors>` | full validation + touch errored fields |
| `reset()` | `()` | restore initial values, clear errors/touched |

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

## Validation checklist

* **Pure functions only.** Validators must not read signals; they receive `&T`.
* **Field keys are strings.** Use the struct field names so `FormMessage` and the
  generated form agree.
* **Return every error, not the first.** `ValidationCollector` accumulates.
* **Numeric "required" means > 0** in the generated rules; if zero is legal, use
  only `sortable` and no `required` on that field.

---

Next: [SWR cache & optimistic UI →](swr-and-optimistic-ui.md)
