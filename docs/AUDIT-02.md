Here is the execution package for **Phase 0**. 

Run this audit first so we have an irrefutable, ground-truth inventory across the entire workspace before writing new code.

---

### Step 1: Initialize the Audit Workspace

Run this bash snippet in the root of your `rust-admin` repository. It creates the `audit/` directory, captures your exact Git commit, compiler toolchain, and system architecture, and runs all verification checks to capture the baseline compiler output:

```bash
mkdir -p audit scripts

cat << 'EOF' > scripts/prep_phase0_audit.sh
#!/usr/bin/env bash
set -euo pipefail

echo "=== Gathering Rust-Admin Baseline Environment ==="
mkdir -p audit

{
  echo "# Baseline Verification Environment"
  echo "- Date (UTC): $(date -u +"%Y-%m-%d %H:%M:%SZ")"
  echo "- Git Commit: $(git rev-parse HEAD 2>/dev/null || echo 'Not a git repo')"
  echo "- Git Status Clean: $(git status --porcelain | wc -l | tr -d ' ')"
  echo "- OS / Arch: $(uname -s) $(uname -r) $(uname -m)"
  echo "- Rustc Version: $(rustc --version 2>/dev/null || echo 'rustc not found')"
  echo "- Cargo Version: $(cargo --version 2>/dev/null || echo 'cargo not found')"
} > audit/ENVIRONMENT.md

echo "Environment recorded in audit/ENVIRONMENT.md"

echo "=== Running Workspace Formatter Check ==="
cargo fmt --all -- --check > audit/cargo_fmt.log 2>&1 || true

echo "=== Running Workspace Check ==="
cargo check --workspace --all-targets > audit/cargo_check.log 2>&1 || true

echo "=== Running Workspace Clippy ==="
cargo clippy --workspace --all-targets -- -D warnings > audit/cargo_clippy.log 2>&1 || true

echo "=== Running Workspace Tests ==="
cargo test --workspace > audit/cargo_test.log 2>&1 || true

echo "=== Checking WASM Target for crm-demo ==="
cargo check -p crm-demo --target wasm32-unknown-unknown > audit/cargo_wasm_check.log 2>&1 || true

echo "Baseline logs generated in ./audit/"
EOF

chmod +x scripts/prep_phase0_audit.sh
./scripts/prep_phase0_audit.sh
```

---

### Step 2: Feed This Prompt to Your Coding Agent

Feed the prompt below directly to your coding agent (Claude Code, Cursor, Windsurf, Aider, etc.). 

It instructs the agent to systematically inspect the codebase, examine the generated logs, apply our strict status taxonomy, enforce the **shadcn/ui default** and **100% free enterprise** constraints, and output all 14 audit reports into `audit/`.

---

