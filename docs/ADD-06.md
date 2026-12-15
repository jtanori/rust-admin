# Rust-Admin vs. React-Admin — Comprehensive Enterprise Gap Analysis

With this last section, we now have a much more complete specification for what Rust-Admin should become.

Your breakdown also exposes something important: **we have concentrated on building individual features, but we haven't yet established the complete extensibility model that makes React-Admin a framework rather than just an admin application.**

For example, having a virtualized grid is different from allowing developers to replace its rendering, controllers, inputs, filtering, navigation, and data provider independently.

I would make that distinction central to our next development phase.

## 1. Corrections to Our Previous Assessment

I previously overstated our feature parity. We need to distinguish between what exists in your repository, what we have designed, and what actually works end-to-end.

From your last `repo_audit.md`, we know that the workspace compiles natively and contains many of the foundational crates. However, that audit does not establish that all the subsequent implementations have been applied or that their functionality has been verified.

We should also clarify a few React-Admin details before using them as our specification.

| Topic | Clarification |
|---|---|
| Material UI | React-Admin's default UI uses Material UI, but its headless layer, `ra-core`, is independent of Material UI. The supported MUI version depends on the React-Admin release. |
| Guessers | Standard React-Admin provides `ListGuesser`, `EditGuesser`, and `ShowGuesser`. `CreateGuesser` is associated with other integrations, notably API Platform Admin. We can support all four regardless. |
| Enterprise packages | Generally published under the `@react-admin/` namespace. Installing the enterprise bundle does not automatically provide the required backend services. |
| First-run configurator | React-Admin provides project scaffolding. The database connection and first-superadmin wizard we discussed is an additional Rust-Admin capability, not a standard React-Admin requirement. |
| Database connections | React-Admin primarily connects to APIs through data providers. Direct database configuration would differentiate our full-stack framework. |
| AG Grid | Advanced AG Grid Enterprise functionality may require separate licensing. We should implement the equivalent capabilities natively in Rust. |
| AI | A string formatter is not an AI implementation. A genuine equivalent requires an inference provider. |
| Performance | Our latency, memory, frame-rate, and bundle-size targets must be established through reproducible benchmarks, not assumed from the architecture. |

