//! `#[derive(AdminResource)]`
//!
//! Generates, from a single struct definition:
//!
//! 1. `impl AdminResource` — metadata, columns, field reflection, in-place
//!    mutation and select-field metadata.
//! 2. `Struct::validate_resource(&self)` — declarative validation rules.
//! 3. `<Struct>GeneratedForm` — a reactive Leptos form wired to
//!    `admin_forms::FormContext`.
//! 4. `impl admin_leptos::AdminResourceView` — makes the type usable with the
//!    generic `ResourcePage<T>` / `resource_page::<T>()` view.
//! 5. `<Struct>Page` — a concrete, prop-free page component.
//!
//! Struct attributes:
//! ```ignore
//! #[admin(resource = "customers", label = "Customers", icon = "♙")]
//! ```
//!
//! Field attributes:
//! ```ignore
//! #[admin(id, readonly, label = "ID", sortable)]
//! #[admin(label = "Email", input = "email", required, searchable)]
//! #[admin(label = "Status", select = "Active:Active,Pending:Pending")]
//! #[admin(label = "Score", min_length = 3, sortable)]
//! ```

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{parse_macro_input, Attribute, Data, DeriveInput, Fields, LitStr, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Text,
    Email,
    Number,
    Bool,
    Select,
    Unsupported,
}

#[derive(Debug, Clone, Default)]
struct FieldSpec {
    label: Option<String>,
    id: bool,
    readonly: bool,
    required: bool,
    min_length: Option<usize>,
    input_type: Option<String>,
    select_options: Option<Vec<(String, String)>>,
    sortable: bool,
    searchable: bool,
    hidden: bool,
    parent: bool,
}

#[derive(Debug, Default, Clone)]
struct ContainerSpec {
    resource: Option<String>,
    label: Option<String>,
    icon: Option<String>,
    kanban: Option<String>,
    sum: Option<String>,
    calendar: Option<String>,
}

fn parse_options(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| match item.split_once(':') {
            Some((value, label)) => (value.trim().to_string(), label.trim().to_string()),
            None => (item.to_string(), item.to_string()),
        })
        .collect()
}