```markdown
# TASK: Rust-Admin Phase-0 Framework & Enterprise Parity Audit

## 1. Persona and Mandate
Act as a Principal Rust Systems Architect, Lead WebAssembly Engineer, and Enterprise QA Specialist.
Your task is to conduct an exhaustive, rigorous, and completely honest code-level audit of the entire `rust-admin` workspace.

You must establish the GROUND TRUTH of what is implemented, what is partial, what is a mock or UI placeholder, and what is missing.

### Core Architectural Decisions to Enforce:
1. **Design System**: The **shadcn/ui aesthetic** (Tailwind CSS variables, high information density, dark/light modes, ⌘K command palette, developer-owned markup) is the **permanent default**. Material UI is strictly an optional cosmetic CSS token preset (`ThemePreset::Material`) for legacy migrations, NEVER a mandatory runtime or JS dependency.
2. **Open Source & Free**: All **16 Enterprise-grade packages** (RBAC, Audit Logs, Advanced Grid, Realtime SSE & locks, Calendar, Multi-DB, Global Search, Tree, AI copilot, etc.) are **100% free and open-source (MIT/Apache-2.0)** within the repository. There are NO paywalls, license keys, or seat limits.

---

## 2. Strict Status Taxonomy
Every feature evaluated must be assigned exactly ONE of these statuses:
- **`VERIFIED`**: Fully implemented with production logic, wired end-to-end (WASM frontend through backend/provider), verified by automated tests or live run.
- **`IMPLEMENTED_UNVERIFIED`**: Code is fully written and compiles, but lacks end-to-end tests or runtime verification.
- **`PARTIAL`**: Core logic or contract exists, but key options, edge cases, or props are missing.
- **`UI_ONLY`**: The frontend UI / Leptos component exists, but it binds to static data, mocks, or lacks backend persistence/mutation.
- **`BACKEND_ONLY`**: Backend or core data structures exist (e.g. in Axum, SQLx, or core DSL), but no WASM UI components consume them.
- **`MOCK`**: Returns hardcoded, fake, or synthetic data (e.g. random latency, static in-memory lists pretending to be external databases).
- **`DISCONNECTED`**: Both frontend and backend exist in the repo, but they are not hooked together (e.g. `admin-sqlx` builds SQL strings but `admin-axum` only reads from `Arc<RwLock<Vec<T>>>`).
- **`MISSING`**: No code, contract, or implementation exists yet.
- **`NOT_APPLICABLE`**: A React-Admin feature that does not apply to Rust/WASM (must explain why).

> **CRITICAL RULE**: Do not mark any feature as `VERIFIED` or complete unless you have inspected the exact source file and confirmed real logic is wired. If a feature only exists as a design proposal in documentation or comments, it is `MISSING`.

---

## 3. Scope of Inspection

### A. Workspace Crates & Architecture
Inspect `Cargo.toml` and every crate under `crates/` and `examples/`:
1. `admin-core`: Auth, DataProvider trait, RBAC, history, locks, query DSL, realtime, resource, tree, types.
2. `admin-forms`: Form state, validation, field wrappers.
3. `admin-macros`: `#[derive(AdminResource)]` procedural macro.
4. `admin-query`: Cache, dataloader, reactive SWR.
5. `admin-ui`: All components (AppShell, Button, Input, Select, Sheet, CommandPalette, Kanban, SavedViews, Toast, etc.).
6. `admin-grid`: Virtualized grid, selection, tree grid, column sorting.
7. `admin-leptos`: Auth context, keyboard shortcuts, realtime SSE hook, resource page, undo stack, list controller.
8. `admin-rest`: REST DataProvider implementation.
9. `admin-axum`: Axum CRUD router, live hub, collection storage.
10. `admin-sqlx`: SQL query generation and database assertions.
11. `admin-dashboard`: SVG charts, KPI cards, distribution bars.
12. `admin-cli`: Code generator, resource scaffolding, file patcher.
13. `examples/crm-shared`, `examples/crm-server`, `examples/crm-demo`.

### B. Core React-Admin Parity Areas to Audit
1. **DataProvider Verbs**: `get_list`, `get_one`, `get_many`, `get_many_reference`, `create`, `update`, `update_many`, `delete`, `delete_many`. (Check if `get_many_reference` is properly querying foreign keys or just doing client-side post-filtering).
2. **Headless Controllers**: `useListController`, `useEditController`, `useShowController`, `useCreateController`.
3. **Mutation Modes**: `Pessimistic`, `Optimistic` (with server-error rollback), and `Undoable` (5-second delayed network dispatch).
4. **Form Inputs & Layouts**: SimpleForm, TabbedForm, WizardForm, AccordionForm, AutoSave; Text, Number, Select, Autocomplete, ReferenceInput, ArrayInput, Date/Time, RichText/Markdown, File/Image uploads.
5. **UI Lifecycle States**: Skeleton, Loading, Empty, Not Found, Initial CTA, Filtered Empty, Error + Retry, Access Denied, Offline, Confirm Dialog.
6. **All 16 Enterprise Capabilities**:
   - `ra-rbac`: Role & permission checks, field-level redaction/masking.
   - `ra-audit-log`: Event logging, revision timeline, field diffs (check if persistent on disk/DB or in-memory only).
   - `ra-realtime`: SSE live feed, optimistic delta merge, record locks (check if lock renewal and conflict detection work).
   - `ra-datagrid-ag` & `ra-editable-datagrid`: Column resize/reorder/pinning, inline editing, keyboard navigation, virtualization performance.
   - `ra-calendar`: Day/Week/Month views, drag-and-drop event reschedule.
   - `ra-tree`: Hierarchical display, drag-and-drop reparenting.
   - `ra-search`: Command palette vs global federated search across multiple resources.
   - `ra-markdown`: Markdown rendering, preview, sanitization.
   - `ra-ai`: Real AI provider trait (OpenAI/Anthropic/Ollama) vs static text formatting.
   - `ra-relationships`: 1:1, 1:N, N:M join-table sync.
   - `ra-json-schema-form`: Dynamic form generation from JSON Schema.
   - `ra-tour`: Guided onboarding tours.
   - `ra-navigation`: Breadcrumbs, multi-level menus, layout switching.