I cannot independently verify the current 2026 subscription prices from this session. We should retain the prices you collected as provisional until checked against the [official Enterprise Edition website](https://marmelab.com/ra-enterprise/).

---

# 2. Complete Enterprise Edition Coverage Matrix

The following assessment uses your **actual repository audit** as the baseline, rather than assuming that every previously proposed implementation has been completed.

### Status legend

- 🟢 **Present** — identifiable implementation exists in the audit.
- 🟡 **Partial** — foundations exist, but complete behavior is not established.
- 🔵 **Proposed** — previously designed, but not established by the audit.
- 🔴 **Gap** — no identifiable equivalent in the audit.

## Enterprise packages

| React-Admin Enterprise | Rust-Admin equivalent | Status | Remaining work |
|---|---|:---:|---|
| `ra-ai` | `admin-ai` | 🔴 | Actual inference providers, predictive text, text improvement, suggestion acceptance and rejection |
| `ra-audit-log` | `AuditController`, `AuditEvent`, `AuditDrawer` | 🟡 | Persistent server-side event storage, actor attribution, before/after values, filtering, per-record history |
| `ra-calendar` | `CalendarView<T>` | 🔵 | Real date calculations, day/week/month views, event creation, resizing, time zones, rescheduling |
| `ra-datagrid-ag` | `admin-grid` | 🟡 | Grouping, pivoting, aggregation, column pinning, resizing, rearrangement, advanced selection |
| `ra-editable-datagrid` | `ActiveCell`, `virtual_data_grid` | 🟡 | Configurable editors, inline creation, validation, keyboard traversal, save/cancel behavior |
| `ra-form-layout` | `WizardForm`, `TabbedForm`, `Sheet`, `Dialog` | 🟡 | Accordion, long forms, auto-save, persistent drafts, configurable toolbars and dialog CRUD |
| `ra-json-schema-form` | `admin-schema` | 🔴 | Runtime JSON Schema interpretation, form generation and validation |
| `ra-markdown` | `admin-editor` | 🔴 | Markdown editing, preview, rendering, formatting toolbar, sanitization |
| `ra-navigation` | `AppShell`, `CommandPalette` | 🟡 | Breadcrumbs, nested menus, alternative layouts, route-aware navigation |
| `ra-rbac` | `EnterprisePolicy`, `FieldPermission`, `Role` | 🟡 | Extensible permission provider, centralized access gates, server enforcement across every operation |
| `ra-realtime` | `LiveHub`, `EntityDelta`, `LiveFeed`, `RecordLock` | 🟡 | Complete pub/sub contract, lock acquisition and renewal, conflict resolution, reconnection |
| `ra-relationships` | `DataLoader`, `reference_field` | 🟡 | One-to-many editing, many-to-many relationships, join-table synchronization, relational inputs |
| `ra-search` | `admin-search` | 🔴 | Cross-resource search provider, grouped results, external engine adapters |
| `ra-tour` | `GuidedTour` | 🔵 | Interactive spotlight tours, positioning, persistence, translations and keyboard navigation |
| `ra-tree` | `HierarchicalResource`, `virtual_tree_grid` | 🟡 | Drag-and-drop reparenting, sibling ordering, lazy loading, tree editing |
| `ra-enterprise` | `rust-admin` facade crate | 🔴 | A unified developer-facing framework with optional feature bundles and automatic registration |

### Additional capabilities from your previous lists

| Feature | Status | Remaining work |
|---|:---:|---|
| Soft delete and recycle bin | 🔵 | Persistent deletion metadata, restore, purge, retention policies |
| Revision history | 🟡 | Persistent revisions, version comparisons, conflict-safe restoration |
| Configurable components | 🔵 | Runtime configuration of lists, forms, fields, layouts and widgets |
| First-run configurator | 🔵 | Secure bootstrap, actual database connection testing, persistent administrator creation |
| Loading and lifecycle states | 🔵 | Complete integration across every controller and view |
| Internationalization | 🔵 | Translation provider, pluralization, formatting, locale switching, RTL |
| Data providers | 🟡 | Complete provider contract, lifecycle hooks, additional protocol adapters |
| Authentication providers | 🟡 | Pluggable authentication, session management, external identity providers |
| Database connectors | 🔵 | Real persistence adapters and connection pools, not just query translators |
| Runtime guessers | 🔴 | API response introspection and automatic page generation |
| Theme customization | 🟡 | Semantic tokens, component overrides and theme configuration |
| Advanced form inputs | 🔵 | Nested arrays, references, dates, rich content, multidimensional choices |
| Headless CRUD controllers | 🟡 | Dedicated Show, Edit, Create, Delete and DeleteMany controllers |

The biggest insight here is that **we have a substantial foundation, but there is still significant framework-level work remaining**.

---

# 3. Missing Feature: A Complete Theming Engine

Our current `admin-ui/src/theme.rs` exposes:

```rust
pub fn toggle_dark_mode() -> bool
pub fn set_dark_mode(enabled: bool)
pub fn is_dark_mode() -> bool
```

That's a theme switcher, not a complete theming engine.

We need something comparable to Material UI's theme configuration combined with shadcn/ui's CSS variable architecture.

## Proposed `admin-theme` architecture

```text
admin-theme/
├── src/
│   ├── lib.rs
│   ├── provider.rs
│   ├── tokens.rs
│   ├── colors.rs
│   ├── typography.rs
│   ├── spacing.rs
│   ├── radius.rs
│   ├── shadows.rs
│   ├── density.rs
│   ├── components.rs
│   ├── persistence.rs
│   └── presets/
│       ├── zinc.rs
│       ├── slate.rs
│       ├── neutral.rs
│       ├── indigo.rs
│       └── emerald.rs
```

### Theme configuration capabilities

| Category | Options |
|---|---|
| Color mode | Light, Dark, System |
| Primary color | Custom color or predefined palette |
| Semantic colors | Success, Warning, Error, Information |
| Background | Background, Card, Popover, Muted |
| Borders | Border color, thickness, radius |
| Typography | Font family, size, weight, line height |
| Density | Compact, Standard, Comfortable |
| Spacing | Global spacing scale |
| Shadows | None, Subtle, Standard, Elevated |
| Motion | Disabled, Reduced, Standard |
| Sidebar | Width, collapsed state, style |
| Tables | Row height, striping, dividers, sticky headers |
| Forms | Label placement, input sizing, field spacing |
| Components | Individual component-level overrides |
| Branding | Logo, favicon, application name |

### Proposed developer-facing API

The following is a target API design, not an existing repository API:

```rust
let theme = AdminTheme::builder()
    .preset(ThemePreset::Zinc)
    .mode(ThemeMode::System)
    .primary("#6366f1")
    .radius(8)
    .density(Density::Compact)
    .font_family("Inter")
    .sidebar_width(240)
    .build();
```

```rust
view! {
    <ThemeProvider theme=theme>
        <App />
    </ThemeProvider>
}
```

### CSS implementation

Instead of hardcoding `bg-zinc-900` throughout the framework, we should use semantic CSS variables.

```css
:root {
    --background: #ffffff;
    --foreground: #09090b;

    --card: #ffffff;
    --card-foreground: #09090b;

    --primary: #4f46e5;
    --primary-foreground: #ffffff;

    --muted: #f4f4f5;
    --muted-foreground: #71717a;

    --border: #e4e4e7;
    --input: #e4e4e7;

    --destructive: #dc2626;
    --ring: #6366f1;

    --radius: 0.5rem;
    --row-height: 36px;
}

.dark {
    --background: #09090b;
    --foreground: #fafafa;

    --card: #18181b;
    --card-foreground: #fafafa;

    --primary: #818cf8;
    --primary-foreground: #09090b;

    --muted: #27272a;
    --muted-foreground: #a1a1aa;

    --border: #27272a;
    --input: #3f3f46;
}
```

Then configure Tailwind to use those tokens.

```rust
view! {
    <div class="bg-background text-foreground border-border">
        <Button class="bg-primary text-primary-foreground">
            "Save"
        </Button>
    </div>
}
```

Changing a theme updates CSS variables rather than rebuilding the component tree.

That's an excellent fit for our performance goals.

## Runtime Theme Configurator

This should also have a dedicated configuration panel.

```text
┌──────────────────────────────────────────────────────────┐
│ Appearance                                     Reset     │
├──────────────────────────────────────────────────────────┤
│                                                          │
│ Color Mode                                               │
│ [ Light ]    [ Dark ]    [ ● System ]                    │
│                                                          │
│ Accent Color                                             │
│ ● Indigo   ● Blue   ● Emerald   ● Rose   ● Custom        │
│                                                          │
│ Border Radius                                            │
│ None ────────────●────────────────────────── Rounded      │
│                                                          │
│ Density                                                  │
│ [Compact]   [● Standard]   [Comfortable]                 │
│                                                          │
│ Typography                                               │
│ Font Family    [ Inter                         ▾ ]       │
│ Font Scale     [ 100%                          ▾ ]       │
│                                                          │
│ Sidebar                                                  │
│ [✓] Collapsible                                          │
│ [✓] Show resource icons                                  │
│ [ ] Floating navigation                                  │
│                                                          │
│                  LIVE PREVIEW                            │
│ ┌─────────────────────────────────────────────────────┐  │
│ │ Customer                         Status             │  │
│ │ Acme Corporation                 [Active]           │  │
│ │ Globex                           [Pending]          │  │
│ └─────────────────────────────────────────────────────┘  │
│                                                          │
│ [Export Theme]    [Import Theme]          [Save Changes] │
└──────────────────────────────────────────────────────────┘
```

**Additional improvement over basic theming:** let developers export the theme as JSON, CSS variables, or generated Rust configuration.

---

# 4. Missing Feature: Runtime Guessers

This is one of the most significant gaps we have overlooked.

Our procedural macro currently operates on an existing Rust struct.

```rust
#[derive(AdminResource)]
pub struct Customer {
    pub id: u64,
    pub name: String,
    pub email: String,
}
```

But what happens if a developer already has a REST API and doesn't want to write any Rust structs?

React-Admin supports that workflow.

We currently do not have evidence of an equivalent implementation.

## Three methods of resource creation

Rust-Admin should support all three:

| Method | Source | Best for |
|---|---|---|
| Runtime inference | API response | Rapid prototyping |
| Schema generation | OpenAPI, JSON Schema, database metadata | Existing applications |
| Compile-time derive | Rust struct | Fully customized production applications |

## Proposed `admin-guesser` crate

```text
admin-guesser/
├── src/
│   ├── lib.rs
│   ├── inference.rs
│   ├── field_type.rs
│   ├── resource_schema.rs
│   ├── list_guesser.rs
│   ├── show_guesser.rs
│   ├── edit_guesser.rs
│   ├── create_guesser.rs
│   ├── openapi.rs
│   └── codegen.rs
```

### Example API response

```json
{
  "id": 42,
  "name": "Acme Corporation",
  "email": "hello@example.com",
  "active": true,
  "revenue": 145000.50,
  "created_at": "2026-05-12T14:30:00Z",
  "website": "https://example.com",
  "tags": ["enterprise", "customer"],
  "company_id": 12
}
```

### Automatic inference

| Field | Inferred type | Display component | Form input |
|---|---|---|---|
| `id` | Identifier candidate | NumberField | Read-only by default |
| `name` | String | TextField | TextInput |
| `email` | Email candidate | EmailField | EmailInput |
| `active` | Boolean | BooleanField | Switch |
| `revenue` | Decimal | NumberField | NumberInput |
| `created_at` | DateTime | DateTimeField | DateTimeInput |
| `website` | URL | UrlField | UrlInput |
| `tags` | String array | ChipList | MultiTagSelectInput |
| `company_id` | Reference candidate | ReferenceField | ReferenceInput |

Inference should inspect multiple records, handle nulls and mixed types, and allow explicit overrides. Required fields, permissions, writable fields, and foreign-key relationships must not be assumed solely from sample data.

### Proposed runtime API

```rust
let customers = Resource::new("customers")
    .list(ListGuesser::new())
    .show(ShowGuesser::new())
    .edit(EditGuesser::new())
    .create(CreateGuesser::new());
```

Where sufficient schema information is unavailable, the create and edit guessers should require developer confirmation before permitting writes.

### Better yet: Convert inferred resources into Rust code

Extend `cargo-admin` with:

```bash
cargo admin infer resource customers \
    --api http://localhost:3000/api \
    --dry-run
```

Or:

```bash
cargo admin infer resource customers \
    --schema ./openapi.json \
    --generate
```

Or:

```bash
cargo admin infer resource customers \
    --sample ./customers.json \
    --generate
```

The developer could then transition from dynamically inferred resources to fully typed, developer-owned Rust resources.

```text
Existing REST API
        │
        ▼
 Schema Inspection
        │
        ▼
 Runtime Guesser
        │
        ├── Immediate Admin Preview
        │
        └── Generate Rust Code
                  │
                  ▼
        #[derive(AdminResource)]
                  │
                  ▼
          Typed Production App
```

This would be a particularly compelling Rust-Admin feature.

---

# 5. Missing Feature: JSON Schema Form Engine

**React-Admin equivalent:** `ra-json-schema-form`

This is distinct from guessers and our existing compile-time form generation.

We need to support forms defined entirely at runtime.

For example:

```json
{
  "type": "object",
  "title": "Customer",
  "required": ["name", "email"],
  "properties": {
    "name": {
      "type": "string",
      "title": "Customer Name",
      "minLength": 3
    },
    "email": {
      "type": "string",
      "format": "email"
    },
    "active": {
      "type": "boolean",
      "default": true
    },
    "status": {
      "type": "string",
      "enum": ["Lead", "Active", "Archived"]
    },
    "addresses": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "city": {
            "type": "string"
          },
          "country": {
            "type": "string"
          }
        }
      }
    }
  }
}
```

This should automatically generate a fully interactive form.

```text
┌─────────────────────────────────────────┐
│ Customer                                │
├─────────────────────────────────────────┤
│                                         │
│ Customer Name *                         │
│ [                                     ] │
│                                         │
│ Email *                                 │
│ [                                     ] │
│                                         │
│ Active                         [ ON  ]  │
│                                         │
│ Status                                  │
│ [ Lead                              ▾ ] │
│                                         │
│ Addresses                               │
│ ┌─────────────────────────────────────┐ │
│ │ City       [                      ] │ │
│ │ Country    [                      ] │ │
│ │                            [Remove] │ │
│ └─────────────────────────────────────┘ │
│                                         │
│ + Add Address                           │
│                                         │
│                    [Cancel] [Save]      │
└─────────────────────────────────────────┘
```

### Required support

- Primitive types.
- Nested objects.
- Arrays and repeatable forms.
- Enums.
- Nullable values.
- Default values.
- Required fields.
- Minimum and maximum values.
- String lengths.
- Regular expression validation.
- Conditional visibility.
- `oneOf`, `anyOf`, `allOf`.
- Schema references.
- Custom renderers.
- UI layout schema.
- Server-side validation integration.

We should declare exactly which JSON Schema draft and features are supported rather than claiming complete compatibility prematurely.

---

# 6. Missing Feature: Advanced Enterprise Data Grid

Our existing virtualizer is an excellent starting point, but the equivalent of `ra-datagrid-ag` requires substantially more functionality.

## Grid capability checklist

| Feature | Audit assessment |
|---|:---:|
| Virtual scrolling | 🟢 |
| Row selection | 🟢 |
| Bulk actions | 🟢 |
| Tree grid foundation | 🟢 |
| Inline editing | 🟡 |
| Column visibility | 🔵 |
| Column reordering | 🔵 |
| Column resizing | 🔴 |
| Pinned left/right columns | 🔴 |
| Pinned top/bottom rows | 🔴 |
| Multi-column sorting | 🔴 |
| Column-level filtering | 🔵 |
| Filter menu | 🔵 |
| Filter presets | 🟡 |
| Grouping by one or multiple fields | 🔴 |
| Group aggregation | 🔴 |
| Pivot tables | 🔴 |
| Row expansion | 🔵 |
| Pagination modes | 🟡 |
| Infinite scrolling | 🔴 |
| Server-side row model | 🔴 |
| Virtualized columns | 🔴 |
| Cell range selection | 🔴 |
| Spreadsheet clipboard operations | 🔴 |
| Fill handle | 🔴 |
| Conditional formatting | 🔴 |
| Column state persistence | 🔵 |
| Master-detail grids | 🔵 |
| Custom context menus | 🔴 |
| Keyboard navigation | 🟡 |
| CSV export | 🟢 |
| JSON export | 🟢 |
| Native XLSX export | 🔴 |
| CSV import | 🔵 |
| Print view | 🔴 |

### Proposed advanced grid configuration

```rust
let grid = GridOptions::builder()
    .virtualize_rows(true)
    .virtualize_columns(true)
    .resizable(true)
    .reorderable(true)
    .multi_sort(true)
    .column_filters(true)
    .grouping(true)
    .aggregation(true)
    .range_selection(true)
    .clipboard(true)
    .row_expansion(true)
    .persist_layout(true)
    .build();
```

## Important performance consideration

Once we add grouping, filtering, and aggregation, we cannot continue cloning entire datasets for each reactive update.

The grid should operate on:

- Stable record identifiers.
- Indexed record storage.
- Visible row indexes.
- Incrementally maintained aggregations.
- Memoized column definitions.
- Virtualized rows and columns.
- Batched reactive updates.
- Server-side filtering for large remote datasets.

Our performance target should remain smooth scrolling at 100,000 records, but we should also benchmark one million records and remote datasets with millions of database rows.

We should not require the browser to download the entire database to achieve this.

---

# 7. Missing Feature: Navigation Engine

**React-Admin equivalent:** `ra-navigation`

Our `AppShell` and `CommandPalette` provide a foundation, but we need a configurable navigation model.

## Navigation layouts

### A. Standard sidebar

```text
┌────────────────┬──────────────────────────────┐
│ Dashboard      │ Customers                    │
│ Customers      │                              │
│ Products       │                              │
│ Orders         │                              │
│ Settings       │                              │
└────────────────┴──────────────────────────────┘
```

### B. Grouped sidebar

```text
Dashboard

SALES
  Customers
  Orders
  Invoices

INVENTORY
  Products
  Categories
  Warehouses

ADMINISTRATION
  Users
  Roles
  Settings
```

### C. Accordion sidebar

```text
Dashboard

▼ Sales
    Customers
    Orders
    Invoices

▶ Inventory

▶ Administration
```

### D. Additional layouts

- Icon-only sidebar.
- Collapsible sidebar.
- Floating sidebar.
- Top navigation.
- Nested tree navigation.
- Multi-level navigation.
- Mobile navigation drawer.
- Full-screen content layout.
- Custom developer-owned layouts.

## Smart breadcrumbs

```text
Dashboard / Sales / Customers / Acme Corporation / Orders / #1042
```

Breadcrumbs should be generated from route metadata, resource relationships, and record display names.

## Permission-aware navigation

All navigation mechanisms must use the same access-control model:

- Sidebar.
- Command palette.
- Breadcrumbs.
- Context menus.
- Direct URLs.
- Dashboard shortcuts.
- Global search.

Hiding a menu item is not sufficient authorization; the backend must independently enforce access.

---

# 8. Missing Feature: Global Federated Search

**React-Admin equivalent:** `ra-search`

Our current command palette and Smart Query DSL do not establish cross-resource record search.

These are three separate capabilities:

| Capability | Purpose |
|---|---|
| Command palette | Execute application commands and navigate between pages |
| Resource search | Search records inside the current collection |
| Global search | Search records across multiple resources |

We should combine these into one user experience while keeping the underlying controllers independent.

```text
┌───────────────────────────────────────────────────────┐
│ ⌕  acme                                         ESC   │
├───────────────────────────────────────────────────────┤
│                                                       │
│ CUSTOMERS                                         2   │
│   Acme Corporation                        Customer    │
│   Acme Europe                             Customer    │
│                                                       │
│ ORDERS                                            3   │
│   #1042 — Acme Corporation                 $12,450    │
│   #1058 — Acme Europe                       $4,200    │
│   #1061 — Acme Corporation                  $2,850    │
│                                                       │
│ INVOICES                                          1   │
│   INV-2026-001 — Acme Corporation            Unpaid   │
│                                                       │
│ ACTIONS                                               │
│   Create Customer named "acme"                        │
│                                                       │
├───────────────────────────────────────────────────────┤
│ ↑↓ Navigate        ↵ Open       Ctrl+↵ Open New Tab   │
└───────────────────────────────────────────────────────┘
```

## Search provider adapters

| Provider | Implementation |
|---|---|
| In-memory | Rust indexes for local datasets |
| PostgreSQL | Full-text search |
| SQLite | FTS5 |
| MongoDB | Text search or Atlas Search |
| Meilisearch | HTTP adapter |
| Elasticsearch | HTTP adapter |
| OpenSearch | HTTP adapter |
| Algolia | API adapter |
| Typesense | API adapter |
| Custom | Developer-provided `SearchProvider` |

Search results must respect resource, record, and field permissions before reaching the browser.

---

# 9. Missing Feature: Rich Content & Markdown Editors

**React-Admin equivalent:** `ra-markdown` and rich text input packages.

Our existing `<Textarea />` is insufficient for these use cases.

We should provide a dedicated optional `admin-editor` crate.

### Required components

| Component | Purpose |
|---|---|
| `MarkdownInput` | Markdown editing with toolbar |
| `MarkdownField` | Rendered Markdown |
| `MarkdownPreview` | Live preview |
| `RichTextInput` | WYSIWYG editing |
| `RichTextField` | Sanitized HTML display |
| `CodeInput` | Source-code editing |
| `JsonInput` | Structured JSON editing |
| `JsonField` | Collapsible JSON viewer |
| `ColorInput` | Color selection |
| `SlugInput` | Automatically generated slugs |
| `TagsInput` | Multi-value tag editing |

### Markdown editor

```text
┌─────────────────────────────────────────────────────────┐
│ B  I  S  H1  H2  Quote  Link  Image  Code  List        │
├───────────────────────────┬─────────────────────────────┤
│                           │                             │
│ ## Product Description    │ Product Description         │
│                           │                             │
│ This is **important**.    │ This is important.          │
│                           │                             │
│ - Feature one             │ • Feature one               │
│ - Feature two             │ • Feature two               │
│                           │                             │
├───────────────────────────┴─────────────────────────────┤
│ Markdown      126 characters           Live Preview ON  │
└─────────────────────────────────────────────────────────┘
```

We can use Rust Markdown parsing libraries such as `pulldown-cmark`, with appropriate HTML sanitization and safe URL handling.

These editors should be optional so applications that do not use them do not pay the bundle-size cost.

---

# 10. Missing Feature: Genuine AI Integration

**React-Admin equivalent:** `ra-ai`

We should replace our previously proposed local text formatter with a proper provider architecture.

```text
                     admin-ai
                        │
                 AiProvider Trait
                        │
       ┌────────────────┼────────────────┐
       ▼                ▼                ▼
   Cloud API        Local Model      Custom Model
       │                │                │
       ▼                ▼                ▼
  OpenAI             Ollama          Private API
  Anthropic          LocalAI         Enterprise LLM
  Gemini             llama.cpp       Self-hosted
```

## AI capabilities

| Feature | Description |
|---|---|
| Predictive input | Inline ghost-text suggestions |
| Improve text | Improve clarity and grammar |
| Summarize | Generate a shorter version |
| Expand | Expand brief notes |
| Translate | Translate into selected locales |
| Change tone | Professional, friendly, concise |
| Generate description | Generate content from selected fields |
| Extract structured data | Convert unstructured text into form values |
| Suggest tags | Generate relevant tags |
| Categorize | Suggest a category or classification |
| Explain changes | Summarize revision differences |
| Natural language filters | Convert natural language into reviewable structured filters |

### AI configuration panel

```text
Settings / AI Providers

Provider             [ OpenAI                  ▾ ]
Model                [ Configured model        ▾ ]
Credential           [ Server-managed             ]
Request timeout      [ 30 seconds                 ]
Maximum output       [ 1,024 tokens               ]

[✓] Enable predictive text
[✓] Enable text improvement
[✓] Enable translations
[ ] Enable automatic data extraction
[✓] Require user approval before applying changes
[✓] Exclude sensitive fields

                             [ Test ] [ Save ]
```

API keys must remain on the server. AI functionality should be disabled by default and explicitly enabled for authorized resources and fields.

---

# 11. Missing Feature: Complete Relationship Management

**React-Admin equivalent:** `ra-relationships`

Our `DataLoader` and `reference_field` are only the beginning.

| Relationship | Read | Write |
|---|---|---|
| One-to-one | `ReferenceOneField` | `ReferenceOneInput` |
| Many-to-one | `ReferenceField` | `ReferenceInput` |
| One-to-many | `ReferenceManyField` | `ReferenceManyInput` |
| Many-to-many | `ReferenceManyToManyField` | `ReferenceManyToManyInput` |
| Array of foreign keys | `ReferenceArrayField` | `ReferenceArrayInput` |
| Embedded objects | `ObjectField` | `ObjectInput` |
| Embedded arrays | `ArrayField` | `ArrayInput` |
| Hierarchical | `TreeField` | `TreeInput` |
| Polymorphic | `PolymorphicReferenceField` | `PolymorphicReferenceInput` |

### Example: Editing an order

```text
Edit Order #1042

Customer
[ Acme Corporation                         ▾ ]

Order Items
┌───────────────────┬──────────┬──────────┬──────────┐
│ Product           │ Quantity │ Price    │ Total    │
├───────────────────┼──────────┼──────────┼──────────┤
│ Laptop        ▾   │ 2        │ 1,200.00 │ 2,400.00 │
│ Keyboard      ▾   │ 5        │    75.00 │   375.00 │
└───────────────────┴──────────┴──────────┴──────────┘
+ Add Order Item

Tags
[ Enterprise × ] [ Priority × ] [ + Add ]

Assigned Users
[ Sarah Chen × ] [ David Smith × ]

                              Subtotal: $2,775.00

                              [ Cancel ] [ Save ]
```

This involves much more than displaying foreign-key labels:

- Relation-aware queries.
- Server-side filtering before pagination.
- Batched reference loading.
- Asynchronous autocomplete.
- Nested validation.
- Join-table synchronization.
- Transactional parent-child saves where supported.
- Error recovery.
- Independent relation permissions.

This should become a major development milestone.

---

# 12. Missing Feature: A Unified Rust-Admin Framework API

**This is probably the most important architectural addition.**

Currently, your workspace exposes approximately twelve separate crates that developers must understand and assemble.

We need a single entry point comparable to:

```javascript
import {
    Admin,
    Resource,
    List,
    Edit,
    Create,
    Show
} from 'react-admin';
```

## Proposed facade crate

```text
crates/rust-admin/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── prelude.rs
    ├── admin.rs
    ├── resource.rs
    ├── registry.rs
    ├── routing.rs
    ├── providers.rs
    └── builder.rs
```

### Target developer experience

```rust
use rust_admin::prelude::*;
```

That should be sufficient for most applications.

### Minimal application

The following illustrates the proposed API:

```rust
use rust_admin::prelude::*;

#[component]
pub fn App() -> impl IntoView {
    let admin = Admin::builder()
        .data_provider(
            RestDataProvider::new("http://localhost:3000/api")
        )
        .resource(Resource::of::<Customer>())
        .resource(Resource::of::<Product>())
        .resource(Resource::of::<Order>())
        .build();

    view! {
        <AdminApp admin=admin />
    }
}
```

### Advanced application

```rust
use rust_admin::prelude::*;

#[component]
pub fn App() -> impl IntoView {
    let admin = Admin::builder()
        .title("Acme CRM")
        .data_provider(rest_provider())
        .auth_provider(auth_provider())
        .i18n_provider(i18n_provider())
        .search_provider(search_provider())
        .theme(application_theme())
        .layout(AppLayout::Sidebar)
        .dashboard(DashboardOverview)
        .resource(
            Resource::of::<Customer>()
                .list(CustomerList)
                .show(CustomerShow)
                .edit(CustomerEdit)
                .create(CustomerCreate)
                .icon("Users")
        )
        .resource(
            Resource::of::<Order>()
                .enable_bulk_actions()
                .enable_inline_editing()
                .enable_history()
        )
        .page("/reports", ReportsPage)
        .page("/settings", SettingsPage)
        .build();

    view! {
        <AdminApp admin=admin />
    }
}
```

The root framework should automatically provide:

- Data provider context.
- Authentication context.
- Authorization context.
- Internationalization context.
- Theme context.
- Query cache.
- Resource registry.
- CRUD routing.
- Custom routing.
- Sidebar navigation.
- Breadcrumbs.
- Notifications.
- Command palette.
- Keyboard shortcuts.
- Error boundaries.
- Loading states.
- Mutation configuration.
- User preferences.

Developers must be able to override any of these independently.

---

# 13. Proposed Complete Workspace Architecture

With all the requirements gathered throughout our discussion, I would evolve the workspace toward the following structure.

Existing crates should be extended where practical, rather than creating unnecessary new crates immediately.

```text
rust-admin/
│
├── crates/
│   │
│   ├── rust-admin/              NEW — Unified public facade
│   │
│   ├── admin-core/              Existing — Shared contracts
│   ├── admin-macros/            Existing — Resource generation
│   ├── admin-query/             Existing — Query/cache engine
│   ├── admin-forms/             Existing — Reactive forms
│   ├── admin-leptos/            Existing — Headless controllers
│   │
│   ├── admin-ui/                Existing — UI primitives
│   ├── admin-grid/              Existing — Advanced data grid
│   ├── admin-dashboard/         Existing — Charts and analytics
│   │
│   ├── admin-theme/             NEW — Design tokens and themes
│   ├── admin-config/            NEW — Settings and preferences
│   ├── admin-navigation/        NEW — Routes, menus, breadcrumbs
│   ├── admin-i18n/              NEW — Internationalization
│   ├── admin-schema/            NEW — Runtime schema forms
│   ├── admin-guesser/           NEW — Resource inference
│   ├── admin-relationships/     NEW — Relational management
│   ├── admin-editor/            NEW — Markdown and rich content
│   ├── admin-calendar/          NEW — Calendar and scheduling
│   ├── admin-search/            NEW — Global federated search
│   ├── admin-ai/                NEW — AI provider integration
│   ├── admin-tour/              NEW — Guided onboarding
│   │
│   ├── admin-rest/              Existing — REST data provider
│   ├── admin-graphql/           NEW — GraphQL data provider
│   ├── admin-axum/              Existing — Backend framework
│   ├── admin-sqlx/              Existing — SQL functionality
│   ├── admin-db/                NEW — Storage abstraction
│   ├── admin-mongodb/           NEW — MongoDB adapter
│   ├── admin-firestore/         NEW — Firestore adapter
│   │
│   └── admin-cli/               Existing — Project scaffolding
│
├── examples/
│   ├── minimal/
│   ├── headless/
│   ├── dynamic-admin/
│   ├── crm-shared/
│   ├── crm-server/
│   ├── crm-demo/
│   ├── ecommerce/
│   └── enterprise/
│
├── benchmarks/
├── docs/
├── scripts/
└── tests/
```

## Optional Cargo features

We should not force developers to download and compile everything.

A minimal application should be able to use:

```toml
[dependencies]
rust-admin = {
    version = "0.1",
    default-features = false,
    features = ["rest", "grid", "forms"]
}
```

A more advanced application could use:

```toml
[dependencies]
rust-admin = {
    version = "0.1",
    features = [
        "grid",
        "forms",
        "calendar",
        "relationships",
        "markdown",
        "realtime",
        "search",
        "i18n",
        "audit",
        "rbac",
        "ai",
    ]
}
```

Or a convenience bundle:

```toml
[dependencies]
rust-admin = { version = "0.1", features = ["enterprise"] }
```

These are proposed Cargo configurations. Database drivers must remain isolated in native server dependencies and must not be pulled into the WASM application.

**Performance principle:** applications should only pay for the features they use.

---

# 14. Features We Can Add Beyond React-Admin

Now that we have a much better understanding of React-Admin, I would also establish a separate list of differentiators.

These should not be confused with parity requirements.

| Feature | Value |
|---|---|
| Full-stack Rust backend | Generate frontend and backend contracts from shared models |
| Database connection manager | Configure supported database connections without writing application code |
| Visual resource builder | Create resources through a graphical interface |
| Database introspection | Generate resources from existing database schemas |
| Schema-to-Rust generation | Generate developer-owned typed models |
| Runtime-to-compiled conversion | Turn dynamically inferred applications into typed applications |
| Visual form designer | Drag-and-drop form layout configuration |
| Visual dashboard builder | Arrange configurable KPI and chart widgets |
| Visual permission matrix | Configure roles and resource permissions |
| Universal command palette | Search records, execute commands, and navigate |
| Native Kanban boards | Switch resource presentations without external libraries |
| Data import wizard | Map columns, validate data, preview errors and import |
| Configuration export | Export application settings as JSON, TOML, or Rust |
| Developer inspector | Inspect resource metadata, query state and component configuration |
| Query performance profiler | Measure cache hit rate, request timing, rendering and serialization |
| Offline-first mode | IndexedDB-backed cache with controlled synchronization |
| Workflow automation | Trigger actions following data events |
| Webhooks | Event-driven integration with external systems |
| Multi-tenancy | Isolated organizations, permissions and datasets |
| Schema migration assistant | Review and apply database schema changes |
| Feature flags | Enable capabilities per user, role, organization or deployment |
| White labeling | Custom branding and workspace-specific themes |
| Plugin system | Add third-party components and providers through stable contracts |
| Multiple data sources | Use different providers for different resources within the same application |

These are the capabilities that could position Rust-Admin somewhere between **React-Admin, Filament, Directus, and Retool**, while retaining the developer ownership and speed that inspired this project.

---

# 15. Recommended Implementation Roadmap

I would avoid asking a coding agent to implement everything simultaneously. At this point, the framework is large enough that we need independently verifiable milestones.

| Phase | Deliverable | Priority |
|---|---|---|
| 0 | Updated repository audit, implementation inventory and integration test baseline | Critical |
| 1 | Unified facade, resource registry, CRUD routing and complete headless controllers | Critical |
| 2 | Loading, skeleton, empty, error, offline, access-denied and confirmation states | Critical |
| 3 | Real authentication, server-enforced authorization, first-run configurator | Critical |
| 4 | Database abstraction, PostgreSQL, SQLite and actual connection management | Critical |
| 5 | Theme engine, appearance configurator and resource inspector | High |
| 6 | Runtime guessers, OpenAPI import and JSON Schema forms | High |
| 7 | Relationships, nested arrays and complete input catalog | High |
| 8 | Advanced enterprise grid capabilities | High |
| 9 | Audit persistence, revisions, soft delete, locking and conflict resolution | High |
| 10 | MongoDB, Firestore, GraphQL and additional adapters | High |
| 11 | Global search, navigation, breadcrumbs and internationalization | High |
| 12 | Calendar, Markdown, rich text, guided tours and AI integration | Medium |
| 13 | Visual builders, dashboards, workflows and plugin architecture | Expansion |
| 14 | Performance benchmarking, accessibility, documentation and release validation | Continuous |

---

# 16. Master Prompt for Your Local Coding Agent — Establish the Source of Truth

Before adding another large set of components, I recommend running the following prompt against your current Git repository.

This will give us a significantly more accurate picture than the original `collect_audit.sh`, which primarily gathered file names and public symbols.

````markdown
# Rust-Admin — Comprehensive Framework and Enterprise Parity Audit

You are a Principal Rust Engineer, Software Architect, QA Engineer,
and Developer Experience specialist.

You are working inside an existing Rust-Admin Git repository.

The project is intended to be a modern, high-performance alternative
to React-Admin Community and Enterprise Edition, built using Rust,
Leptos, WebAssembly, Axum, Tailwind CSS, and developer-owned UI components.

Your task is to establish an accurate, evidence-based inventory of
the current implementation.

IMPORTANT:
- Do not implement new product features during this audit.
- Do not delete, overwrite, or revert existing developer changes.
- Do not assume a feature exists because a file, type, component,
  documentation page, or Cargo dependency exists.
- Do not count mock implementations as production integrations.
- Do not claim performance results unless measured.
- Never include credentials, private connection strings, tokens,
  environment variable values, or customer data in reports.

## 1. Inspect the entire repository

Inspect:

- Root Cargo.toml and Cargo.lock
- rust-toolchain.toml
- All workspace crates
- All crate manifests
- All Rust source modules
- Procedural macro expansion logic
- Frontend application entry points
- Backend application entry points
- REST and database implementations
- Documentation
- Unit tests
- Integration tests
- Browser tests
- Benchmark suites
- CI configuration
- Build and verification scripts

Record the current Git commit hash and working-tree status.

Exclude generated artifacts, target directories, node_modules,
dist directories, and secrets from the report.

## 2. Establish the React-Admin reference baseline

Where internet access is available, consult the official documentation:

- https://marmelab.com/react-admin/
- https://marmelab.com/ra-enterprise/
- https://github.com/marmelab/react-admin

Record the React-Admin version or documentation date used.

Do not assume that every historical component name is current.

Distinguish:

1. React-Admin Community features
2. React-Admin Enterprise features
3. Third-party ecosystem features
4. Rust-Admin-specific differentiators

If external documentation cannot be accessed, state that explicitly.

## 3. Use strict implementation classifications

Every feature must receive exactly one status:

- VERIFIED: Implemented, integrated, and tested.
- IMPLEMENTED_UNVERIFIED: Source implementation exists, but meaningful
  execution tests are unavailable.
- PARTIAL: Some required behavior exists.
- UI_ONLY: Presentation exists without functional integration.
- BACKEND_ONLY: Backend functionality exists without usable frontend.
- MOCK: Simulated or hardcoded behavior.
- DISCONNECTED: Implementation exists but is not connected to the app.
- MISSING: No implementation found.
- UNKNOWN: Available evidence is insufficient.
- NOT_APPLICABLE: Intentionally outside project scope.

For every classification provide:

- Feature ID
- Feature name
- Reference framework or package
- Status
- Source file paths
- Relevant symbols
- Integration entry point
- Existing tests
- Missing functionality
- Recommended implementation
- Dependencies
- Acceptance criteria
- Priority

## 4. Audit the framework architecture

Inspect and verify the following public extension points:

- Root Admin component or builder
- Unified facade crate
- Resource registration
- Typed resource definitions
- Runtime resource registration
- Automatic CRUD routing
- Custom routes
- Nested routes
- Route parameters
- URL synchronization
- Deep linking
- Layout overrides
- Sidebar overrides
- Header overrides
- Notification overrides
- Resource context
- Record context
- Data provider context
- Authentication context
- Internationalization context
- Query client context
- Theme context
- Developer-owned UI component customization

Verify that a developer can build a custom administration application
without modifying any framework crate.

## 5. Audit every CRUD controller

Verify the complete implementation of:

- List controller
- Show controller
- Create controller
- Edit controller
- Delete controller
- Delete-many controller
- Update-many controller
- Selection controller
- Refresh controller
- Redirect controller
- Notification controller
- Login controller
- Logout controller
- Permission controller

Check whether each controller can be used independently of the bundled UI.

Verify all relevant states:

- Initial loading
- Background fetching
- Cached data
- Stale data
- Successful response
- Empty response
- Filtered empty response
- Missing record
- Unauthorized
- Forbidden
- Offline
- Network error
- Validation failure
- Conflict
- Mutation pending
- Mutation success
- Mutation rollback
- Retry
- Request cancellation

## 6. Audit DataProvider compatibility

Check support for:

- get_list
- get_one
- get_many
- get_many_reference
- create
- update
- update_many
- delete
- delete_many
- Custom RPC actions
- Lifecycle callbacks
- Multiple providers
- Query metadata
- Request cancellation
- Partial pagination
- Embedded records
- Reference batching
- File and multipart uploads

Verify that filtering, sorting, reference filtering, and authorization
are applied before pagination where appropriate.

Do not treat a client-side filter applied after fetching one page
as a correct get_many_reference implementation.

## 7. Audit all CRUD page configuration

Verify:

- Permanent filters
- Filter default values
- User filters
- Displayed filters
- Initial sorting
- Configurable page size
- Custom pagination
- Custom exporters
- Custom loading views
- Offline rendering
- Query options
- Persistent store keys
- Resource overrides
- Configurable redirects
- Success callbacks
- Error callbacks

Verify distinct mutation modes:

- Pessimistic
- Optimistic
- Undoable with delayed dispatch
- Compensating undo after commit, if supported

Do not classify compensating undo as identical to request cancellation.

## 8. Audit enterprise modules

Compare the implementation against:

- ra-ai
- ra-audit-log
- ra-calendar
- ra-datagrid-ag
- ra-editable-datagrid
- ra-form-layout
- ra-json-schema-form
- ra-markdown
- ra-navigation
- ra-rbac
- ra-realtime
- ra-relationships
- ra-search
- ra-tour
- ra-tree
- ra-soft-delete
- ra-enterprise

Also inspect record revision history, saved preferences,
configurable components, internationalization, and onboarding.

Break every enterprise module into independently testable features.

## 9. Audit the advanced data grid

Verify:

- Virtualized rows
- Virtualized columns
- Sticky headers
- Column resizing
- Column reordering
- Column visibility
- Pinned columns
- Pinned rows
- Sorting
- Multi-column sorting
- Filtering
- Column filters
- Facets
- Row selection
- Range selection
- Bulk actions
- Inline editing
- Inline row creation
- Cell validation
- Expandable rows
- Master-detail views
- Grouping
- Aggregation
- Pivoting
- Clipboard support
- Keyboard navigation
- Conditional formatting
- Custom cell rendering
- Row styling
- Column styling
- Persistent layout preferences
- Server-side row model
- Infinite scrolling
- CSV export
- JSON export
- Native XLSX export
- CSV import
- JSON import

Explicitly distinguish CSV with an Excel-compatible BOM from
an actual XLSX workbook.

Distinguish Blob downloads of fully buffered data from genuine
incremental streaming.

## 10. Audit form layouts and inputs

Inspect the complete input catalog, including:

- Text
- Password
- Number
- Boolean
- Nullable boolean
- Date
- Time
- DateTime
- Range
- Rich text
- Markdown
- Code
- JSON
- Color
- Image
- File
- Select
- Autocomplete
- Radio groups
- Checkbox groups
- Multi-select
- Tag arrays
- Dual-list transfer
- Tree selection
- Foreign key references
- Reference arrays
- ReferenceMany
- Many-to-many relationships
- Embedded objects
- Nested object arrays
- Repeatable subforms
- Table form iterators
- Translatable inputs
- Predictive AI inputs

Verify:

- Default values
- Initial values
- Field validation
- Global validation
- Asynchronous validation
- Cross-field validation
- Conditional field visibility
- Dependent choices
- Field parsing
- Field formatting
- Disabled fields
- Read-only fields
- Helper text
- Dirty tracking
- Touched tracking
- Auto-save
- Draft recovery
- Unsaved changes confirmation
- Custom toolbars
- Custom save callbacks

## 11. Audit theming and configuration

Verify actual support for:

- Light, dark, and system mode
- Semantic design tokens
- CSS variables
- Theme provider
- Global theme configuration
- Runtime theme editor
- Typography
- Color palettes
- Density
- Border radius
- Accessibility preferences
- Custom component styles
- Per-resource configuration
- Column inspector
- Form inspector
- Layout inspector
- Theme import and export
- Persistent preferences
- Workspace defaults
- Per-user preferences

## 12. Audit resource inference and schema support

Verify:

- List guesser
- Show guesser
- Edit guesser
- Create guesser
- API response inference
- OpenAPI import
- JSON Schema interpretation
- Dynamic form generation
- Schema-derived validation
- Database introspection
- Generated Rust models
- CLI resource scaffolding
- Project bootstrapping

Do not classify an existing Rust derive macro as runtime API inference.

## 13. Audit authentication and production readiness

Inspect:

- Authentication provider abstraction
- Session persistence
- Login and logout
- Session expiration
- Role management
- Permission management
- Resource-level authorization
- Field-level authorization
- Record-level authorization
- Backend authorization
- Audit storage
- Access-controlled exports
- Access-controlled search
- Access-controlled realtime subscriptions

Verify that production authorization is derived from a trusted
server-side identity rather than a client-selected role header.

Confirm that hidden or restricted data is not transmitted to
unauthorized browsers.

## 14. Audit database and initial setup functionality

Verify:

- First-run detection
- One-time secure administrator bootstrap
- Persistent administrator creation
- Password hashing or external identity authentication
- Initial roles and permissions
- Database selection
- Real connection tests
- Actual connection pooling
- Connection switching
- Database migrations
- Data persistence across application restarts
- Optional sample data
- Empty workspace initialization

Check each adapter independently:

- In-memory
- PostgreSQL
- SQLite
- MySQL / MariaDB
- MongoDB
- Firestore
- Supabase / PostgREST
- REST
- GraphQL

A URI syntax check is not a connection test.

A query translator is not a working database adapter.

An active-profile flag is not a functioning storage backend switch.

Hardcoded row counts and latency metrics must be classified as MOCK.

Database credentials must remain server-side.

## 15. Audit UI lifecycle components

Verify:

- Application boot screen
- Initial setup wizard
- Skeleton
- Grid skeleton
- Form skeleton
- Dashboard skeleton
- Spinner
- Top progress bar
- Empty resource
- Initial create CTA
- Drop zone
- Filtered empty state
- No search results
- Not found
- Unauthorized
- Access denied
- Session expired
- Offline
- Network failure
- Server failure
- Retry
- Conflict resolution
- Destructive action confirmation
- Unsaved changes confirmation
- Disabled actions
- Mutation progress
- Success notification
- Rollback notification

Confirm these are connected to real application states and not
merely available as standalone components.

## 16. Execute verification

Inspect the existing verification scripts before running them.

Where supported by the environment, run:

```bash
cargo metadata --locked --no-deps --format-version 1

cargo fmt --all -- --check

cargo check --locked --workspace

cargo test --locked --workspace

cargo clippy --locked --workspace --all-targets

cargo check --locked -p crm-demo \
    --target wasm32-unknown-unknown
```

Build the frontend using the repository's actual Tailwind and Trunk
build process.

Run existing integration tests and browser tests.

Record failures accurately.

Do not alter application code simply to make verification pass.
Do not suppress warnings.

## 17. Performance audit

Identify existing benchmarks and measure where feasible:

- WASM bundle size
- Compressed WASM bundle size
- JavaScript glue size
- CSS size
- Initial application load
- Time to interactive
- 100,000-row grid scrolling
- Frame-time percentiles
- Peak memory usage
- Selection of 5,000 records
- CSV serialization
- JSON serialization
- Filtering
- Sorting
- Batch mutation latency
- Rollback latency
- Cache hit rate

Record the machine, operating system, browser, compiler version,
build profile, dataset, and measurement method.

Report unavailable measurements as NOT MEASURED.

Do not invent performance numbers or compare against another
framework without an equivalent benchmark.

## 18. Deliverables

Create the following audit reports:

audit/
├── EXECUTIVE_SUMMARY.md
├── WORKSPACE_ARCHITECTURE.md
├── FEATURE_MATRIX.md
├── FEATURE_MATRIX.json
├── COMMUNITY_PARITY.md
├── ENTERPRISE_PARITY.md
├── CRUD_CONTROLLERS.md
├── GRID_CAPABILITIES.md
├── FORM_INPUTS.md
├── THEMING_AND_CONFIGURATION.md
├── DATABASE_CONNECTORS.md
├── SECURITY_AND_AUTH.md
├── UX_LIFECYCLE.md
├── PERFORMANCE.md
├── IMPLEMENTATION_GAPS.md
├── TECHNICAL_DEBT.md
├── ROADMAP.md
└── VERIFICATION_RESULTS.md

The executive summary must contain:

1. Current implementation state.
2. Number of verified features.
3. Number of partially implemented features.
4. Number of mock implementations.
5. Number of disconnected implementations.
6. Number of missing features.
7. Number of unverified features.
8. Critical production blockers.
9. Recommended implementation order.
10. The ten highest-value improvements.

Calculate any coverage percentages from the same documented list
of individually testable requirements. Publish the denominator.

Do not claim full feature parity unless all required behaviors
are independently verified.

Conclude with a concise summary suitable for pasting into a
separate AI architecture-review conversation.
````

---

## 17. My Recommendation

Before we implement additional enterprise features, I would establish these **five non-negotiable product principles**:

1. **Developer simplicity:** A functional administration application should be possible with a small Rust configuration and a single import.
2. **Headless by design:** Every bundled component should be replaceable without losing the underlying business logic.
3. **Developer-owned UI:** Every interface should be customizable using the same philosophy as shadcn/ui.
4. **Real functionality:** No simulated database connections, fake AI, hardcoded telemetry, or UI-only enterprise capabilities presented as complete.
5. **Lightning fast:** Performance must be continuously measured, with regressions detected automatically.

The objective should no longer be simply to reproduce React-Admin's features.

**It should be to build a Rust-native administration framework with React-Admin's extensibility, shadcn/ui's ownership model, Filament's full-stack convenience, Directus's configurability, and Linear's responsiveness.**