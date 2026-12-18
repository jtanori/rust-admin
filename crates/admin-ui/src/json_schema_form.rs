//! Schema-driven form renderer for the `admin_core::schema` JSON Schema subset.
//!
//! Supported properties render as the framework's standard inputs, with
//! validation driven by `minLength` / `maxLength` / `minimum` / `maximum` and
//! `required`. Schemas with structural [`admin_core::JsonSchema::problems`] are
//! refused visibly instead of rendering a partial form.

use admin_core::{FieldWidget, JsonSchema, SchemaField};
use admin_forms::{
    coerce_schema_values, initial_schema_values, use_form, validate_schema_values, FormContext,
    SchemaFormValues,
};
use leptos::prelude::*;
use serde_json::Value;

use crate::array_input::ArrayStringInput;
use crate::button::Button;
use crate::form_item::{FormDescription, FormItem, FormMessage};
use crate::input::{next_control_id, DatePicker, Input, Switch, Textarea};
use crate::label::Label;
use crate::select::{Select, SelectOption};

#[component]
pub fn JsonSchemaForm(
    #[prop(into)] schema: JsonSchema,
    #[prop(optional)] initial_values: Option<SchemaFormValues>,
    #[prop(optional)] on_submit: Option<Callback<SchemaFormValues>>,
    #[prop(optional)] submit_label: Option<String>,
    #[prop(optional, default = true)] show_submit: bool,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let problems = schema.problems();
    if !problems.is_empty() {
        let problem_items = problems
            .into_iter()
            .map(|problem| view! { <li>{problem}</li> })
            .collect_view();
        return view! {
            <div
                role="alert"
                class=format!(
                    "space-y-2 rounded-lg border border-rose-300 bg-rose-50 p-4 text-sm text-rose-800 dark:border-rose-900 dark:bg-rose-950/40 dark:text-rose-200 {class}"
                )
            >
                <p class="font-semibold">"This schema cannot be rendered."</p>
                <ul class="list-disc space-y-1 pl-5 text-xs">{problem_items}</ul>
            </div>
        }
        .into_any();
    }

    let title = schema.title.clone();
    let description = schema.description.clone();
    let fields = schema.fields();
    let initial = initial_schema_values(&schema, initial_values.as_ref());
    let validator_schema = schema.clone();
    let engine = use_form(
        initial,
        Some(move |values: &SchemaFormValues| validate_schema_values(&validator_schema, values)),
    );
    let form = engine.form;

    let fields_view = fields
        .into_iter()
        .map(|field| render_schema_field(field, form.clone()))
        .collect_view();

    let submit_schema = schema.clone();
    let submit_form = form.clone();
    let submit_label = submit_label.unwrap_or_else(|| "Submit".to_string());

    view! {
        <form
            class=format!("space-y-4 {class}")
            on:submit=move |event| {
                event.prevent_default();
                let form = submit_form.clone();
                if let Ok(values) = form.validate_all() {
                    let coerced = coerce_schema_values(&submit_schema, &values);
                    if let Some(handler) = on_submit {
                        handler.run(coerced);
                    }
                }
            }
        >
            {(title.is_some() || description.is_some()).then(|| view! {
                <div class="space-y-1">
                    {title.map(|title| view! {
                        <h3 class="text-sm font-semibold text-zinc-900 dark:text-zinc-50">{title}</h3>
                    })}
                    {description.map(|description| view! {
                        <p class="text-xs text-zinc-500 dark:text-zinc-400">{description}</p>
                    })}
                </div>
            })}

            {fields_view}

            {show_submit.then(|| view! {
                <Button kind="submit">{submit_label}</Button>
            })}
        </form>
    }
    .into_any()
}