7. **Database Connectivity & First-Run Setup**:
   - Multi-database support: PostgreSQL, SQLite, MongoDB, Firestore, Supabase. (Distinguish between real network drivers, query translators, and mocks).
   - First-run wizard: DB connection test -> superadmin account creation -> initial roles -> seed.

---

## 4. Required Output Deliverables

Generate the following 14 markdown files in the `audit/` directory:

1. `audit/EXECUTIVE_SUMMARY.md`: High-level findings, counts by status (VERIFIED, PARTIAL, MOCK, DISCONNECTED, MISSING), critical production blockers, and top 10 recommended actions.
2. `audit/WORKSPACE_ARCHITECTURE.md`: Detailed inspection of all crates, dependency graph, macro mechanics, and WASM binary size/compilation profiles.
3. `audit/FEATURE_MATRIX.md`: Complete matrix of every React-Admin Community and Enterprise feature with its exact Rust-Admin status, file paths, and notes.
4. `audit/FEATURE_MATRIX.json`: Machine-readable JSON export of the feature matrix for automated CI/tooling.
5. `audit/COMMUNITY_PARITY.md`: Deep dive on core CRUD, data provider verbs, router, layouts, and hooks.
6. `audit/ENTERPRISE_PARITY.md`: Deep dive on all 16 Enterprise packages (free & open in Rust-Admin).
7. `audit/CRUD_CONTROLLERS.md`: Audit of headless controller state machines, SWR caching, pagination, sorting, filtering, selection, and mutation modes.
8. `audit/GRID_CAPABILITIES.md`: Audit of `admin-grid`, virtual scrolling mechanics, inline editing, tree grids, column operations, and export capabilities.
9. `audit/FORM_INPUTS.md`: Inventory of all 25+ form inputs, validation rules, layout containers, and form life-cycle handling.
10. `audit/THEMING_AND_CONFIGURATION.md`: Audit of CSS variable tokens, default shadcn styling, optional Material preset, dark/light mode toggle, and system configuration panels.
11. `audit/DATABASE_CONNECTORS.md`: Complete reality-check on DB support (Axum in-memory vs SQLx SQLite/Postgres vs Mongo/Firestore translators).
12. `audit/SECURITY_AND_AUTH.md`: RBAC/ABAC implementation, JWT/session handling, server-side auth enforcement vs client-side UI hiding, field-level redaction.
13. `audit/UX_LIFECYCLE.md`: Verification of all 11 UI lifecycle states (skeletons, empty states, error retry, confirm dialogs).
14. `audit/IMPLEMENTATION_GAPS.md`: Ranked list of architectural gaps, disconnected modules, and technical debt with concrete remediation steps.

Finally, output a concise **Executive Audit Summary** in your completion message with:
- Total Features Audited
- Counts: Verified / Partial / UI-Only / Backend-Only / Mock / Disconnected / Missing
- Top 5 Immediate Implementation Priorities for Phase 1.
```

---

### Step 3: What to Share Once Finished

Once your coding agent finishes generating the `audit/` folder, share the **Executive Audit Summary** or paste the contents of `audit/EXECUTIVE_SUMMARY.md`. 

We will use those exact findings to begin implementing **Phase 1** (the `rust-admin` unified facade, the declarative `AdminApp` builder, and the complete headless CRUD controllers) against verified ground truth.