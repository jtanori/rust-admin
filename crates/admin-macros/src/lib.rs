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
    NullableBool,
    StringList,
    Select,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceType {
    U64,
    OptionU64,
    String,
    OptionString,
    RecordId,
    OptionRecordId,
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
    reference: Option<String>,
    reference_id: Option<String>,
    reference_label: Option<String>,
    sortable: bool,
    searchable: bool,
    hidden: bool,
    parent: bool,
    soft_delete: bool,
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
            } else if meta.path.is_ident("soft_delete") {
                spec.soft_delete = true;
                spec.hidden = true;
            } else if meta.path.is_ident("label") {
                spec.label = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("input") {
                spec.input_type = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("min_length") {
                let lit: syn::LitInt = meta.value()?.parse()?;
                spec.min_length = Some(lit.base10_parse()?);
            } else if meta.path.is_ident("select") {
                let lit: LitStr = meta.value()?.parse()?;
                let options = parse_options(&lit.value());
                if options.is_empty() {
                    return Err(syn::Error::new_spanned(
                        lit,
                        "`#[admin(select = \"...\")]` requires at least one option",
                    ));
                }
                spec.select_options = Some(options);
            } else if meta.path.is_ident("reference") {
                let lit: LitStr = meta.value()?.parse()?;
                let trimmed = lit.value().trim().to_string();
                if trimmed.is_empty() {
                    return Err(syn::Error::new_spanned(
                        lit,
                        "`#[admin(reference = \"...\")]` requires a non-empty resource name",
                    ));
                }
                spec.reference = Some(trimmed);
            } else if meta.path.is_ident("reference_id") {
                let lit: LitStr = meta.value()?.parse()?;
                let trimmed = lit.value().trim().to_string();
                if trimmed.is_empty() {
                    return Err(syn::Error::new_spanned(
                        lit,
                        "`#[admin(reference_id = \"...\")]` requires a non-empty field name",
                    ));
                }
                spec.reference_id = Some(trimmed);
            } else if meta.path.is_ident("reference_label") {
                let lit: LitStr = meta.value()?.parse()?;
                let trimmed = lit.value().trim().to_string();
                if trimmed.is_empty() {
                    return Err(syn::Error::new_spanned(
                        lit,
                        "`#[admin(reference_label = \"...\")]` requires a non-empty field name",
                    ));
                }
                spec.reference_label = Some(trimmed);
            }
            Ok(())
        })?;
    }

    if spec.reference_id.is_some() && spec.reference.is_none() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[admin(reference_id = \"...\")]` requires `#[admin(reference = \"...\")]`",
        ));
    }

    if spec.reference_label.is_some() && spec.reference.is_none() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[admin(reference_label = \"...\")]` requires `#[admin(reference = \"...\")]`",
        ));
    }

    if spec.reference.is_some() && spec.select_options.is_some() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "`#[admin(reference = \"...\")]` cannot be combined with `#[admin(select = \"...\")]`",
        ));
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

fn single_generic_arg<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != wrapper {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    if args.args.len() != 1 {
        return None;
    }
    match args.args.first()? {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    }
}

fn wire_type_ident(ty: &Type) -> Option<String> {
    let Type::Path(ty) = ty else { return None };
    if ty.qself.is_some() {
        return None;
    }
    let segments: Vec<_> = ty
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    let path: Vec<_> = segments.iter().map(String::as_str).collect();
    match path.as_slice() {
        // Unlike prelude types, bare RecordId has no standard meaning.
        [name] if *name != "RecordId" && ty.path.leading_colon.is_none() => {}
        ["std" | "core", "primitive", _]
        | ["std" | "alloc", "string", "String"]
        | ["std" | "alloc", "vec", "Vec"]
        | ["std" | "core", "option", "Option"]
        | ["admin_core", "RecordId"]
        | ["admin_core", "types", "RecordId"] => {}
        _ => return None,
    }
    segments.last().cloned()
}