fn parse_container(attrs: &[Attribute]) -> syn::Result<ContainerSpec> {
    let mut spec = ContainerSpec::default();

    for attr in attrs {
        if !attr.path().is_ident("admin") {
            continue;
        }

        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("resource") {
                spec.resource = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("label") {
                spec.label = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("icon") {
                spec.icon = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("kanban") {
                spec.kanban = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("sum") {
                spec.sum = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("calendar") {
                spec.calendar = Some(meta.value()?.parse::<LitStr>()?.value());
            }
            Ok(())
        })?;
    }

    Ok(spec)
}

fn parse_field(attrs: &[Attribute]) -> syn::Result<FieldSpec> {
    let mut spec = FieldSpec::default();

    for attr in attrs {
        if !attr.path().is_ident("admin") {
            continue;
        }

        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("id") {
                spec.id = true;
                spec.readonly = true;
            } else if meta.path.is_ident("readonly") {
                spec.readonly = true;
            } else if meta.path.is_ident("required") {
                spec.required = true;
            } else if meta.path.is_ident("sortable") {
                spec.sortable = true;
            } else if meta.path.is_ident("searchable") {
                spec.searchable = true;
            } else if meta.path.is_ident("hidden") {
                spec.hidden = true;
            } else if meta.path.is_ident("parent") {
                spec.parent = true;
            } else if meta.path.is_ident("label") {
                spec.label = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("input") {
                spec.input_type = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("min_length") {
                let lit: syn::LitInt = meta.value()?.parse()?;
                spec.min_length = Some(lit.base10_parse()?);
            } else if meta.path.is_ident("select") {
                let raw = meta.value()?.parse::<LitStr>()?.value();
                spec.select_options = Some(parse_options(&raw));
            }
            Ok(())
        })?;
    }

    Ok(spec)
}

fn type_ident(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn field_kind(ty: &Type, spec: &FieldSpec) -> FieldKind {
    if spec.select_options.is_some() {
        return FieldKind::Select;
    }

    match type_ident(ty).as_deref() {
        Some("String") | Some("str") => {
            if spec.input_type.as_deref() == Some("email") {
                FieldKind::Email
            } else {
                FieldKind::Text
            }
        }
        Some("u8") | Some("u16") | Some("u32") | Some("u64") | Some("usize") | Some("i8")
        | Some("i16") | Some("i32") | Some("i64") | Some("isize") | Some("f32") | Some("f64") => {
            FieldKind::Number
        }
        Some("bool") => FieldKind::Bool,
        _ => FieldKind::Unsupported,
    }
}

fn humanize(ident: &str) -> String {
    ident
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[proc_macro_derive(AdminResource, attributes(admin))]
pub fn derive_admin_resource(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);

    match expand(&ast) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand(ast: &DeriveInput) -> syn::Result<TokenStream2> {
    let struct_name = &ast.ident;
    let container = parse_container(&ast.attrs)?;
    let form_component_name = format_ident!("{}GeneratedForm", struct_name);
    let page_component_name = format_ident!("{}Page", struct_name);
    let form_module_name = format_ident!("__admin_form_{}", struct_name.to_string().to_lowercase());
    let page_module_name = format_ident!("__admin_page_{}", struct_name.to_string().to_lowercase());

    let resource_name = container
        .resource
        .clone()
        .unwrap_or_else(|| format!("{}s", struct_name.to_string().to_lowercase()));
    let resource_label = container
        .label
        .clone()
        .unwrap_or_else(|| struct_name.to_string());
    let resource_icon = container.icon.clone().unwrap_or_else(|| "▤".to_string());

    let fields = match &ast.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => &named.named,
            _ => {
                return Err(syn::Error::new_spanned(
                    struct_name,
                    "AdminResource only supports structs with named fields",
                ))
            }
        },
        _ => {
            return Err(syn::Error::new_spanned(
                struct_name,
                "AdminResource can only be derived on structs",
            ))
        }
    };

    let mut id_ident: Option<syn::Ident> = None;
    let mut parent_tokens: Option<TokenStream2> = None;
    let mut column_defs: Vec<TokenStream2> = Vec::new();
    let mut field_value_arms: Vec<TokenStream2> = Vec::new();
    let mut set_field_arms: Vec<TokenStream2> = Vec::new();
    let mut select_meta_items: Vec<TokenStream2> = Vec::new();
    let mut validation_checks: Vec<TokenStream2> = Vec::new();
    let mut form_fields: Vec<TokenStream2> = Vec::new();

    for field in fields {
        let Some(ident) = field.ident.as_ref() else {
            continue;
        };
        let name = ident.to_string();
        let spec = parse_field(&field.attrs)?;
        let kind = field_kind(&field.ty, &spec);
        let label = spec.label.clone().unwrap_or_else(|| humanize(&name));
        let field_id = format!("field-{name}");

        if spec.id {
            id_ident = Some(ident.clone());
        }

        if spec.parent {
            let type_name = type_ident(&field.ty).unwrap_or_default();
            parent_tokens = Some(if type_name == "Option" {
                quote! { self.#ident.clone().map(::admin_core::RecordId::from) }
            } else if matches!(kind, FieldKind::Number) {
                quote! {
                    if self.#ident == 0 {
                        ::std::option::Option::None
                    } else {
                        ::std::option::Option::Some(::admin_core::RecordId::from(self.#ident.clone()))
                    }
                }
            } else if matches!(kind, FieldKind::Text) {
                quote! {
                    if self.#ident.is_empty() {
                        ::std::option::Option::None
                    } else {
                        ::std::option::Option::Some(::admin_core::RecordId::from(self.#ident.clone()))
                    }
                }
            } else {
                quote! { ::std::option::Option::None }
            });
        }

        // ---- field_value() -------------------------------------------------
        let value_expr = if type_ident(&field.ty).as_deref() == Some("Option") {
            quote! {
                self.#ident
                    .as_ref()
                    .map(::std::string::ToString::to_string)
                    .unwrap_or_default()
            }
        } else {
            quote! { ::std::string::ToString::to_string(&self.#ident) }
        };
        field_value_arms.push(quote! {
            #name => #value_expr,
        });

        // ---- columns() -----------------------------------------------------
        if !spec.hidden {
            let is_badge = spec.select_options.is_some();
            let sortable = spec.sortable;
            let searchable = spec.searchable;
            let readonly = spec.readonly || spec.id;
            column_defs.push(quote! {
                ::admin_core::ColumnDef {
                    key: #name,
                    label: #label,
                    sortable: #sortable,
                    searchable: #searchable,
                    is_badge: #is_badge,
                    readonly: #readonly,
                }
            });
        }

        // ---- editable_select_fields() -------------------------------------
        if let Some(options) = &spec.select_options {
            let values: Vec<&str> = options.iter().map(|(value, _)| value.as_str()).collect();
            select_meta_items.push(quote! {
                ::admin_core::SelectFieldMeta {
                    key: #name,
                    label: #label,
                    options: ::std::vec![#(#values),*],
                }
            });
        }

        // ---- set_field_value() --------------------------------------------
        if !spec.readonly && !spec.hidden && !spec.id {
            let arm = match kind {
                FieldKind::Text | FieldKind::Email | FieldKind::Select => quote! {
                    #name => {
                        self.#ident = value.to_string();
                        true
                    }
                },
                FieldKind::Number => {
                    let ty = &field.ty;
                    quote! {
                        #name => match value.trim().parse::<#ty>() {
                            Ok(parsed) => {
                                self.#ident = parsed;
                                true
                            }
                            Err(_) => false,
                        }
                    }
                }
                FieldKind::Bool => quote! {
                    #name => match value.trim().to_ascii_lowercase().as_str() {
                        "true" | "1" | "yes" | "on" => {
                            self.#ident = true;
                            true
                        }
                        "false" | "0" | "no" | "off" => {
                            self.#ident = false;
                            true
                        }
                        _ => false,
                    }
                },
                FieldKind::Unsupported => quote! {},
            };

            if !matches!(kind, FieldKind::Unsupported) {
                set_field_arms.push(arm);
            }
        }

        // ---- validate_resource() ------------------------------------------
        if spec.required {
            match kind {
                FieldKind::Text | FieldKind::Email | FieldKind::Select => {
                    validation_checks.push(quote! {
                        v.check(
                            #name,
                            !c.#ident.trim().is_empty(),
                            format!("{} is required", #label),
                        );
                    });
                }
                FieldKind::Number => {
                    validation_checks.push(quote! {
                        v.check(
                            #name,
                            c.#ident.to_string().trim() != "0" && !c.#ident.to_string().is_empty(),
                            format!("{} must be greater than 0", #label),
                        );
                    });
                }
                _ => {}
            }
        }

        if let Some(min_length) = spec.min_length {
            if matches!(kind, FieldKind::Text | FieldKind::Email | FieldKind::Select) {
                validation_checks.push(quote! {
                    v.check(
                        #name,
                        c.#ident.trim().chars().count() >= #min_length,
                        format!("{} must be at least {} characters", #label, #min_length),
                    );
                });
            }
        }

        if kind == FieldKind::Email {
            validation_checks.push(quote! {
                v.check(
                    #name,
                    c.#ident.contains('@')
                        && c.#ident
                            .split_once('@')
                            .map(|(_, domain)| domain.contains('.'))
                            .unwrap_or(false),
                    format!("Enter a valid email address for {}", #label),
                );
            });
        }

        if let Some(options) = &spec.select_options {
            let values: Vec<&str> = options.iter().map(|(value, _)| value.as_str()).collect();
            let joined = values.join(", ");
            validation_checks.push(quote! {
                v.check(
                    #name,
                    ::std::matches!(c.#ident.as_str(), #(#values)|*),
                    format!("{} must be one of: {}", #label, #joined),
                );
            });
        }

        // ---- generated form field -----------------------------------------
        if spec.readonly || spec.hidden || spec.id || matches!(kind, FieldKind::Unsupported) {
            continue;
        }

        let value_signal = match kind {
            FieldKind::Text | FieldKind::Email | FieldKind::Select => quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || form.values.get().#ident.clone()
                })
            },
            FieldKind::Number | FieldKind::Bool => quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || ::std::string::ToString::to_string(&form.values.get().#ident)
                })
            },
            FieldKind::Unsupported => quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || ::std::string::ToString::to_string(&form.values.get().#ident)
                })
            },
        };

        let error_signal = quote! {
            ::leptos::prelude::Signal::derive({
                let form = form.get_value();
                move || form.get_field_error(#name).is_some()
            })
        };

        let message_signal = quote! {
            ::leptos::prelude::Signal::derive({
                let form = form.get_value();
                move || form.get_field_error(#name)
            })
        };

        let blur_handler = quote! {
            ::leptos::prelude::Callback::new({
                let form = form.get_value();
                move |_| form.set_field_touched(#name)
            })
        };

        if let Some(options) = &spec.select_options {
            let option_tokens: Vec<TokenStream2> = options
                .iter()
                .map(|(value, option_label)| {
                    quote! {
                        ::admin_ui::SelectOption {
                            value: #value.to_string(),
                            label: #option_label.to_string(),
                        }
                    }
                })
                .collect();

            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id.to_string()>{#label}</admin_ui::Label>
                    <admin_ui::Select
                        id=#field_id.to_string()
                        value=#value_signal
                        on_change=::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: ::std::string::String| {
                                form.set_values.update(|c| c.#ident = val);
                                form.validate_field(#name);
                            }
                        })
                        on_blur=#blur_handler
                        has_error=#error_signal
                        options=::std::vec![#(#option_tokens),*]
                    />
                    <admin_ui::FormMessage error=#message_signal />
                </admin_ui::FormItem>
            });
        } else {
            let input_type = match kind {
                FieldKind::Email => "email".to_string(),
                FieldKind::Number => "text".to_string(),
                _ => spec
                    .input_type
                    .clone()
                    .unwrap_or_else(|| "text".to_string()),
            };

            let input_handler = match kind {
                FieldKind::Number => {
                    let ty = &field.ty;
                    quote! {
                        ::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: ::std::string::String| {
                                if let Ok(parsed) = val.trim().parse::<#ty>() {
                                    form.set_values.update(|c| c.#ident = parsed);
                                }
                                form.validate_field(#name);
                            }
                        })
                    }
                }
                FieldKind::Bool => quote! {
                    ::leptos::prelude::Callback::new({
                        let form = form.get_value();
                        move |val: ::std::string::String| {
                            let parsed = matches!(
                                val.trim().to_ascii_lowercase().as_str(),
                                "true" | "1" | "yes" | "on"
                            );
                            form.set_values.update(|c| c.#ident = parsed);
                            form.validate_field(#name);
                        }
                    })
                },
                _ => quote! {
                    ::leptos::prelude::Callback::new({
                        let form = form.get_value();
                        move |val: ::std::string::String| {
                            form.set_values.update(|c| c.#ident = val);
                            form.validate_field(#name);
                        }
                    })
                },
            };

            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id.to_string()>{#label}</admin_ui::Label>
                    <admin_ui::Input
                        id=#field_id.to_string()
                        input_type=#input_type.to_string()
                        value=#value_signal
                        on_input=#input_handler
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                    <admin_ui::FormMessage error=#message_signal />
                </admin_ui::FormItem>
            });
        }
    }

    let id_getter = match id_ident {
        Some(ident) => quote! { ::admin_core::RecordId::from(self.#ident.clone()) },
        None => quote! { ::admin_core::RecordId::from(0u64) },
    };

    let parent_impl = match parent_tokens {
        Some(tokens) => quote! {
            fn parent_id(&self) -> ::std::option::Option<::admin_core::RecordId> {
                #tokens
            }
        },
        None => quote! {},
    };

    let kanban_group_impl = match &container.kanban {
        Some(field) => quote! {
            fn kanban_group_field() -> ::std::option::Option<&'static str> {
                ::std::option::Option::Some(#field)
            }
        },
        None => quote! {},
    };

    let kanban_sum_impl = match &container.sum {
        Some(field) => quote! {
            fn kanban_sum_field() -> ::std::option::Option<&'static str> {
                ::std::option::Option::Some(#field)
            }
        },
        None => quote! {},
    };

    let calendar_impl = match &container.calendar {
        Some(field) => quote! {
            fn calendar_field() -> ::std::option::Option<&'static str> {
                ::std::option::Option::Some(#field)
            }
        },
        None => quote! {},
    };

    let expanded = quote! {
        const _: () = {
            #[allow(unused_imports)]
            use admin_core as _admin_core_for_derive;

            impl ::admin_core::AdminResource for #struct_name {
                const RESOURCE_NAME: &'static str = #resource_name;
                const RESOURCE_LABEL: &'static str = #resource_label;
                const RESOURCE_ICON: &'static str = #resource_icon;

                fn record_id(&self) -> ::admin_core::RecordId {
                    #id_getter
                }

                fn columns() -> ::std::vec::Vec<::admin_core::ColumnDef> {
                    ::std::vec![#(#column_defs),*]
                }

                fn field_value(&self, key: &str) -> ::std::string::String {
                    match key {
                        #(#field_value_arms)*
                        _ => ::std::string::String::new(),
                    }
                }

                fn set_field_value(&mut self, key: &str, value: &str) -> bool {
                    match key {
                        #(#set_field_arms,)*
                        _ => false,
                    }
                }

                fn editable_select_fields() -> ::std::vec::Vec<::admin_core::SelectFieldMeta> {
                    ::std::vec![#(#select_meta_items),*]
                }

                #parent_impl

                #kanban_group_impl

                #kanban_sum_impl

                #calendar_impl
            }

            impl #struct_name {
                /// Generated from the `#[admin(...)]` field annotations.
                pub fn validate_resource(
                    c: &#struct_name,
                ) -> ::std::result::Result<(), ::admin_forms::FieldErrors> {
                    let mut v = ::admin_forms::ValidationCollector::new();
                    #(#validation_checks)*
                    v.finish()
                }
            }
        };

        #[doc(hidden)]
        pub mod #form_module_name {
            use super::*;
            use ::leptos::prelude::*;

            #[component]
            pub fn #form_component_name(
                form: ::admin_forms::FormContext<#struct_name>,
            ) -> impl IntoView {
                let form = ::leptos::prelude::StoredValue::new(form);
                ::leptos::view! {
                    <div class="space-y-4">
                        #(#form_fields)*
                    </div>
                }
            }
        }

        #[doc(inline)]
        pub use #form_module_name::#form_component_name;

        impl ::admin_leptos::AdminResourceView for #struct_name {
            fn validate(
                record: &Self,
            ) -> ::std::result::Result<(), ::admin_forms::FieldErrors> {
                <#struct_name>::validate_resource(record)
            }

            fn render_form(
                form: ::admin_forms::FormContext<Self>,
            ) -> ::leptos::prelude::AnyView {
                {
                    use ::leptos::prelude::*;
                    IntoAny::into_any(::leptos::view! {
                        <#form_component_name form=form />
                    })
                }
            }
        }

        #[doc(hidden)]
        pub mod #page_module_name {
            use super::*;
            use ::leptos::prelude::*;

            #[component]
            pub fn #page_component_name() -> impl IntoView {
                ::admin_leptos::resource_page::<#struct_name>()
            }
        }

        #[doc(inline)]
        pub use #page_module_name::#page_component_name;
    };

    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input() -> DeriveInput {
        syn::parse_quote! {
            #[admin(resource = "widgets", label = "Widgets", icon = "▤", kanban = "status")]
            pub struct Widget {
                #[admin(id, readonly, label = "ID", sortable)]
                pub id: u64,
                #[admin(label = "Name", required, min_length = 3, searchable, sortable)]
                pub name: String,
                #[admin(label = "Status", select = "Active:Active,Pending:Pending")]
                pub status: String,
                #[admin(parent, hidden)]
                pub parent_id: Option<u64>,
            }
        }
    }

    #[test]
    fn generated_tokens_are_valid_rust() {
        let tokens = expand(&sample_input()).expect("expansion failed");
        if let Err(error) = syn::parse2::<syn::File>(tokens.clone()) {
            panic!("generated code did not parse: {error}\n\n{tokens}");
        }
    }

    #[test]
    fn generates_expected_impls() {
        let tokens = expand(&sample_input()).unwrap().to_string();
        assert!(tokens.contains("impl :: admin_core :: AdminResource for Widget"));
        assert!(tokens.contains("fn validate_resource"));
        assert!(tokens.contains("WidgetGeneratedForm"));
        assert!(tokens.contains("WidgetPage"));
        assert!(tokens.contains("fn parent_id"));
        assert!(tokens.contains("fn kanban_group_field"));
    }
}