fn render_schema_field(field: SchemaField, form: FormContext<SchemaFormValues>) -> impl IntoView {
    let key = field.key.clone();
    let field_id = next_control_id("ra-schema-field");
    let error_id = format!("{field_id}-error");
    let label = field.label.clone();
    let label_for_widget = label.clone();
    let description = field.description.clone();
    let required = field.required;

    let error_form = form.clone();
    let error_key = key.clone();
    let error_signal = Signal::derive(move || error_form.get_field_error(&error_key));
    let error_form = form.clone();
    let error_key = key.clone();
    let has_error_signal = Signal::derive(move || error_form.get_field_error(&error_key).is_some());

    let widget_view = match field.widget {
        FieldWidget::Text => {
            let value = string_value_signal(&form, &key);
            let on_input = string_input_handler(&form, &key);
            let on_blur = blur_handler(&form, &key);
            view! {
                <Input
                    id=field_id.clone()
                    described_by=error_id.clone()
                    value=value
                    on_input=on_input
                    on_blur=on_blur
                    has_error=has_error_signal
                    placeholder=label_for_widget
                />
            }
            .into_any()
        }
        FieldWidget::Multiline => {
            let value = string_value_signal(&form, &key);
            let on_input = string_input_handler(&form, &key);
            let on_blur = blur_handler(&form, &key);
            view! {
                <Textarea
                    id=field_id.clone()
                    described_by=error_id.clone()
                    value=value
                    on_input=on_input
                    on_blur=on_blur
                    has_error=has_error_signal
                    placeholder=label_for_widget
                    rows=4u32
                />
            }
            .into_any()
        }
        FieldWidget::Number { integer } => {
            let value = string_value_signal(&form, &key);
            let on_input = number_input_handler(&form, &key);
            let on_blur = blur_handler(&form, &key);
            let step = if integer { "1" } else { "any" };
            view! {
                <Input
                    id=field_id.clone()
                    described_by=error_id.clone()
                    input_type="number".to_string()
                    step=step.to_string()
                    value=value
                    on_input=on_input
                    on_blur=on_blur
                    has_error=has_error_signal
                    placeholder=label_for_widget
                />
            }
            .into_any()
        }
        FieldWidget::Boolean => {
            let value = bool_value_signal(&form, &key);
            let on_form = form.clone();
            let on_key = key.clone();
            let on_change = Callback::new(move |checked: bool| {
                let map_key = on_key.clone();
                on_form.set_values.update(move |values| {
                    values.insert(map_key, Value::Bool(checked));
                });
                on_form.validate_field(&on_key);
            });
            let on_blur = blur_handler(&form, &key);
            view! {
                <Switch
                    id=field_id.clone()
                    described_by=error_id.clone()
                    checked=value
                    on_change=on_change
                    on_blur=on_blur
                    has_error=has_error_signal
                    aria_label=label_for_widget
                />
            }
            .into_any()
        }
        FieldWidget::Select(options) => {
            let value = string_value_signal(&form, &key);
            let on_change = string_input_handler(&form, &key);
            let on_blur = blur_handler(&form, &key);
            let mut select_options = vec![SelectOption::new("", "Select…")];
            select_options.extend(
                options
                    .into_iter()
                    .map(|option| SelectOption::new(option.clone(), option)),
            );
            view! {
                <Select
                    id=field_id.clone()
                    described_by=error_id.clone()
                    value=value
                    on_change=on_change
                    on_blur=on_blur
                    has_error=has_error_signal
                    options=select_options
                />
            }
            .into_any()
        }
        FieldWidget::Date => {
            let value = string_value_signal(&form, &key);
            let on_change = string_input_handler(&form, &key);
            let on_blur = blur_handler(&form, &key);
            view! {
                <DatePicker
                    id=field_id.clone()
                    described_by=error_id.clone()
                    value=value
                    on_change=on_change
                    on_blur=on_blur
                    has_error=has_error_signal
                />
            }
            .into_any()
        }
        FieldWidget::StringArray => {
            let items = string_list_signal(&form, &key);
            let on_form = form.clone();
            let on_key = key.clone();
            let on_change = Callback::new(move |items: Vec<String>| {
                let map_key = on_key.clone();
                let encoded = items.into_iter().map(Value::String).collect::<Vec<_>>();
                on_form.set_values.update(move |values| {
                    values.insert(map_key, Value::Array(encoded));
                });
                on_form.validate_field(&on_key);
            });
            let on_blur = blur_handler(&form, &key);
            view! {
                <ArrayStringInput
                    id=field_id.clone()
                    described_by=error_id.clone()
                    aria_label=label_for_widget.clone()
                    items=items
                    on_change=on_change
                    on_blur=on_blur
                    has_error=has_error_signal
                />
            }
            .into_any()
        }
    };

    view! {
        <FormItem>
            <Label for_id=field_id.clone()>
                {label}
                {required.then(|| view! {
                    <span class="ml-0.5 text-rose-500" aria-hidden="true">"*"</span>
                })}
            </Label>
            {description
                .filter(|description| description != &field.label)
                .map(|description| view! { <FormDescription>{description}</FormDescription> })}
            {widget_view}
            <FormMessage id=error_id error=error_signal />
        </FormItem>
    }
}

fn string_value_signal(form: &FormContext<SchemaFormValues>, key: &str) -> Signal<String> {
    let form = form.clone();
    let key = key.to_string();
    Signal::derive(move || {
        form.values
            .with(|values| admin_forms::value_as_input_string(values, &key))
    })
}

fn bool_value_signal(form: &FormContext<SchemaFormValues>, key: &str) -> Signal<bool> {
    let form = form.clone();
    let key = key.to_string();
    Signal::derive(move || {
        form.values
            .with(|values| admin_forms::value_as_bool(values, &key))
    })
}

fn string_list_signal(form: &FormContext<SchemaFormValues>, key: &str) -> Signal<Vec<String>> {
    let form = form.clone();
    let key = key.to_string();
    Signal::derive(move || {
        form.values
            .with(|values| admin_forms::value_as_string_list(values, &key))
    })
}

fn string_input_handler(form: &FormContext<SchemaFormValues>, key: &str) -> Callback<String> {
    let form = form.clone();
    let key = key.to_string();
    Callback::new(move |raw: String| {
        let map_key = key.clone();
        form.set_values.update(move |values| {
            if raw.is_empty() {
                values.remove(&map_key);
            } else {
                values.insert(map_key, Value::String(raw));
            }
        });
        form.validate_field(&key);
    })
}

fn number_input_handler(form: &FormContext<SchemaFormValues>, key: &str) -> Callback<String> {
    let form = form.clone();
    let key = key.to_string();
    Callback::new(move |raw: String| {
        let map_key = key.clone();
        form.set_values.update(move |values| {
            if raw.trim().is_empty() {
                values.remove(&map_key);
            } else {
                values.insert(map_key, Value::String(raw));
            }
        });
        form.validate_field(&key);
    })
}

fn blur_handler(form: &FormContext<SchemaFormValues>, key: &str) -> Callback<()> {
    let form = form.clone();
    let key = key.to_string();
    Callback::new(move |()| {
        form.validate_field(&key);
    })
}