// Only describe syntax whose wire shape is known. Bound recursion through
// nested containers by the syntax tree, and leave custom types unspecified.
fn wire_field_type(ty: &Type) -> Option<TokenStream2> {
    if let Some(inner) = single_generic_arg(ty, "Option").filter(|_| wire_type_ident(ty).is_some())
    {
        let inner = wire_field_type(inner)?;
        return Some(
            quote!(::admin_core::SchemaFieldType::Nullable(::std::boxed::Box::new(#inner))),
        );
    }
    if let Some(inner) = single_generic_arg(ty, "Vec").filter(|_| wire_type_ident(ty).is_some()) {
        let inner = wire_field_type(inner)?;
        return Some(quote!(::admin_core::SchemaFieldType::Array(::std::boxed::Box::new(#inner))));
    }
    let scalar = if let Type::Reference(reference) = ty {
        if wire_type_ident(&reference.elem).as_deref() != Some("str") {
            return None;
        }
        "str".to_owned()
    } else {
        wire_type_ident(ty)?
    };
    Some(match scalar.as_str() {
        "String" | "str" => quote!(::admin_core::SchemaFieldType::String),
        "bool" => quote!(::admin_core::SchemaFieldType::Boolean),
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "isize" => quote!(::admin_core::SchemaFieldType::Integer),
        "f32" | "f64" => quote!(::admin_core::SchemaFieldType::Number),
        "RecordId" => quote!(::admin_core::SchemaFieldType::RecordId),
        _ => return None,
    })
}

fn reference_type(ty: &Type) -> Option<ReferenceType> {
    if let Some(inner) = single_generic_arg(ty, "Option") {
        return match type_ident(inner).as_deref() {
            Some("u64") => Some(ReferenceType::OptionU64),
            Some("String") => Some(ReferenceType::OptionString),
            Some("RecordId") => Some(ReferenceType::OptionRecordId),
            _ => None,
        };
    }
    match type_ident(ty).as_deref() {
        Some("u64") => Some(ReferenceType::U64),
        Some("String") => Some(ReferenceType::String),
        Some("RecordId") => Some(ReferenceType::RecordId),
        _ => None,
    }
}

fn field_kind(ty: &Type, spec: &FieldSpec) -> FieldKind {
    if single_generic_arg(ty, "Vec")
        .and_then(type_ident)
        .as_deref()
        == Some("String")
    {
        return FieldKind::StringList;
    }

    if single_generic_arg(ty, "Option")
        .and_then(type_ident)
        .as_deref()
        == Some("bool")
    {
        return FieldKind::NullableBool;
    }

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
    let mut has_soft_delete = false;
    let mut field_schemas = Vec::new();
    let default_wire_fields = !ast.attrs.iter().any(|attr| attr.path().is_ident("serde"));
    let mut column_defs: Vec<TokenStream2> = Vec::new();
    let mut field_value_arms: Vec<TokenStream2> = Vec::new();
    let mut set_field_arms: Vec<TokenStream2> = Vec::new();
    let mut select_meta_items: Vec<TokenStream2> = Vec::new();
    let mut reference_meta_items: Vec<TokenStream2> = Vec::new();
    let mut field_type_meta_items: Vec<TokenStream2> = Vec::new();
    let mut validate_field_arms: Vec<TokenStream2> = Vec::new();
    let mut validation_checks: Vec<TokenStream2> = Vec::new();
    let mut form_fields: Vec<TokenStream2> = Vec::new();

    for field in fields {
        let Some(ident) = field.ident.as_ref() else {
            continue;
        };
        let name = ident.to_string();
        let spec = parse_field(&field.attrs)?;
        let ref_type = if spec.reference.is_some() {
            match reference_type(&field.ty) {
                Some(rt) => Some(rt),
                None => {
                    return Err(syn::Error::new_spanned(
                        &field.ty,
                        "`#[admin(reference = \"...\")]` only supports `u64`, `Option<u64>`, `String`, `Option<String>`, `RecordId`, and `Option<RecordId>`",
                    ));
                }
            }
        } else {
            None
        };
        let kind = field_kind(&field.ty, &spec);
        if kind == FieldKind::StringList {
            if let Some(options) = &spec.select_options {
                if options.iter().any(|(value, _)| value.trim().is_empty()) {
                    return Err(syn::Error::new_spanned(
                        field,
                        "`#[admin(select = \"...\")]` on `Vec<String>` cannot contain blank option values",
                    ));
                }
            }
        }
        let label = spec.label.clone().unwrap_or_else(|| humanize(&name));

        if spec.id {
            id_ident = Some(ident.clone());
        }

        if spec.soft_delete {
            if has_soft_delete {
                return Err(syn::Error::new_spanned(
                    field,
                    "only one field may be annotated with `#[admin(soft_delete)]`",
                ));
            }
            if name != "deleted_at" {
                return Err(syn::Error::new_spanned(
                    ident,
                    "`#[admin(soft_delete)]` must annotate a field named `deleted_at`",
                ));
            }
            if spec.id || spec.readonly || spec.parent || spec.reference.is_some() {
                return Err(syn::Error::new_spanned(
                    field,
                    "`#[admin(soft_delete)]` cannot be combined with `id`, `readonly`, `parent`, or `reference`",
                ));
            }
            let is_string = type_ident(&field.ty).as_deref() == Some("String");
            let is_opt_string = single_generic_arg(&field.ty, "Option")
                .and_then(type_ident)
                .as_deref()
                == Some("String");
            if !is_string && !is_opt_string {
                return Err(syn::Error::new_spanned(
                    &field.ty,
                    "`#[admin(soft_delete)]` only supports `String` or `Option<String>`",
                ));
            }
            has_soft_delete = true;
            if is_opt_string {
                set_field_arms.push(quote! {
                    #name => {
                        if value.trim().is_empty() {
                            self.#ident = ::std::option::Option::None;
                        } else {
                            self.#ident = ::std::option::Option::Some(value.to_string());
                        }
                        true
                    }
                });
            } else {
                set_field_arms.push(quote! {
                    #name => {
                        self.#ident = value.to_string();
                        true
                    }
                });
            }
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
        let value_expr = if kind == FieldKind::StringList {
            quote! { self.#ident.join(", ") }
        } else if type_ident(&field.ty).as_deref() == Some("Option") {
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
            let is_badge = spec.select_options.is_some() && kind != FieldKind::StringList;
            let sortable = spec.sortable;
            let searchable = spec.searchable;
            // String lists render comma-joined in the grid and untyped
            // `RecordId` references render without their String/Number tag;
            // keep both read-only for plain-text inline editing so commas or
            // numeric-looking string IDs are never corrupted on save. They
            // remain editable via their typed form inputs.
            let is_record_id_ref = matches!(
                ref_type,
                Some(ReferenceType::RecordId | ReferenceType::OptionRecordId)
            );
            let readonly =
                spec.readonly || spec.id || kind == FieldKind::StringList || is_record_id_ref;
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

        // A serde override can change the wire key, shape or visibility.
        // Conservatively omit annotated fields instead of describing the Rust name.
        if let Some(wire_type) = wire_field_type(&field.ty).filter(|_| {
            default_wire_fields
                && !spec.hidden
                && !field.attrs.iter().any(|attr| attr.path().is_ident("serde"))
        }) {
            let readonly = spec.readonly || spec.id;
            let required = spec.required;
            let key = name.strip_prefix("r#").unwrap_or(&name);
            let format = match spec.input_type.as_deref() {
                Some("email") => quote!(Some("email")),
                Some("url") => quote!(Some("uri")),
                Some("date") => quote!(Some("date")),
                _ => quote!(None),
            };
            let reference = match &spec.reference {
                Some(target) => quote!(Some(#target)),
                None => quote!(None),
            };
            let options = spec.select_options.iter().flatten().map(|(value, _)| value);
            field_schemas.push(quote! {
                ::admin_core::FieldSchema {
                    key: #key,
                    label: #label,
                    kind: #wire_type,
                    required: #required,
                    readonly: #readonly,
                    format: #format,
                    reference: #reference,
                    options: ::std::vec![#(#options),*],
                }
            });
        }

        // ---- field_types() / validate_field_value() -----------------------
        let is_date = ref_type.is_none()
            && kind == FieldKind::Text
            && spec.input_type.as_deref() == Some("date");
        let field_type_tokens = if ref_type.is_some() {
            quote! { ::admin_core::FieldType::Reference }
        } else if kind == FieldKind::StringList {
            quote! { ::admin_core::FieldType::StringList }
        } else if kind == FieldKind::NullableBool {
            quote! { ::admin_core::FieldType::NullableBoolean }
        } else if kind == FieldKind::Bool {
            quote! { ::admin_core::FieldType::Boolean }
        } else if spec.select_options.is_some() {
            quote! { ::admin_core::FieldType::Select }
        } else if kind == FieldKind::Email {
            quote! { ::admin_core::FieldType::Email }
        } else if kind == FieldKind::Number {
            quote! { ::admin_core::FieldType::Number }
        } else if is_date {
            quote! { ::admin_core::FieldType::Date }
        } else if kind == FieldKind::Text {
            quote! { ::admin_core::FieldType::Text }
        } else {
            quote! { ::admin_core::FieldType::Unsupported }
        };
        field_type_meta_items.push(quote! {
            ::admin_core::FieldTypeMeta {
                key: #name,
                field_type: #field_type_tokens,
            }
        });

        let can_set = !spec.readonly && !spec.hidden && !spec.id;
        let validate_arm = if !can_set {
            quote! {
                #name => ::std::result::Result::Err(format!("{} is not editable", #label)),
            }
        } else {
            let date_guard = if is_date {
                quote! {
                    let trimmed = value.trim();
                    if !trimmed.is_empty()
                        && ::admin_core::calendar::CivilDate::try_parse(trimmed).is_none()
                    {
                        return ::std::result::Result::Err(format!(
                            "{} must be a valid date (YYYY-MM-DD)",
                            #label
                        ));
                    }
                }
            } else {
                quote! {}
            };
            let failure_tokens = if let Some(rt) = ref_type {
                match rt {
                    ReferenceType::U64 => {
                        if spec.required {
                            quote! {
                                if value.trim().is_empty()
                                    || value.trim().parse::<u64>().ok()
                                        == ::std::option::Option::Some(0)
                                {
                                    format!("{} is required", #label)
                                } else {
                                    format!("{} requires a valid numeric ID", #label)
                                }
                            }
                        } else {
                            quote! { format!("{} requires a valid numeric ID", #label) }
                        }
                    }
                    ReferenceType::OptionU64 => {
                        if spec.required {
                            quote! {
                                if value.trim().is_empty() {
                                    format!("{} is required", #label)
                                } else {
                                    format!("{} requires a valid numeric ID", #label)
                                }
                            }
                        } else {
                            quote! { format!("{} requires a valid numeric ID", #label) }
                        }
                    }
                    ReferenceType::String | ReferenceType::OptionString => {
                        if spec.required {
                            quote! { format!("{} is required", #label) }
                        } else {
                            quote! { format!("Invalid value for {}", #label) }
                        }
                    }
                    ReferenceType::RecordId | ReferenceType::OptionRecordId => {
                        quote! { format!("{} cannot be edited as plain text", #label) }
                    }
                }
            } else {
                match kind {
                    FieldKind::Number => quote! { format!("{} must be a valid number", #label) },
                    FieldKind::Bool => quote! { format!("{} must be true or false", #label) },
                    FieldKind::NullableBool => {
                        if spec.required {
                            quote! {
                                match value.trim().to_ascii_lowercase().as_str() {
                                    "" | "none" | "null" | "unset" => {
                                        format!("{} is required", #label)
                                    }
                                    _ => format!("{} must be true or false", #label),
                                }
                            }
                        } else {
                            quote! { format!("{} must be true or false", #label) }
                        }
                    }
                    FieldKind::StringList => {
                        let required_guard = spec.required.then(|| {
                            quote! {
                                if parsed.is_empty() {
                                    return ::std::result::Result::Err(format!(
                                        "{} requires at least one item",
                                        #label
                                    ));
                                }
                            }
                        });
                        let options_guard = spec.select_options.as_ref().map(|options| {
                            let values: Vec<&str> =
                                options.iter().map(|(value, _)| value.as_str()).collect();
                            let joined = values.join(", ");
                            quote! {
                                if !parsed.iter().all(|item| ::std::matches!(item.as_str(), #(#values)|*)) {
                                    return ::std::result::Result::Err(format!(
                                        "{} items must be among: {}",
                                        #label,
                                        #joined
                                    ));
                                }
                            }
                        });
                        let min_guard = spec.min_length.map(|min_length| {
                            quote! {
                                if parsed.len() < #min_length {
                                    return ::std::result::Result::Err(format!(
                                        "{} must contain at least {} items",
                                        #label,
                                        #min_length
                                    ));
                                }
                            }
                        });
                        quote! {
                            {
                                let parsed: ::std::vec::Vec<::std::string::String> = value
                                    .split(',')
                                    .map(::std::primitive::str::trim)
                                    .filter(|part| !part.is_empty())
                                    .map(::std::string::ToString::to_string)
                                    .collect();
                                #required_guard
                                #options_guard
                                #min_guard
                                format!("Invalid value for {}", #label)
                            }
                        }
                    }
                    _ => quote! { format!("Invalid value for {}", #label) },
                }
            };
            quote! {
                #name => {
                    #date_guard
                    let mut candidate = self.clone();
                    if !::admin_core::AdminResource::set_field_value(
                        &mut candidate,
                        #name,
                        value,
                    ) {
                        return ::std::result::Result::Err(#failure_tokens);
                    }
                    match #struct_name::validate_resource(&candidate) {
                        ::std::result::Result::Ok(()) => ::std::result::Result::Ok(()),
                        ::std::result::Result::Err(errors) => {
                            ::std::result::Result::Err(
                                errors
                                    .get(#name)
                                    .and_then(|messages| messages.first())
                                    .cloned()
                                    .unwrap_or_else(|| format!("Invalid value for {}", #label)),
                            )
                        }
                    }
                }
            }
        };
        validate_field_arms.push(validate_arm);

        // ---- editable_select_fields() -------------------------------------
        if kind != FieldKind::StringList {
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
        }

        // ---- reference_fields() -------------------------------------------
        if let Some(target_resource) = &spec.reference {
            let label_field_tokens = match &spec.reference_label {
                Some(lf) => quote! { ::std::option::Option::Some(#lf) },
                None => quote! { ::std::option::Option::None },
            };
            reference_meta_items.push(quote! {
                ::admin_core::ReferenceFieldMeta {
                    key: #name,
                    label: #label,
                    target_resource: #target_resource,
                    label_field: #label_field_tokens,
                }
            });
        }

        // ---- set_field_value() --------------------------------------------
        if !spec.readonly && !spec.hidden && !spec.id {
            let clear_none = if spec.required {
                quote! { false }
            } else {
                quote! {
                    self.#ident = ::std::option::Option::None;
                    true
                }
            };
            let arm = if let Some(rt) = ref_type {
                match rt {
                    ReferenceType::U64 => {
                        let reject_zero = spec.required.then(|| {
                            quote! {
                                if parsed == 0 {
                                    return false;
                                }
                            }
                        });
                        quote! {
                            #name => match value.trim().parse::<u64>() {
                                Ok(parsed) => {
                                    #reject_zero
                                    self.#ident = parsed;
                                    true
                                }
                                Err(_) => false,
                            }
                        }
                    }
                    ReferenceType::OptionU64 => quote! {
                        #name => {
                            let trimmed = value.trim();
                            if trimmed.is_empty() {
                                #clear_none
                            } else {
                                match trimmed.parse::<u64>() {
                                    Ok(parsed) => {
                                        self.#ident = ::std::option::Option::Some(parsed);
                                        true
                                    }
                                    Err(_) => false,
                                }
                            }
                        }
                    },
                    ReferenceType::String => {
                        let reject_blank = spec.required.then(|| {
                            quote! {
                                if value.trim().is_empty() {
                                    return false;
                                }
                            }
                        });
                        quote! {
                            #name => {
                                #reject_blank
                                self.#ident = value.to_string();
                                true
                            }
                        }
                    }
                    ReferenceType::OptionString => quote! {
                        #name => {
                            if value.trim().is_empty() {
                                #clear_none
                            } else {
                                self.#ident = ::std::option::Option::Some(value.to_string());
                                true
                            }
                        }
                    },
                    // Plain-text `set_field_value` cannot preserve the
                    // `RecordId::String` vs `RecordId::Number` discriminant
                    // (e.g. `"0042"` vs `42`), so untyped writes fall through
                    // to `false`; edit these via the typed form picker instead.
                    ReferenceType::RecordId | ReferenceType::OptionRecordId => quote! {},
                }
            } else {
                match kind {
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
                    FieldKind::NullableBool => quote! {
                        #name => match value.trim().to_ascii_lowercase().as_str() {
                            "" | "none" | "null" | "unset" => {
                                #clear_none
                            }
                            "true" | "1" | "yes" | "on" => {
                                self.#ident = ::std::option::Option::Some(true);
                                true
                            }
                            "false" | "0" | "no" | "off" => {
                                self.#ident = ::std::option::Option::Some(false);
                                true
                            }
                            _ => false,
                        }
                    },
                    FieldKind::StringList => {
                        let select_guard = spec.select_options.as_ref().map(|options| {
                            let values: Vec<&str> =
                                options.iter().map(|(value, _)| value.as_str()).collect();
                            quote! {
                                if !parsed.iter().all(|item| ::std::matches!(item.as_str(), #(#values)|*)) {
                                    return false;
                                }
                            }
                        });
                        let required_guard = spec.required.then(|| {
                            quote! {
                                if parsed.is_empty() {
                                    return false;
                                }
                            }
                        });
                        let min_len_guard = spec.min_length.map(|min_length| {
                            quote! {
                                if parsed.len() < #min_length {
                                    return false;
                                }
                            }
                        });
                        quote! {
                            #name => {
                                let parsed: ::std::vec::Vec<::std::string::String> = value
                                    .split(',')
                                    .map(::std::primitive::str::trim)
                                    .filter(|part| !part.is_empty())
                                    .map(::std::string::ToString::to_string)
                                    .collect();
                                #select_guard
                                #required_guard
                                #min_len_guard
                                self.#ident = parsed;
                                true
                            }
                        }
                    }
                    FieldKind::Unsupported => quote! {},
                }
            };

            if !arm.is_empty() {
                set_field_arms.push(arm);
            }
        }

        // ---- validate_resource() ------------------------------------------
        if spec.required {
            if let Some(rt) = ref_type {
                let cond = match rt {
                    ReferenceType::U64 => quote! { c.#ident != 0 },
                    ReferenceType::OptionU64 => quote! { c.#ident.is_some() },
                    ReferenceType::String => quote! { !c.#ident.trim().is_empty() },
                    ReferenceType::OptionString => {
                        quote! { c.#ident.as_deref().is_some_and(|s| !s.trim().is_empty()) }
                    }
                    ReferenceType::RecordId => quote! {
                        !::std::matches!(&c.#ident, ::admin_core::RecordId::String(s) if s.trim().is_empty())
                    },
                    ReferenceType::OptionRecordId => quote! {
                        c.#ident.as_ref().is_some_and(|id| {
                            !::std::matches!(id, ::admin_core::RecordId::String(s) if s.trim().is_empty())
                        })
                    },
                };
                validation_checks.push(quote! {
                    v.check(#name, #cond, format!("{} is required", #label));
                });
            } else {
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
                    FieldKind::NullableBool => {
                        validation_checks.push(quote! {
                            v.check(
                                #name,
                                c.#ident.is_some(),
                                format!("{} is required", #label),
                            );
                        });
                    }
                    FieldKind::StringList => {
                        validation_checks.push(quote! {
                            v.check(
                                #name,
                                c.#ident.iter().any(|item| !item.trim().is_empty()),
                                format!("{} requires at least one item", #label),
                            );
                        });
                    }
                    _ => {}
                }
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
            } else if kind == FieldKind::StringList {
                validation_checks.push(quote! {
                    v.check(
                        #name,
                        c.#ident.iter().filter(|item| !item.trim().is_empty()).count() >= #min_length,
                        format!("{} must contain at least {} items", #label, #min_length),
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
            if kind == FieldKind::StringList {
                validation_checks.push(quote! {
                    v.check(
                        #name,
                        c.#ident.iter().all(|item| ::std::matches!(item.as_str(), #(#values)|*)),
                        format!("{} items must be among: {}", #label, #joined),
                    );
                });
            } else {
                validation_checks.push(quote! {
                    v.check(
                        #name,
                        ::std::matches!(c.#ident.as_str(), #(#values)|*),
                        format!("{} must be one of: {}", #label, #joined),
                    );
                });
            }
        }

        // ---- generated form field -----------------------------------------
        if spec.readonly
            || spec.hidden
            || spec.id
            || (ref_type.is_none() && matches!(kind, FieldKind::Unsupported))
        {
            continue;
        }

        let field_id =
            quote! { form_id_prefix.with_value(|prefix| format!("{prefix}-field-{}", #name)) };
        let error_id = quote! {
            form_id_prefix.with_value(|prefix| format!("{prefix}-field-{}-error", #name))
        };
        let label_id = quote! {
            form_id_prefix.with_value(|prefix| format!("{prefix}-field-{}-label", #name))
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

        if let (Some(target_resource), Some(rt)) = (&spec.reference, ref_type) {
            let ref_value_signal = match rt {
                ReferenceType::U64 => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || {
                            form.values.with(|c| {
                                (c.#ident != 0).then_some(::admin_core::RecordId::Number(c.#ident))
                            })
                        }
                    })
                },
                ReferenceType::OptionU64 => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || {
                            form.values
                                .with(|c| c.#ident.map(::admin_core::RecordId::Number))
                        }
                    })
                },
                ReferenceType::String => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || {
                            form.values.with(|c| {
                                (!c.#ident.is_empty())
                                    .then(|| ::admin_core::RecordId::String(c.#ident.clone()))
                            })
                        }
                    })
                },
                ReferenceType::OptionString => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || {
                            form.values.with(|c| {
                                c.#ident
                                    .as_ref()
                                    .filter(|id| !id.is_empty())
                                    .cloned()
                                    .map(::admin_core::RecordId::String)
                            })
                        }
                    })
                },
                ReferenceType::RecordId => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || {
                            form.values.with(|c| {
                                (!::std::matches!(&c.#ident, ::admin_core::RecordId::String(s) if s.trim().is_empty()))
                                    .then(|| c.#ident.clone())
                            })
                        }
                    })
                },
                ReferenceType::OptionRecordId => quote! {
                    ::leptos::prelude::Signal::derive({
                        let form = form.get_value();
                        move || form.values.with(|c| c.#ident.clone())
                    })
                },
            };

            let ref_change_body = match rt {
                ReferenceType::U64 => quote! {
                    match val {
                        ::std::option::Option::Some(::admin_core::RecordId::Number(0)) => {
                            form.set_field_touched(#name);
                            form.set_errors.update(|errors| {
                                errors.insert(
                                    #name.to_string(),
                                    ::std::vec![format!("{} cannot use ID 0", #label)],
                                );
                            });
                            return;
                        }
                        ::std::option::Option::Some(::admin_core::RecordId::Number(n)) => {
                            form.set_values.update(|c| c.#ident = n);
                        }
                        ::std::option::Option::Some(::admin_core::RecordId::String(_)) => {
                            form.set_field_touched(#name);
                            form.set_errors.update(|errors| {
                                errors.insert(
                                    #name.to_string(),
                                    ::std::vec![format!("{} requires a numeric ID", #label)],
                                );
                            });
                            return;
                        }
                        ::std::option::Option::None => {
                            form.set_values.update(|c| c.#ident = 0);
                        }
                    }
                },
                ReferenceType::OptionU64 => quote! {
                    match val {
                        ::std::option::Option::Some(::admin_core::RecordId::Number(n)) => {
                            form.set_values.update(|c| c.#ident = ::std::option::Option::Some(n));
                        }
                        ::std::option::Option::Some(::admin_core::RecordId::String(_)) => {
                            form.set_field_touched(#name);
                            form.set_errors.update(|errors| {
                                errors.insert(
                                    #name.to_string(),
                                    ::std::vec![format!("{} requires a numeric ID", #label)],
                                );
                            });
                            return;
                        }
                        ::std::option::Option::None => {
                            form.set_values.update(|c| c.#ident = ::std::option::Option::None);
                        }
                    }
                },
                ReferenceType::String => quote! {
                    match val {
                        ::std::option::Option::Some(::admin_core::RecordId::String(s)) => {
                            form.set_values.update(|c| c.#ident = s);
                        }
                        ::std::option::Option::Some(::admin_core::RecordId::Number(_)) => {
                            form.set_field_touched(#name);
                            form.set_errors.update(|errors| {
                                errors.insert(
                                    #name.to_string(),
                                    ::std::vec![format!("{} requires a string ID", #label)],
                                );
                            });
                            return;
                        }
                        ::std::option::Option::None => {
                            form.set_values.update(|c| c.#ident = ::std::string::String::new());
                        }
                    }
                },
                ReferenceType::OptionString => quote! {
                    match val {
                        ::std::option::Option::Some(::admin_core::RecordId::String(s)) => {
                            form.set_values.update(|c| c.#ident = ::std::option::Option::Some(s));
                        }
                        ::std::option::Option::Some(::admin_core::RecordId::Number(_)) => {
                            form.set_field_touched(#name);
                            form.set_errors.update(|errors| {
                                errors.insert(
                                    #name.to_string(),
                                    ::std::vec![format!("{} requires a string ID", #label)],
                                );
                            });
                            return;
                        }
                        ::std::option::Option::None => {
                            form.set_values.update(|c| c.#ident = ::std::option::Option::None);
                        }
                    }
                },
                ReferenceType::RecordId => quote! {
                    if let ::std::option::Option::Some(id) = val {
                        form.set_values.update(|c| c.#ident = id);
                    }
                },
                ReferenceType::OptionRecordId => quote! {
                    form.set_values.update(|c| c.#ident = val);
                },
            };

            let clearable = !spec.required && rt != ReferenceType::RecordId;
            let id_filter = match rt {
                ReferenceType::U64 => quote! { ::admin_ui::ReferenceIdFilter::NonZeroNumber },
                ReferenceType::OptionU64 => quote! { ::admin_ui::ReferenceIdFilter::Number },
                ReferenceType::String | ReferenceType::OptionString => {
                    quote! { ::admin_ui::ReferenceIdFilter::String }
                }
                ReferenceType::RecordId | ReferenceType::OptionRecordId => {
                    quote! { ::admin_ui::ReferenceIdFilter::Any }
                }
            };
            let ref_id_field = spec.reference_id.as_deref().unwrap_or("id");
            let widget = if let Some(lf) = &spec.reference_label {
                quote! {
                    <admin_ui::ReferenceAutocompleteInput
                        id=#field_id
                        described_by=#error_id
                        resource=#target_resource.to_string()
                        id_field=#ref_id_field.to_string()
                        label_field=#lf.to_string()
                        id_filter=#id_filter
                        value=#ref_value_signal
                        on_change=::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: ::std::option::Option<::admin_core::RecordId>| {
                                #ref_change_body
                                form.validate_field(#name);
                            }
                        })
                        on_blur=#blur_handler
                        has_error=#error_signal
                        clearable=#clearable
                    />
                }
            } else {
                quote! {
                    <admin_ui::ReferenceAutocompleteInput
                        id=#field_id
                        described_by=#error_id
                        resource=#target_resource.to_string()
                        id_field=#ref_id_field.to_string()
                        id_filter=#id_filter
                        value=#ref_value_signal
                        on_change=::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: ::std::option::Option<::admin_core::RecordId>| {
                                #ref_change_body
                                form.validate_field(#name);
                            }
                        })
                        on_blur=#blur_handler
                        has_error=#error_signal
                        clearable=#clearable
                    />
                }
            };

            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    #widget
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
            continue;
        }

        if kind == FieldKind::StringList {
            let list_signal = quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || form.values.with(|c| c.#ident.clone())
                })
            };
            let list_change = quote! {
                ::leptos::prelude::Callback::new({
                    let form = form.get_value();
                    move |val: ::std::vec::Vec<::std::string::String>| {
                        form.set_values.update(|c| c.#ident = val);
                        form.validate_field(#name);
                    }
                })
            };

            if spec.input_type.as_deref() == Some("array") {
                form_fields.push(quote! {
                    <admin_ui::FormItem>
                        <admin_ui::Label id=#label_id>{#label}</admin_ui::Label>
                        <admin_ui::ArrayStringInput
                            id=#field_id
                            aria_label=#label.to_string()
                            aria_labelledby=#label_id
                            described_by=#error_id
                            items=#list_signal
                            on_change=#list_change
                            on_blur=#blur_handler
                            has_error=#error_signal
                        />
                        <admin_ui::FormMessage id=#error_id error=#message_signal />
                    </admin_ui::FormItem>
                });
                continue;
            }

            let widget = if let Some(options) = &spec.select_options {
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
                quote! {
                    <admin_ui::MultiTagSelectInput
                        id=#field_id
                        described_by=#error_id
                        values=#list_signal
                        on_change=#list_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                        suggestions=::std::vec![#(#option_tokens),*]
                        allow_custom=false
                    />
                }
            } else {
                quote! {
                    <admin_ui::MultiTagSelectInput
                        id=#field_id
                        described_by=#error_id
                        values=#list_signal
                        on_change=#list_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                }
            };

            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    #widget
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
            continue;
        }

        if kind == FieldKind::Bool {
            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    <admin_ui::Switch
                        id=#field_id
                        checked=::leptos::prelude::Signal::derive({
                            let form = form.get_value();
                            move || form.values.with(|c| c.#ident)
                        })
                        on_change=::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: bool| {
                                form.set_values.update(|c| c.#ident = val);
                                form.set_field_touched(#name);
                                form.validate_field(#name);
                            }
                        })
                    />
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
            continue;
        }

        if kind == FieldKind::NullableBool {
            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label id=#label_id>{#label}</admin_ui::Label>
                    <admin_ui::NullableBooleanInput
                        id=#field_id
                        aria_labelledby=#label_id
                        described_by=#error_id
                        value=::leptos::prelude::Signal::derive({
                            let form = form.get_value();
                            move || form.values.with(|c| c.#ident)
                        })
                        on_change=::leptos::prelude::Callback::new({
                            let form = form.get_value();
                            move |val: ::std::option::Option<bool>| {
                                form.set_values.update(|c| c.#ident = val);
                                form.validate_field(#name);
                            }
                        })
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
            continue;
        }

        let value_signal = match kind {
            FieldKind::Text | FieldKind::Email | FieldKind::Select => quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || form.values.with(|c| c.#ident.clone())
                })
            },
            FieldKind::Number => quote! {
                ::leptos::prelude::Signal::derive({
                    let form = form.get_value();
                    move || form.values.with(|c| ::std::string::ToString::to_string(&c.#ident))
                })
            },
            _ => unreachable!(),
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
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    <admin_ui::Select
                        id=#field_id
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
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
        } else if kind == FieldKind::Text
            && matches!(
                spec.input_type.as_deref(),
                Some("date" | "time" | "datetime" | "datetime-local" | "color")
            )
        {
            let string_change = quote! {
                ::leptos::prelude::Callback::new({
                    let form = form.get_value();
                    move |val: ::std::string::String| {
                        form.set_values.update(|c| c.#ident = val);
                        form.validate_field(#name);
                    }
                })
            };
            let picker = match spec.input_type.as_deref() {
                Some("date") => quote! {
                    <admin_ui::DatePicker
                        id=#field_id
                        described_by=#error_id
                        value=#value_signal
                        on_change=#string_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                },
                Some("time") => quote! {
                    <admin_ui::TimePicker
                        id=#field_id
                        described_by=#error_id
                        value=#value_signal
                        on_change=#string_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                },
                Some("datetime" | "datetime-local") => quote! {
                    <admin_ui::DateTimePicker
                        id=#field_id
                        described_by=#error_id
                        value=#value_signal
                        on_change=#string_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                },
                Some("color") => quote! {
                    <admin_ui::ColorPicker
                        id=#field_id
                        described_by=#error_id
                        value=#value_signal
                        on_change=#string_change
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                },
                _ => unreachable!(),
            };
            form_fields.push(quote! {
                <admin_ui::FormItem>
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    #picker
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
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
                    <admin_ui::Label for_id=#field_id>{#label}</admin_ui::Label>
                    <admin_ui::Input
                        id=#field_id
                        described_by=#error_id
                        input_type=#input_type.to_string()
                        value=#value_signal
                        on_input=#input_handler
                        on_blur=#blur_handler
                        has_error=#error_signal
                    />
                    <admin_ui::FormMessage id=#error_id error=#message_signal />
                </admin_ui::FormItem>
            });
        }
    }

    let id_field_name = id_ident
        .as_ref()
        .map(|ident| ident.to_string())
        .unwrap_or_else(|| "id".to_string());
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

    let soft_delete_impl = has_soft_delete.then(|| {
        quote! {
            fn supports_soft_delete() -> bool {
                true
            }
        }
    });

    let form_id_binding = (!form_fields.is_empty()).then(|| {
        quote! {
            let form_id_prefix =
                ::leptos::prelude::StoredValue::new(::admin_ui::next_control_id("ra-form"));
        }
    });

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

                fn id_field() -> &'static str {
                    #id_field_name
                }

                fn columns() -> ::std::vec::Vec<::admin_core::ColumnDef> {
                    ::std::vec![#(#column_defs),*]
                }

                fn field_schemas() -> ::std::vec::Vec<::admin_core::FieldSchema> {
                    ::std::vec![#(#field_schemas),*]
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

                fn field_types() -> ::std::vec::Vec<::admin_core::FieldTypeMeta> {
                    ::std::vec![#(#field_type_meta_items),*]
                }

                fn validate_field_value(
                    &self,
                    key: &str,
                    value: &str,
                ) -> ::std::result::Result<(), ::std::string::String> {
                    match key {
                        #(#validate_field_arms)*
                        _ => ::std::result::Result::Err(format!("Unknown field '{key}'")),
                    }
                }

                fn editable_select_fields() -> ::std::vec::Vec<::admin_core::SelectFieldMeta> {
                    ::std::vec![#(#select_meta_items),*]
                }

                fn reference_fields() -> ::std::vec::Vec<::admin_core::ReferenceFieldMeta> {
                    ::std::vec![#(#reference_meta_items),*]
                }

                #parent_impl

                #kanban_group_impl

                #kanban_sum_impl

                #calendar_impl

                #soft_delete_impl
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
                #form_id_binding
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
        assert!(tokens.contains("fn field_types"));
        assert!(tokens.contains("fn validate_field_value"));
        assert!(tokens.contains("FieldTypeMeta"));
        assert!(tokens.contains("FieldType :: Select"));
        assert!(tokens.contains("WidgetGeneratedForm"));
        assert!(tokens.contains("WidgetPage"));
        assert!(tokens.contains("fn parent_id"));
        assert!(tokens.contains("fn kanban_group_field"));
        assert!(tokens.contains("fn reference_fields"));
    }

    #[test]
    fn generates_custom_id_field_metadata() {
        let input: DeriveInput = syn::parse_quote! {
            #[admin(resource = "widgets")]
            pub struct Widget {
                #[admin(id)]
                pub sku: String,
            }
        };
        let tokens = expand(&input).expect("expansion failed").to_string();
        assert!(
            tokens.contains("fn id_field () -> & 'static str { \"sku\" }"),
            "generated id_field must return the custom ID: {tokens}"
        );
    }

    #[test]
    fn generates_relational_and_specialized_inputs() {
        let input: DeriveInput = syn::parse_quote! {
            #[admin(resource = "tickets", label = "Tickets")]
            pub struct Ticket {
                #[admin(id, readonly)]
                pub id: u64,
                #[admin(reference = "customers", reference_label = "name", required)]
                pub customer_id: u64,
                #[admin(reference = "users")]
                pub assignee_id: Option<u64>,
                #[admin(reference = "products", reference_id = "sku", reference_label = "title")]
                pub product_sku: String,
                pub active: bool,
                pub verified: Option<bool>,
                pub tags: Vec<String>,
                #[admin(select = "a:A,b:B")]
                pub labels: Vec<String>,
                #[admin(select = "low:Low,high:High")]
                pub priority: String,
                #[admin(input = "array")]
                pub steps: Vec<String>,
                #[admin(input = "date")]
                pub due: String,
                #[admin(input = "time")]
                pub at_time: String,
                #[admin(input = "datetime")]
                pub scheduled: String,
                #[admin(input = "color")]
                pub color: String,
            }
        };
        let tokens = expand(&input).expect("expansion failed");
        syn::parse2::<syn::File>(tokens.clone()).expect("valid rust");
        let text = tokens.to_string();
        assert!(text.contains("ReferenceAutocompleteInput"));
        assert!(text.contains("Switch"));
        assert!(text.contains("NullableBooleanInput"));
        assert!(text.contains("MultiTagSelectInput"));
        assert!(text.contains("ArrayStringInput"));
        assert!(text.contains("DatePicker"));
        assert!(text.contains("TimePicker"));
        assert!(text.contains("DateTimePicker"));
        assert!(text.contains("ColorPicker"));
        assert!(text.contains("ReferenceFieldMeta"));
        assert!(text.contains("FieldType :: Reference"));
        assert!(text.contains("FieldType :: StringList"));
        assert!(text.contains("FieldType :: Boolean"));
        assert!(text.contains("FieldType :: NullableBoolean"));
        assert!(text.contains("FieldType :: Select"));
        assert!(text.contains("FieldType :: Date"));
        assert!(text.contains("FieldType :: Text"));
        assert!(text.contains("CivilDate :: try_parse"));
        assert!(text.contains("Unknown field"));
        assert!(text.contains("id_filter"));
        assert!(text.contains("ReferenceIdFilter :: NonZeroNumber"));
        assert!(text.contains("ReferenceIdFilter :: Number"));
        assert!(text.contains("ReferenceIdFilter :: String"));
        assert!(text.contains("id_field = \"sku\""));
        assert!(text.contains("aria_labelledby"));
        assert!(text.contains("described_by"));
        assert!(text.contains("requires a numeric ID"));
        assert!(text.contains("cannot use ID 0"));
        assert!(text.contains("requires a string ID"));
        assert!(text.contains("next_control_id"));
        assert!(text.contains("form_id_prefix"));
        assert!(!text.contains("RecordId :: String (ref s)"));
        assert!(!text.contains("values . get ()"));
    }

    #[test]
    fn rejects_invalid_reference_and_select_annotations() {
        let bad_type: DeriveInput = syn::parse_quote! {
            pub struct Bad {
                #[admin(reference = "customers")]
                pub flag: bool,
            }
        };
        assert!(expand(&bad_type).is_err());

        let empty_ref: DeriveInput = syn::parse_quote! {
            pub struct EmptyRef {
                #[admin(reference = "   ")]
                pub customer_id: u64,
            }
        };
        assert!(expand(&empty_ref).is_err());

        let orphan_label: DeriveInput = syn::parse_quote! {
            pub struct OrphanLabel {
                #[admin(reference_label = "name")]
                pub customer_id: u64,
            }
        };
        assert!(expand(&orphan_label).is_err());

        let empty_ref_id: DeriveInput = syn::parse_quote! {
            pub struct EmptyRefId {
                #[admin(reference = "products", reference_id = "  ")]
                pub product_sku: String,
            }
        };
        assert!(expand(&empty_ref_id).is_err());

        let orphan_ref_id: DeriveInput = syn::parse_quote! {
            pub struct OrphanRefId {
                #[admin(reference_id = "sku")]
                pub product_sku: String,
            }
        };
        assert!(expand(&orphan_ref_id).is_err());

        let empty_select_list: DeriveInput = syn::parse_quote! {
            pub struct EmptySelectList {
                #[admin(select = "")]
                pub tags: Vec<String>,
            }
        };
        assert!(expand(&empty_select_list).is_err());

        let blank_select_str: DeriveInput = syn::parse_quote! {
            pub struct BlankSelectStr {
                #[admin(select = " , , ")]
                pub status: String,
            }
        };
        assert!(expand(&blank_select_str).is_err());

        let valid_soft_delete: DeriveInput = syn::parse_quote! {
            #[derive(Clone, Default)]
            #[admin(resource = "docs", label = "Docs")]
            pub struct SoftDoc {
                #[admin(id)]
                pub id: u64,
                #[admin(soft_delete)]
                pub deleted_at: String,
            }
        };
        let rendered = expand(&valid_soft_delete)
            .expect("valid soft_delete")
            .to_string();
        assert!(rendered.contains("fn supports_soft_delete () -> bool { true }"));
        assert!(!rendered.contains("ColumnDef { key : \"deleted_at\""));
        assert!(rendered.contains("FieldTypeMeta { key : \"deleted_at\""));
        assert!(rendered.contains("\"deleted_at\" =>"));

        let opt_soft_delete: DeriveInput = syn::parse_quote! {
            #[derive(Clone, Default)]
            pub struct OptSoftDoc {
                #[admin(id)]
                pub id: u64,
                #[admin(soft_delete)]
                pub deleted_at: Option<String>,
            }
        };
        let opt_rendered = expand(&opt_soft_delete)
            .expect("valid Option<String> soft_delete")
            .to_string();
        assert!(opt_rendered.contains("fn supports_soft_delete () -> bool { true }"));

        let wrong_name: DeriveInput = syn::parse_quote! {
            pub struct WrongName {
                #[admin(soft_delete)]
                pub removed_at: String,
            }
        };
        assert!(expand(&wrong_name).is_err());

        let wrong_type: DeriveInput = syn::parse_quote! {
            pub struct WrongType {
                #[admin(soft_delete)]
                pub deleted_at: u64,
            }
        };
        assert!(expand(&wrong_type).is_err());

        let readonly_soft_delete: DeriveInput = syn::parse_quote! {
            pub struct ReadonlySoft {
                #[admin(soft_delete, readonly)]
                pub deleted_at: String,
            }
        };
        assert!(expand(&readonly_soft_delete).is_err());

        let blank_value_list: DeriveInput = syn::parse_quote! {
            pub struct BlankValueList {
                #[admin(select = ":None")]
                pub tags: Vec<String>,
            }
        };
        assert!(expand(&blank_value_list).is_err());

        // Scalar selects keep supporting an empty placeholder value.
        let scalar_placeholder: DeriveInput = syn::parse_quote! {
            pub struct ScalarPlaceholder {
                #[admin(select = ":None,a:A")]
                pub status: String,
            }
        };
        assert!(expand(&scalar_placeholder).is_ok());
    }
}

#[cfg(test)]
mod wire_schema_tests {
    use super::*;

    #[test]
    fn expansion_documents_known_visible_wire_fields() {
        let input = syn::parse_quote! {
            struct Example {
                #[admin(id)]
                custom_id: u64,
                #[admin(required, select = "a:A,b:B")]
                choice: Option<String>,
                #[admin(reference = "widgets")]
                widget: ::admin_core::RecordId,
                #[admin(readonly)]
                shadowed_id: RecordId,
                #[admin(hidden)]
                secret: String,
                #[serde(with = "custom")]
                custom_wire: String,
                unknown: Custom,
            }
        };
        let expansion = expand(&input).unwrap().to_string();
        let fields = expansion
            .split("fn field_schemas")
            .nth(1)
            .unwrap()
            .split("fn field_value")
            .next()
            .unwrap();
        for known in [
            "custom_id",
            "choice",
            "widget",
            "Nullable",
            "RecordId",
            "widgets",
        ] {
            assert!(fields.contains(known), "missing {known}: {fields}");
        }
        for omitted in ["secret", "custom_wire", "unknown", "shadowed_id"] {
            assert!(!fields.contains(omitted), "unexpected {omitted}: {fields}");
        }
    }

    #[test]
    fn qualified_wire_types_must_use_known_paths() {
        for ty in [
            "RecordId",
            "Option<RecordId>",
            "domain::RecordId",
            "domain::Option<String>",
            "Vec<domain::String>",
        ] {
            assert!(
                wire_field_type(&syn::parse_str(ty).unwrap()).is_none(),
                "{ty}"
            );
        }
        for ty in [
            "::admin_core::RecordId",
            "std::vec::Vec<core::option::Option<alloc::string::String>>",
        ] {
            assert!(
                wire_field_type(&syn::parse_str(ty).unwrap()).is_some(),
                "{ty}"
            );
        }
    }

    #[test]
    fn wire_type_recurses_through_nullable_array_items() {
        let ty = syn::parse_quote!(Vec<Option<Vec<bool>>>);
        let tokens = wire_field_type(&ty).unwrap().to_string();
        assert_eq!(tokens.matches("Array").count(), 2);
        assert!(tokens.contains("Nullable"));
        assert!(tokens.contains("Boolean"));
    }
}
