//! Translation catalog and locale-aware formatting.
//!
//! Strings are looked up by key (`action.save`), never by English text, so the
//! same keys can be rendered from any locale. Missing keys fall back to the
//! English entry and, if that is missing too, to the key itself — a typo is
//! visible rather than silently blank.
//!
//! Number and date formatting follow the locale's real conventions (separators,
//! field order). This is not a full CLDR database or ICU MessageFormat engine;
//! it covers the five shipped locales (`en-US`, `de-DE`, `fr-FR`, `es-ES`,
//! `ja-JP`) and single-pass `{name}` placeholder substitution, and says so.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::calendar::CivilDate;

/// Per-locale message overrides supplied by a host application.
///
/// See [`resolve_translation`] for the exact lookup precedence.
pub type TranslationOverrides = HashMap<Locale, HashMap<String, String>>;

/// Supported built-in locales.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Locale {
    #[default]
    EnUs,
    DeDe,
    FrFr,
    EsEs,
    JaJp,
}

impl Locale {
    pub const ALL: [Locale; 5] = [
        Locale::EnUs,
        Locale::DeDe,
        Locale::FrFr,
        Locale::EsEs,
        Locale::JaJp,
    ];

    /// Canonical BCP-47 identifier (e.g. `"en-US"`).
    pub fn id(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::DeDe => "de-DE",
            Self::FrFr => "fr-FR",
            Self::EsEs => "es-ES",
            Self::JaJp => "ja-JP",
        }
    }

    /// Lowercase ISO-639-1 primary language subtag (e.g. `"en"`).
    pub fn language_code(self) -> &'static str {
        match self {
            Self::EnUs => "en",
            Self::DeDe => "de",
            Self::FrFr => "fr",
            Self::EsEs => "es",
            Self::JaJp => "ja",
        }
    }

    /// Compact uppercase badge code for toolbar triggers and tabs (e.g. `"EN"`).
    pub fn short_code(self) -> &'static str {
        match self {
            Self::EnUs => "EN",
            Self::DeDe => "DE",
            Self::FrFr => "FR",
            Self::EsEs => "ES",
            Self::JaJp => "JA",
        }
    }

    /// Endonym shown in locale switchers and translation tabs.
    pub fn label(self) -> &'static str {
        match self {
            Self::EnUs => "English (US)",
            Self::DeDe => "Deutsch",
            Self::FrFr => "Français",
            Self::EsEs => "Español",
            Self::JaJp => "日本語",
        }
    }

    /// Exact match on [`Self::id`].
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|locale| locale.id() == id)
    }

    /// Lenient match accepting canonical BCP-47 tags (`"en-US"`), underscores
    /// (`"de_DE"`), any ASCII case (`"fr-fr"`), or a primary language subtag
    /// (`"es"`, `"en-GB"`).
    pub fn from_id_or_language(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let normalized = trimmed.replace('_', "-");
        if let Some(exact) = Self::ALL
            .into_iter()
            .find(|locale| locale.id().eq_ignore_ascii_case(&normalized))
        {
            return Some(exact);
        }
        let primary = normalized.split('-').next().unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|locale| locale.language_code().eq_ignore_ascii_case(primary))
    }

    /// `(decimal separator, grouping separator, grouping size)`.
    fn number_style(self) -> (char, char, usize) {
        match self {
            Self::EnUs => ('.', ',', 3),
            Self::DeDe => (',', '.', 3),
            Self::FrFr => (',', '\u{202f}', 3), // narrow no-break space
            Self::EsEs => (',', '.', 3),
            Self::JaJp => ('.', ',', 3),
        }
    }

    fn group_digits(self, digits: &str) -> String {
        let (_, grouping, size) = self.number_style();
        let mut grouped = String::with_capacity(digits.len() + digits.len() / size);
        for (index, ch) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(size) {
                grouped.push(grouping);
            }
            grouped.push(ch);
        }
        grouped
    }

    /// Formats a signed 64-bit integer with the locale's grouping separator and
    /// without floating-point rounding.
    pub fn format_integer(self, value: i64) -> String {
        let digits = value.unsigned_abs().to_string();
        let grouped = self.group_digits(&digits);
        if value < 0 {
            format!("-{grouped}")
        } else {
            grouped
        }
    }

    /// Formats an unsigned count (such as row totals) with the locale's
    /// grouping separator and without floating-point rounding.
    pub fn format_count(self, value: u64) -> String {
        self.group_digits(&value.to_string())
    }

    pub fn format_number(self, value: f64, fraction_digits: usize) -> String {
        if !value.is_finite() {
            return value.to_string();
        }
        let (decimal, _, _) = self.number_style();
        let text = format!("{:.*}", fraction_digits, value.abs());
        let negative = value.is_sign_negative() && text.chars().any(|ch| ch != '0' && ch != '.');
        let (integer, fraction) = match text.split_once('.') {
            Some((integer, fraction)) => (integer.to_string(), Some(fraction.to_string())),
            None => (text, None),
        };

        let grouped = self.group_digits(&integer);

        let mut out = String::new();
        if negative {
            out.push('-');
        }
        out.push_str(&grouped);
        if let Some(fraction) = fraction {
            out.push(decimal);
            out.push_str(&fraction);
        }
        out
    }

    /// Formats a date in the locale's field order. `2026-03-04` becomes
    /// `03/04/2026` (US), `04.03.2026` (DE), `04/03/2026` (FR/ES) or
    /// `2026/03/04` (JA).
    pub fn format_date(self, date: CivilDate) -> String {
        match self {
            Self::EnUs => format!("{:02}/{:02}/{:04}", date.month, date.day, date.year),
            Self::DeDe => format!("{:02}.{:02}.{:04}", date.day, date.month, date.year),
            Self::FrFr => format!("{:02}/{:02}/{:04}", date.day, date.month, date.year),
            Self::EsEs => format!("{:02}/{:02}/{:04}", date.day, date.month, date.year),
            Self::JaJp => format!("{:04}/{:02}/{:02}", date.year, date.month, date.day),
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// Converts a typed [`Locale`] translation map into a string-keyed map using
/// canonical BCP-47 IDs (e.g. `"en-US"`), skipping empty strings.
pub fn localized_map_to_id_map(values: &BTreeMap<Locale, String>) -> BTreeMap<String, String> {
    values
        .iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(locale, text)| (locale.id().to_string(), text.clone()))
        .collect()
}

/// Converts a string-keyed map (e.g. `{"en-US": "Hello", "es": "Hola"}`) into a
/// typed [`Locale`] map. Unknown locale keys and empty values are ignored; an
/// exact canonical BCP-47 key wins over a shorthand language tag when both map
/// to the same [`Locale`].
pub fn localized_map_from_id_map(values: &BTreeMap<String, String>) -> BTreeMap<Locale, String> {
    let mut out = BTreeMap::new();
    for (raw_key, text) in values {
        if text.is_empty() {
            continue;
        }
        if Locale::from_id(raw_key).is_none() {
            if let Some(locale) = Locale::from_id_or_language(raw_key) {
                out.insert(locale, text.clone());
            }
        }
    }
    for (raw_key, text) in values {
        if text.is_empty() {
            continue;
        }
        if let Some(locale) = Locale::from_id(raw_key) {
            out.insert(locale, text.clone());
        }
    }
    out
}

/// Serializes a [`Locale`] translation map as a JSON object keyed by canonical
/// BCP-47 IDs (`{"en-US":"..."}`). Empty values are omitted.
pub fn serialize_localized_json(
    values: &BTreeMap<Locale, String>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&localized_map_to_id_map(values))
}

/// Parses a JSON object keyed by BCP-47 IDs (or language subtags) into a
/// [`Locale`] translation map. Empty or whitespace-only input returns an empty
/// map.
pub fn parse_localized_json(raw: &str) -> Result<BTreeMap<Locale, String>, serde_json::Error> {
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let string_map: BTreeMap<String, String> = serde_json::from_str(raw)?;
    Ok(localized_map_from_id_map(&string_map))
}

/// Single-pass `{name}` placeholder substitution.
///
/// Replacement values are never re-scanned, so a value containing `{other}` is
/// copied verbatim. Placeholders with no matching entry in `args`, empty `{}`
/// braces, and unclosed `{` characters are left verbatim instead of being
/// dropped or causing a panic.
pub fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    if args.is_empty() || !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        match after_open.find(['{', '}']) {
            Some(pos) if after_open.as_bytes()[pos] == b'}' => {
                let name = &after_open[..pos];
                if let Some((_, replacement)) = (!name.is_empty())
                    .then(|| args.iter().find(|(key, _)| *key == name))
                    .flatten()
                {
                    out.push_str(replacement);
                } else {
                    out.push_str(&rest[open..open + 1 + pos + 1]);
                }
                rest = &after_open[pos + 1..];
            }
            Some(next_open) => {
                out.push_str(&rest[open..open + 1 + next_open]);
                rest = &after_open[next_open..];
            }
            None => {
                out.push('{');
                out.push_str(after_open);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The key/value table for one locale.
#[allow(clippy::too_many_lines)]
pub fn catalog(locale: Locale) -> &'static [(&'static str, &'static str)] {
    match locale {
        Locale::EnUs => &[
            // Core original 15 keys (preserved for compatibility)
            ("action.save", "Save"),
            ("action.cancel", "Cancel"),
            ("action.delete", "Delete"),
            ("action.create", "Create"),
            ("action.import", "Import"),
            ("action.export", "Export"),
            ("nav.dashboard", "Dashboard"),
            ("nav.settings", "Settings"),
            ("state.loading", "Loading"),
            ("state.empty", "No matching records"),
            ("state.error", "Something went wrong"),
            ("setup.database", "Database"),
            ("setup.admin", "Administrator"),
            ("setup.roles", "Roles"),
            ("setup.seed", "Seed data"),
            // Actions
            ("action.close", "Close"),
            ("action.close_esc", "Close (Esc)"),
            ("action.confirm", "Confirm"),
            ("action.retry", "Retry"),
            ("action.retry_request", "Retry request"),
            ("action.retrying", "Retrying…"),
            ("action.refresh", "Refresh"),
            ("action.refetch", "Refetch from the provider"),
            ("action.clear", "Clear"),
            ("action.reset_filters", "Reset filters"),
            ("action.apply", "Apply"),
            ("action.add", "Add"),
            ("action.quick_edit", "Quick Edit"),
            ("action.discard", "Discard"),
            ("action.discard_changes", "Discard changes"),
            ("action.discard_and_leave", "Discard & leave"),
            ("action.stay", "Stay"),
            ("action.keep_editing", "Keep editing"),
            ("action.leave_without_saving", "Leave without saving"),
            ("action.save_changes", "Save changes"),
            ("action.saving", "Saving…"),
            ("action.working", "Working…"),
            ("action.undo", "Undo"),
            ("action.redo", "Redo"),
            ("action.back", "Back"),
            ("action.next", "Next"),
            ("action.finish", "Finish"),
            ("action.skip", "Skip"),
            ("tour.step_progress", "Step {current} of {total}"),
            (
                "tour.target_missing",
                "The highlighted element is not available right now; showing this step centered.",
            ),
            ("action.previous_step", "Previous Step"),
            ("action.continue", "Continue"),
            ("action.complete_save", "Complete & Save"),
            ("action.sign_in", "Sign in"),
            ("action.sign_out", "Sign out"),
            ("action.back_to_dashboard", "Back to dashboard"),
            ("action.open_commands", "Open ⌘K"),
            ("action.restore", "Restore"),
            ("action.purge", "Purge"),
            ("action.permanently_delete", "Permanently delete"),
            ("action.move_to_bin", "Move to Bin"),
            ("action.empty_bin", "Empty Bin"),
            ("action.purge_shown", "Purge {count} shown"),
            ("action.purge_page", "Purge {count} on this page"),
            ("action.purge_search_results", "Purge {count} search results"),
            ("action.import_file", "Import file"),
            ("action.export_all", "Export all"),
            ("action.export_csv", "CSV / Excel"),
            ("action.export_json", "JSON"),
            ("action.delete_selected", "Delete Selected"),
            ("action.delete_admin_only", "Delete (Admin)"),
            ("action.clear_log", "Clear Log"),
            ("action.clear_selection", "Clear selection (Esc)"),
            ("action.select_rows", "Select {count} rows"),
            ("action.collapse_all", "Collapse all"),
            ("action.today", "Today"),
            ("action.previous_month", "Previous month"),
            ("action.next_month", "Next month"),
            ("action.revert_to_version", "Revert to v{version}"),
            ("action.reconnect", "Reconnect"),
            ("action.reconnecting", "Reconnecting…"),
            // Navigation & shell
            ("nav.setup", "Setup"),
            ("nav.resources", "Resources"),
            ("nav.workspace", "Workspace"),
            ("nav.menu", "Menu"),
            ("nav.breadcrumb", "Breadcrumb"),
            ("breadcrumb.create", "Create"),
            ("breadcrumb.edit", "Edit"),
            ("breadcrumb.show", "View"),
            ("shell.quick_actions", "Quick actions…"),
            ("shell.theme", "Theme"),
            ("shell.role", "Role:"),
            ("shell.audit_log", "Audit Log"),
            ("shell.language", "Language"),
            ("shell.switch_language", "Switch language"),
            // ResourcePage & views
            (
                "resource.subtitle",
                "SWR caching, optimistic mutations and inline editing on a virtualized dataset.",
            ),
            (
                "resource.filter_placeholder",
                "Filter {resource}… (e.g. status:Active)",
            ),
            ("resource.loading_badge", "Loading…"),
            ("resource.revalidating_badge", "SWR revalidating"),
            ("resource.readonly_badge", "Read-only role"),
            ("resource.loading_rows", "Loading rows…"),
            (
                "resource.row_summary",
                "{filtered} of {total} rows • {selected} selected",
            ),
            ("resource.view_menu", "View"),
            ("resource.row_density", "Row density"),
            ("resource.columns", "Columns"),
            ("resource.footer_totals", "Footer totals"),
            ("resource.move_left", "Move left"),
            ("resource.move_right", "Move right"),
            ("resource.pin_left", "Pin to left"),
            ("resource.unpin_left", "Unpin from left"),
            ("resource.tab_fields", "Fields"),
            ("resource.tab_history", "History"),
            (
                "resource.footer_hints",
                "Double-click a cell to edit • ⌘K commands • ⌘Z undo • ⌘⇧Z redo",
            ),
            ("resource.bulk_set", "Set"),
            ("resource.bulk_selected", "{count} selected"),
            ("resource.bulk_apply_fast", "Apply (0ms)"),
            ("resource.refreshing_short", "Refreshing…"),
            ("resource.reload_required", "Reload required"),
            ("resource.edit_title", "Edit {resource}"),
            (
                "resource.edit_description",
                "Every mutation is validated, audited and optimistically applied.",
            ),
            (
                "resource.draft_found",
                "Unsaved draft found. Restore it or discard to keep the current record.",
            ),
            (
                "resource.draft_found_at",
                "Unsaved draft found (saved at {saved_at}). Restore it or discard to keep the current record.",
            ),
            ("resource.unsaved_title", "Discard unsaved changes?"),
            (
                "resource.unsaved_default_description",
                "You have unsaved edits that have not been saved yet. Leave without saving?",
            ),
            (
                "resource.unsaved_form_description",
                "You have unsaved edits in this form. Discard them and continue?",
            ),
            ("view.grid", "Grid"),
            ("view.kanban", "Kanban"),
            ("view.tree", "Tree"),
            ("view.calendar", "Calendar"),
            ("view.all_records", "All Records"),
            ("view.save_current", "+ Save Current View"),
            ("view.preset_name_placeholder", "Preset name…"),
            ("view.delete_view", "Delete view"),
            ("density.compact", "Compact"),
            ("density.standard", "Standard"),
            ("density.comfortable", "Comfortable"),
            ("filter.add", "+ Filter"),
            ("filter.field_aria", "Filter field"),
            ("filter.value_aria", "Filter value"),
            ("filter.value_placeholder", "Value"),
            ("filter.remove", "Remove this filter"),
            // Recycle bin
            ("trash.button", "Recycle Bin"),
            ("trash.button_count", "Recycle Bin ({count})"),
            ("trash.open_title", "Open soft-deleted recycle bin"),
            ("trash.title", "{resource} Recycle Bin"),
            (
                "trash.description",
                "Restore soft-deleted records or purge them permanently.",
            ),
            ("trash.refresh_title", "Refresh recycle bin"),
            ("trash.showing_of", "Showing {loaded} of {total}"),
            ("trash.count_one", "{count} record"),
            ("trash.count_many", "{count} records"),
            (
                "trash.admin_required",
                "Administrator permissions are required to view or manage soft-deleted records.",
            ),
            ("trash.loading", "Loading soft-deleted records…"),
            (
                "trash.empty",
                "Recycle bin is empty. Soft-deleted records appear here and can be restored or purged permanently.",
            ),
            ("trash.soft_deleted", "Soft-deleted"),
            ("trash.deleted_at", "Deleted {timestamp}"),
            ("trash.refreshing", "Refreshing recycle bin…"),
            (
                "trash.stale",
                "Recycle bin is out of date — refresh before modifying.",
            ),
            ("trash.confirm_move_title", "Move {resource} to recycle bin?"),
            ("trash.confirm_delete_title", "Delete selected {resource}?"),
            (
                "trash.confirm_move_desc_one",
                "Moves {count} record from {resource} to the recycle bin. You can restore it later or press ⌘Z to undo.",
            ),
            (
                "trash.confirm_move_desc_many",
                "Moves {count} records from {resource} to the recycle bin. You can restore them later or press ⌘Z to undo.",
            ),
            (
                "trash.confirm_delete_desc_one",
                "This permanently removes {count} selected record from {resource} and cannot be undone.",
            ),
            (
                "trash.confirm_delete_desc_many",
                "This permanently removes {count} selected records from {resource} and cannot be undone.",
            ),
            (
                "trash.confirm_purge_title",
                "Permanently delete from recycle bin?",
            ),
            (
                "trash.confirm_purge_single",
                "This permanently deletes record #{id} from {resource} and cannot be undone.",
            ),
            (
                "trash.confirm_purge_many_one",
                "This permanently deletes {count} record from the recycle bin and cannot be undone.",
            ),
            (
                "trash.confirm_purge_many",
                "This permanently deletes {count} records from the recycle bin and cannot be undone.",
            ),
            (
                "trash.confirm_purge_truncated_one",
                "This permanently deletes only the {count} currently loaded record from the recycle bin and cannot be undone.",
            ),
            (
                "trash.confirm_purge_truncated",
                "This permanently deletes only the {count} currently loaded records from the recycle bin and cannot be undone.",
            ),
            ("trash.search_placeholder", "Search deleted records…"),
            ("trash.range", "{start}–{end} of {total}"),
            ("trash.page", "Page {page} of {pages}"),
            ("trash.previous_page", "Previous page"),
            ("trash.next_page", "Next page"),
            ("trash.empty_search", "No deleted records match your search."),
            ("trash.confirm_purge_page_one", "This permanently deletes only the {count} record on the current page from the recycle bin and cannot be undone."),
            ("trash.confirm_purge_page", "This permanently deletes only the {count} records on the current page from the recycle bin and cannot be undone."),
            ("trash.confirm_purge_search_one", "This permanently deletes only the {count} record matching the current search from the recycle bin and cannot be undone."),
            ("trash.confirm_purge_search", "This permanently deletes only the {count} records matching the current search from the recycle bin and cannot be undone."),
            // Grids & aggregations
            ("grid.total_rows", "TOTAL ROWS:"),
            ("grid.dom_rows", "DOM ROWS:"),
            ("grid.window", "WINDOW:"),
            ("grid.tree_nodes", "TREE NODES:"),
            ("grid.visible", "VISIBLE:"),
            ("grid.selected_suffix", "selected"),
            ("grid.loading_records", "Loading records…"),
            (
                "grid.loading_provider",
                "Loading records from the data provider…",
            ),
            ("grid.empty_matching", "No matching records found."),
            ("grid.empty_tree", "No tree nodes found."),
            (
                "grid.virtualized_hint",
                "virtualized scrolling · row height {height}px",
            ),
            (
                "grid.sort_hint",
                "Click to sort · Shift+click to add a secondary sort",
            ),
            ("grid.resize_hint", "Drag to resize"),
            ("grid.expand_hint", "Show every field"),
            ("grid.masked_hint", "Masked by field-level RBAC"),
            ("grid.actions", "Actions"),
            ("grid.aggregates", "aggregates"),
            ("grid.no_aggregate_values", "No values to aggregate"),
            ("agg.none", "None"),
            ("agg.count", "Count"),
            ("agg.sum", "Sum"),
            ("agg.average", "Average"),
            ("agg.min", "Min"),
            ("agg.max", "Max"),
            ("agg.median", "Median"),
            ("agg.unique", "Unique values"),
            // Lifecycle states
            ("state.empty_title", "No {resource} yet"),
            (
                "state.empty_subtitle",
                "There are no {resource} in this workspace yet.",
            ),
            (
                "state.empty_subtitle_drop",
                "There are no {resource} yet. Drop a {extensions} file here or use an action below to populate this workspace.",
            ),
            ("state.empty_create_first", "+ Create first {resource}"),
            ("state.empty_seed", "Seed {count} sample rows"),
            ("state.empty_drop_prefix", "Drop"),
            ("state.empty_drop_suffix", "here to open the importer"),
            (
                "state.filtered_no_query",
                "No records matched your current filters.",
            ),
            ("state.filtered_with_query_prefix", "No records matched "),
            ("state.not_found_badge", "404 · Not found"),
            ("state.not_found_title", "Resource or page not found"),
            ("state.not_found_resource", "Resource not found"),
            ("state.not_found_prefix", "We couldn't find "),
            (
                "state.not_found_suffix",
                ". It may have been removed or renamed.",
            ),
            ("state.unauthorized_badge", "401 · Sign in required"),
            ("state.unauthorized_title", "Authentication required"),
            (
                "state.unauthorized_body",
                "Your session is missing or has expired. Sign in to continue.",
            ),
            ("state.forbidden_badge", "403 · Access denied"),
            (
                "state.forbidden_title",
                "You don't have permission to view this",
            ),
            ("state.forbidden_short", "Access denied"),
            (
                "state.offline_default",
                "You appear to be offline. Changes may not sync until connectivity returns.",
            ),
            ("state.error_badge", "Error"),
            ("state.error_load_title", "Could not load records"),
            ("state.error_refresh_title", "Could not refresh records"),
            ("state.error_network", "Network error"),
            ("state.checking_auth", "Checking the server's auth mode…"),
            (
                "state.backend_offline",
                "Axum REST backend unreachable — serving the in-memory fallback.",
            ),
            // Setup wizard
            ("setup.title", "Workspace setup"),
            (
                "setup.subtitle",
                "Every step calls the server; nothing here is a local preview.",
            ),
            ("setup.refresh_status", "Refresh status"),
            ("setup.admin_heading", "1. First administrator"),
            (
                "setup.admin_dev_mode",
                "This server runs in development-header mode: it trusts the x-admin-role request header and has no user store, so there is no administrator to create here. Start the server with secure_auth (or with_auth_service) for real accounts.",
            ),
            (
                "setup.admin_intro",
                "No administrator exists yet. This creates one with an Argon2id-hashed password and signs you in with an HttpOnly session cookie.",
            ),
            ("setup.admin_email", "Email"),
            ("setup.admin_display_name", "Display name"),
            ("setup.admin_password", "Password (8+ characters)"),
            ("setup.admin_create", "Create administrator"),
            ("setup.admin_exists_prefix", "This workspace already has "),
            (
                "setup.admin_exists_signed_in",
                " user(s); you are signed in and can continue to database setup.",
            ),
            (
                "setup.admin_exists_signed_out",
                " user(s); the server refuses a second bootstrap. Sign in from the login screen.",
            ),
            ("setup.db_heading", "2. Database connection"),
            (
                "setup.db_intro",
                "\"Test\" opens a pool and runs a real query. \"Activate\" swaps the live backend used by every CRUD handler; a failed switch restores each resource's previous backend.",
            ),
            ("setup.db_test", "Test"),
            ("setup.db_activate", "Activate"),
            ("setup.db_active", "active"),
            ("setup.db_not_tested", "not tested"),
            ("setup.db_connected", "connected · {latency}ms · {rows} rows"),
            ("setup.db_error", "error: {error}"),
            ("setup.roles_heading", "3. Roles & permissions"),
            (
                "setup.roles_intro",
                "Authorization is derived from the server-side session role, not from a request header.",
            ),
            ("setup.roles_col_role", "Role"),
            ("setup.roles_col_read", "Read"),
            ("setup.roles_col_create", "Create"),
            ("setup.roles_col_edit", "Edit"),
            ("setup.roles_col_delete", "Delete"),
            ("setup.roles_col_audit", "Audit log"),
            (
                "setup.roles_signed_in",
                "You are signed in; role changes take effect on the next request.",
            ),
            (
                "setup.roles_signed_out",
                "Sign in as an administrator to manage users.",
            ),
            ("setup.seed_heading", "4. Seed data"),
            (
                "setup.seed_intro",
                "Seeding rebuilds the in-memory store from the host's seed set. Zero produces a blank workspace; the server clamps to what the host supplied.",
            ),
            ("setup.seed_rows_label", "Rows to keep per resource"),
            ("setup.seed_apply", "Apply seed"),
            ("setup.seed_counts", "{rows} rows · {available} available"),
            // Settings, translatable fields, audit & revisions
            ("settings.locale", "Locale"),
            ("translatable.placeholder", "Enter {locale} value…"),
            ("translatable.copy_from", "Copy from {locale}"),
            ("translatable.tablist_label", "Field translations"),
            ("audit.title", "Security & Activity Audit Log"),
            (
                "audit.description",
                "Real-time ledger of workspace mutations and RBAC checks.",
            ),
            ("audit.recorded_events", "{count} recorded events"),
            ("revisions.title", "Revision History & Field Diffs"),
            ("revisions.versions", "{count} versions"),
            (
                "revisions.empty",
                "No revisions recorded for this record yet. Edit any field to generate a diff.",
            ),
            ("editor.markdown", "Markdown"),
            ("editor.markdown_placeholder", "Write Markdown…"),
            ("editor.json", "JSON"),
            ("editor.json_placeholder", "Enter valid JSON…"),
            ("editor.edit", "Edit"),
            ("editor.preview", "Preview"),
            ("editor.split", "Split"),
            ("editor.bold", "Bold"),
            ("editor.italic", "Italic"),
            ("editor.link", "Link"),
            ("editor.heading", "Heading"),
            ("editor.list", "List"),
            ("editor.code", "Code"),
            ("editor.mode", "Editor mode"),
            ("editor.json_valid", "Valid JSON"),
            ("editor.json_required", "JSON is required"),
            ("editor.json_invalid", "Invalid JSON: {error}"),
        ],
        Locale::DeDe => &[
            // Core original 15 keys
            ("action.save", "Speichern"),
            ("action.cancel", "Abbrechen"),
            ("action.delete", "Löschen"),
            ("action.create", "Erstellen"),
            ("action.import", "Importieren"),
            ("action.export", "Exportieren"),
            ("nav.dashboard", "Übersicht"),
            ("nav.settings", "Einstellungen"),
            ("state.loading", "Wird geladen"),
            ("state.empty", "Keine passenden Einträge"),
            ("state.error", "Etwas ist schiefgelaufen"),
            ("setup.database", "Datenbank"),
            ("setup.admin", "Administrator"),
            ("setup.roles", "Rollen"),
            ("setup.seed", "Beispieldaten"),
            // Actions
            ("action.close", "Schließen"),
            ("action.close_esc", "Schließen (Esc)"),
            ("action.confirm", "Bestätigen"),
            ("action.retry", "Erneut versuchen"),
            ("action.retry_request", "Anfrage wiederholen"),
            ("action.retrying", "Wird wiederholt…"),
            ("action.refresh", "Aktualisieren"),
            ("action.refetch", "Vom Datenanbieter neu laden"),
            ("action.clear", "Leeren"),
            ("action.reset_filters", "Filter zurücksetzen"),
            ("action.apply", "Anwenden"),
            ("action.add", "Hinzufügen"),
            ("action.quick_edit", "Bearbeiten"),
            ("action.discard", "Verwerfen"),
            ("action.discard_changes", "Änderungen verwerfen"),
            ("action.discard_and_leave", "Verwerfen & verlassen"),
            ("action.stay", "Bleiben"),
            ("action.keep_editing", "Weiter bearbeiten"),
            ("action.leave_without_saving", "Ohne Speichern verlassen"),
            ("action.save_changes", "Änderungen speichern"),
            ("action.saving", "Wird gespeichert…"),
            ("action.working", "Wird ausgeführt…"),
            ("action.undo", "Rückgängig"),
            ("action.redo", "Wiederholen"),
            ("action.back", "Zurück"),
            ("action.next", "Weiter"),
            ("action.finish", "Abschließen"),
            ("action.skip", "Überspringen"),
            ("tour.step_progress", "Schritt {current} von {total}"),
            (
                "tour.target_missing",
                "Das hervorgehobene Element ist derzeit nicht verfügbar; dieser Schritt wird zentriert angezeigt.",
            ),
            ("action.previous_step", "Vorheriger Schritt"),
            ("action.continue", "Weiter"),
            ("action.complete_save", "Abschließen & speichern"),
            ("action.sign_in", "Anmelden"),
            ("action.sign_out", "Abmelden"),
            ("action.back_to_dashboard", "Zurück zur Übersicht"),
            ("action.open_commands", "⌘K öffnen"),
            ("action.restore", "Wiederherstellen"),
            ("action.purge", "Endgültig löschen"),
            ("action.permanently_delete", "Endgültig löschen"),
            ("action.move_to_bin", "In den Papierkorb"),
            ("action.empty_bin", "Papierkorb leeren"),
            ("action.purge_shown", "{count} angezeigte löschen"),
            ("action.purge_page", "Nur {count} Einträge auf dieser Seite löschen"),
            ("action.purge_search_results", "Nur {count} Suchergebnisse löschen"),
            ("action.import_file", "Datei importieren"),
            ("action.export_all", "Alle exportieren"),
            ("action.export_csv", "CSV / Excel"),
            ("action.export_json", "JSON"),
            ("action.delete_selected", "Auswahl löschen"),
            ("action.delete_admin_only", "Löschen (Admin)"),
            ("action.clear_log", "Protokoll leeren"),
            ("action.clear_selection", "Auswahl aufheben (Esc)"),
            ("action.select_rows", "{count} Zeilen auswählen"),
            ("action.collapse_all", "Alle einklappen"),
            ("action.today", "Heute"),
            ("action.previous_month", "Vorheriger Monat"),
            ("action.next_month", "Nächster Monat"),
            ("action.revert_to_version", "Auf v{version} zurücksetzen"),
            ("action.reconnect", "Neu verbinden"),
            ("action.reconnecting", "Verbindet neu…"),
            // Navigation & shell
            ("nav.setup", "Einrichtung"),
            ("nav.resources", "Ressourcen"),
            ("nav.workspace", "Arbeitsbereich"),
            ("nav.menu", "Menü"),
            ("nav.breadcrumb", "Navigationspfad"),
            ("breadcrumb.create", "Erstellen"),
            ("breadcrumb.edit", "Bearbeiten"),
            ("breadcrumb.show", "Ansehen"),
            ("shell.quick_actions", "Schnellaktionen…"),
            ("shell.theme", "Design"),
            ("shell.role", "Rolle:"),
            ("shell.audit_log", "Audit-Protokoll"),
            ("shell.language", "Sprache"),
            ("shell.switch_language", "Sprache wechseln"),
            // ResourcePage & views
            (
                "resource.subtitle",
                "SWR-Caching, optimistische Änderungen und Inline-Bearbeitung auf einem virtualisierten Datensatz.",
            ),
            (
                "resource.filter_placeholder",
                "{resource} filtern… (z. B. status:Active)",
            ),
            ("resource.loading_badge", "Wird geladen…"),
            ("resource.revalidating_badge", "SWR-Aktualisierung"),
            ("resource.readonly_badge", "Nur-Lese-Rolle"),
            ("resource.loading_rows", "Zeilen werden geladen…"),
            (
                "resource.row_summary",
                "{filtered} von {total} Zeilen • {selected} ausgewählt",
            ),
            ("resource.view_menu", "Ansicht"),
            ("resource.row_density", "Zeilendichte"),
            ("resource.columns", "Spalten"),
            ("resource.footer_totals", "Summenzeile"),
            ("resource.move_left", "Nach links verschieben"),
            ("resource.move_right", "Nach rechts verschieben"),
            ("resource.pin_left", "Links anheften"),
            ("resource.unpin_left", "Lösen"),
            ("resource.tab_fields", "Felder"),
            ("resource.tab_history", "Verlauf"),
            (
                "resource.footer_hints",
                "Doppelklick zum Bearbeiten • ⌘K Befehle • ⌘Z Rückgängig • ⌘⇧Z Wiederholen",
            ),
            ("resource.bulk_set", "Setze"),
            ("resource.bulk_selected", "{count} ausgewählt"),
            ("resource.bulk_apply_fast", "Anwenden (0ms)"),
            ("resource.refreshing_short", "Aktualisiert…"),
            ("resource.reload_required", "Neu laden erforderlich"),
            ("resource.edit_title", "{resource} bearbeiten"),
            (
                "resource.edit_description",
                "Jede Änderung wird validiert, protokolliert und optimistisch angewendet.",
            ),
            (
                "resource.draft_found",
                "Ungespeicherter Entwurf gefunden. Stellen Sie ihn wieder her oder verwerfen Sie ihn.",
            ),
            (
                "resource.draft_found_at",
                "Ungespeicherter Entwurf gefunden (gespeichert um {saved_at}). Stellen Sie ihn wieder her oder verwerfen Sie ihn.",
            ),
            ("resource.unsaved_title", "Ungespeicherte Änderungen verwerfen?"),
            (
                "resource.unsaved_default_description",
                "Sie haben ungespeicherte Änderungen. Ohne Speichern verlassen?",
            ),
            (
                "resource.unsaved_form_description",
                "Dieses Formular enthält ungespeicherte Änderungen. Verwerfen und fortfahren?",
            ),
            ("view.grid", "Tabelle"),
            ("view.kanban", "Kanban"),
            ("view.tree", "Baum"),
            ("view.calendar", "Kalender"),
            ("view.all_records", "Alle Einträge"),
            ("view.save_current", "+ Ansicht speichern"),
            ("view.preset_name_placeholder", "Name der Ansicht…"),
            ("view.delete_view", "Ansicht löschen"),
            ("density.compact", "Kompakt"),
            ("density.standard", "Standard"),
            ("density.comfortable", "Großzügig"),
            ("filter.add", "+ Filter"),
            ("filter.field_aria", "Filterfeld"),
            ("filter.value_aria", "Filterwert"),
            ("filter.value_placeholder", "Wert"),
            ("filter.remove", "Diesen Filter entfernen"),
            // Recycle bin
            ("trash.button", "Papierkorb"),
            ("trash.button_count", "Papierkorb ({count})"),
            ("trash.open_title", "Papierkorb für gelöschte Einträge öffnen"),
            ("trash.title", "{resource} – Papierkorb"),
            (
                "trash.description",
                "Gelöschte Einträge wiederherstellen oder endgültig entfernen.",
            ),
            ("trash.refresh_title", "Papierkorb aktualisieren"),
            ("trash.showing_of", "{loaded} von {total} angezeigt"),
            ("trash.count_one", "{count} Eintrag"),
            ("trash.count_many", "{count} Einträge"),
            (
                "trash.admin_required",
                "Administratorrechte sind erforderlich, um den Papierkorb zu verwalten.",
            ),
            ("trash.loading", "Gelöschte Einträge werden geladen…"),
            (
                "trash.empty",
                "Der Papierkorb ist leer. Gelöschte Einträge erscheinen hier und können wiederhergestellt oder endgültig gelöscht werden.",
            ),
            ("trash.soft_deleted", "Im Papierkorb"),
            ("trash.deleted_at", "Gelöscht am {timestamp}"),
            ("trash.refreshing", "Papierkorb wird aktualisiert…"),
            (
                "trash.stale",
                "Papierkorb ist veraltet — vor Änderungen aktualisieren.",
            ),
            (
                "trash.confirm_move_title",
                "{resource} in den Papierkorb verschieben?",
            ),
            ("trash.confirm_delete_title", "Ausgewählte {resource} löschen?"),
            (
                "trash.confirm_move_desc_one",
                "Verschiebt {count} Eintrag aus {resource} in den Papierkorb. Sie können ihn später wiederherstellen oder mit ⌘Z rückgängig machen.",
            ),
            (
                "trash.confirm_move_desc_many",
                "Verschiebt {count} Einträge aus {resource} in den Papierkorb. Sie können sie später wiederherstellen oder mit ⌘Z rückgängig machen.",
            ),
            (
                "trash.confirm_delete_desc_one",
                "Entfernt {count} ausgewählten Eintrag aus {resource} unwiderruflich.",
            ),
            (
                "trash.confirm_delete_desc_many",
                "Entfernt {count} ausgewählte Einträge aus {resource} unwiderruflich.",
            ),
            (
                "trash.confirm_purge_title",
                "Endgültig aus dem Papierkorb löschen?",
            ),
            (
                "trash.confirm_purge_single",
                "Löscht Eintrag #{id} aus {resource} unwiderruflich.",
            ),
            (
                "trash.confirm_purge_many_one",
                "Löscht {count} Eintrag aus dem Papierkorb unwiderruflich.",
            ),
            (
                "trash.confirm_purge_many",
                "Löscht {count} Einträge aus dem Papierkorb unwiderruflich.",
            ),
            (
                "trash.confirm_purge_truncated_one",
                "Löscht nur den {count} aktuell geladenen Eintrag aus dem Papierkorb unwiderruflich.",
            ),
            (
                "trash.confirm_purge_truncated",
                "Löscht nur die {count} aktuell geladenen Einträge aus dem Papierkorb unwiderruflich.",
            ),
            ("trash.search_placeholder", "Gelöschte Einträge suchen…"),
            ("trash.range", "{start}–{end} von {total}"),
            ("trash.page", "Seite {page} von {pages}"),
            ("trash.previous_page", "Vorherige Seite"),
            ("trash.next_page", "Nächste Seite"),
            ("trash.empty_search", "Keine gelöschten Einträge entsprechen Ihrer Suche."),
            ("trash.confirm_purge_page_one", "Löscht unwiderruflich nur den {count} Eintrag auf der aktuellen Seite aus dem Papierkorb."),
            ("trash.confirm_purge_page", "Löscht unwiderruflich nur die {count} Einträge auf der aktuellen Seite aus dem Papierkorb."),
            ("trash.confirm_purge_search_one", "Löscht unwiderruflich nur den {count} Eintrag mit dem aktuellen Suchbegriff aus dem Papierkorb."),
            ("trash.confirm_purge_search", "Löscht unwiderruflich nur die {count} Einträge mit dem aktuellen Suchbegriff aus dem Papierkorb."),
            // Grids & aggregations
            ("grid.total_rows", "ZEILEN GESAMT:"),
            ("grid.dom_rows", "DOM-ZEILEN:"),
            ("grid.window", "FENSTER:"),
            ("grid.tree_nodes", "BAUMKNOTEN:"),
            ("grid.visible", "SICHTBAR:"),
            ("grid.selected_suffix", "ausgewählt"),
            ("grid.loading_records", "Einträge werden geladen…"),
            (
                "grid.loading_provider",
                "Einträge werden vom Datenanbieter geladen…",
            ),
            ("grid.empty_matching", "Keine passenden Einträge gefunden."),
            ("grid.empty_tree", "Keine Baumknoten gefunden."),
            (
                "grid.virtualized_hint",
                "virtualisiertes Scrollen · Zeilenhöhe {height}px",
            ),
            (
                "grid.sort_hint",
                "Klicken zum Sortieren · Shift+Klick für weitere Sortierung",
            ),
            ("grid.resize_hint", "Zum Ändern der Breite ziehen"),
            ("grid.expand_hint", "Alle Felder anzeigen"),
            ("grid.masked_hint", "Durch Feld-RBAC maskiert"),
            ("grid.actions", "Aktionen"),
            ("grid.aggregates", "Aggregate"),
            ("grid.no_aggregate_values", "Keine Werte zum Aggregieren"),
            ("agg.none", "Keine"),
            ("agg.count", "Anzahl"),
            ("agg.sum", "Summe"),
            ("agg.average", "Durchschnitt"),
            ("agg.min", "Min"),
            ("agg.max", "Max"),
            ("agg.median", "Median"),
            ("agg.unique", "Eindeutige Werte"),
            // Lifecycle states
            ("state.empty_title", "Noch keine {resource}"),
            (
                "state.empty_subtitle",
                "In diesem Arbeitsbereich gibt es noch keine {resource}.",
            ),
            (
                "state.empty_subtitle_drop",
                "Noch keine {resource} vorhanden. Ziehen Sie eine {extensions}-Datei hierher oder nutzen Sie eine Aktion unten.",
            ),
            ("state.empty_create_first", "+ Erste {resource} erstellen"),
            ("state.empty_seed", "{count} Beispielzeilen anlegen"),
            ("state.empty_drop_prefix", "Ziehen Sie"),
            ("state.empty_drop_suffix", "hierher, um den Import zu öffnen"),
            (
                "state.filtered_no_query",
                "Keine Einträge entsprechen den aktuellen Filtern.",
            ),
            ("state.filtered_with_query_prefix", "Keine Einträge für "),
            ("state.not_found_badge", "404 · Nicht gefunden"),
            ("state.not_found_title", "Ressource oder Seite nicht gefunden"),
            ("state.not_found_resource", "Ressource nicht gefunden"),
            ("state.not_found_prefix", "Nicht gefunden: "),
            (
                "state.not_found_suffix",
                ". Der Eintrag wurde möglicherweise entfernt oder umbenannt.",
            ),
            ("state.unauthorized_badge", "401 · Anmeldung erforderlich"),
            ("state.unauthorized_title", "Authentifizierung erforderlich"),
            (
                "state.unauthorized_body",
                "Ihre Sitzung fehlt oder ist abgelaufen. Bitte melden Sie sich an.",
            ),
            ("state.forbidden_badge", "403 · Zugriff verweigert"),
            (
                "state.forbidden_title",
                "Sie haben keine Berechtigung für diese Ansicht",
            ),
            ("state.forbidden_short", "Zugriff verweigert"),
            (
                "state.offline_default",
                "Sie scheinen offline zu sein. Änderungen werden erst nach Wiederherstellung der Verbindung synchronisiert.",
            ),
            ("state.error_badge", "Fehler"),
            ("state.error_load_title", "Einträge konnten nicht geladen werden"),
            (
                "state.error_refresh_title",
                "Einträge konnten nicht aktualisiert werden",
            ),
            ("state.error_network", "Netzwerkfehler"),
            ("state.checking_auth", "Authentifizierungsmodus wird geprüft…"),
            (
                "state.backend_offline",
                "Axum-REST-Backend nicht erreichbar — In-Memory-Fallback aktiv.",
            ),
            // Setup wizard
            ("setup.title", "Arbeitsbereich einrichten"),
            (
                "setup.subtitle",
                "Jeder Schritt ruft den Server auf; nichts hier ist eine lokale Vorschau.",
            ),
            ("setup.refresh_status", "Status aktualisieren"),
            ("setup.admin_heading", "1. Erster Administrator"),
            (
                "setup.admin_dev_mode",
                "Dieser Server läuft im Entwicklungs-Header-Modus: Er vertraut dem Header x-admin-role und besitzt keinen Benutzerspeicher. Starten Sie den Server mit secure_auth (oder with_auth_service) für echte Konten.",
            ),
            (
                "setup.admin_intro",
                "Es existiert noch kein Administrator. Hiermit wird ein Konto mit Argon2id-Passwort erstellt und eine HttpOnly-Sitzung gestartet.",
            ),
            ("setup.admin_email", "E-Mail"),
            ("setup.admin_display_name", "Anzeigename"),
            ("setup.admin_password", "Passwort (mind. 8 Zeichen)"),
            ("setup.admin_create", "Administrator erstellen"),
            ("setup.admin_exists_prefix", "Dieser Arbeitsbereich hat bereits "),
            (
                "setup.admin_exists_signed_in",
                " Benutzer; Sie sind angemeldet und können mit der Datenbank fortfahren.",
            ),
            (
                "setup.admin_exists_signed_out",
                " Benutzer; ein zweiter Bootstrap ist nicht erlaubt. Bitte melden Sie sich an.",
            ),
            ("setup.db_heading", "2. Datenbankverbindung"),
            (
                "setup.db_intro",
                "„Testen“ öffnet einen Pool und führt eine echte Abfrage aus. „Aktivieren“ tauscht das Live-Backend aller CRUD-Handler; bei Fehlern wird der vorherige Zustand wiederhergestellt.",
            ),
            ("setup.db_test", "Testen"),
            ("setup.db_activate", "Aktivieren"),
            ("setup.db_active", "aktiv"),
            ("setup.db_not_tested", "nicht getestet"),
            ("setup.db_connected", "verbunden · {latency}ms · {rows} Zeilen"),
            ("setup.db_error", "Fehler: {error}"),
            ("setup.roles_heading", "3. Rollen & Berechtigungen"),
            (
                "setup.roles_intro",
                "Die Berechtigung stammt aus der serverseitigen Sitzungsrolle, nicht aus einem Request-Header.",
            ),
            ("setup.roles_col_role", "Rolle"),
            ("setup.roles_col_read", "Lesen"),
            ("setup.roles_col_create", "Erstellen"),
            ("setup.roles_col_edit", "Bearbeiten"),
            ("setup.roles_col_delete", "Löschen"),
            ("setup.roles_col_audit", "Audit-Protokoll"),
            (
                "setup.roles_signed_in",
                "Sie sind angemeldet; Rollenänderungen gelten ab der nächsten Anfrage.",
            ),
            (
                "setup.roles_signed_out",
                "Melden Sie sich als Administrator an, um Benutzer zu verwalten.",
            ),
            ("setup.seed_heading", "4. Beispieldaten"),
            (
                "setup.seed_intro",
                "Das Befüllen baut den In-Memory-Speicher neu auf. Null erzeugt einen leeren Arbeitsbereich; der Server begrenzt auf die verfügbare Menge.",
            ),
            ("setup.seed_rows_label", "Zeilen pro Ressource"),
            ("setup.seed_apply", "Daten anlegen"),
            ("setup.seed_counts", "{rows} Zeilen · {available} verfügbar"),
            // Settings, translatable fields, audit & revisions
            ("settings.locale", "Sprache"),
            ("translatable.placeholder", "Wert auf {locale} eingeben…"),
            ("translatable.copy_from", "Von {locale} kopieren"),
            ("translatable.tablist_label", "Feldübersetzungen"),
            ("audit.title", "Sicherheits- & Aktivitätsprotokoll"),
            (
                "audit.description",
                "Echtzeit-Protokoll von Änderungen und RBAC-Prüfungen.",
            ),
            ("audit.recorded_events", "{count} Einträge"),
            ("revisions.title", "Änderungsverlauf & Feld-Diffs"),
            ("revisions.versions", "{count} Versionen"),
            (
                "revisions.empty",
                "Noch keine Revisionen vorhanden. Bearbeiten Sie ein Feld, um einen Diff zu erzeugen.",
            ),
            ("editor.markdown", "Markdown"),
            ("editor.markdown_placeholder", "Markdown eingeben…"),
            ("editor.json", "JSON"),
            ("editor.json_placeholder", "Gültiges JSON eingeben…"),
            ("editor.edit", "Bearbeiten"),
            ("editor.preview", "Vorschau"),
            ("editor.split", "Geteilt"),
            ("editor.bold", "Fett"),
            ("editor.italic", "Kursiv"),
            ("editor.link", "Link"),
            ("editor.heading", "Überschrift"),
            ("editor.list", "Liste"),
            ("editor.code", "Code"),
            ("editor.mode", "Editor-Modus"),
            ("editor.json_valid", "Gültiges JSON"),
            ("editor.json_required", "JSON ist erforderlich"),
            ("editor.json_invalid", "Ungültiges JSON: {error}"),
        ],
        Locale::FrFr => &[
            // Core original 15 keys
            ("action.save", "Enregistrer"),
            ("action.cancel", "Annuler"),
            ("action.delete", "Supprimer"),
            ("action.create", "Créer"),
            ("action.import", "Importer"),
            ("action.export", "Exporter"),
            ("nav.dashboard", "Tableau de bord"),
            ("nav.settings", "Paramètres"),
            ("state.loading", "Chargement"),
            ("state.empty", "Aucun résultat"),
            ("state.error", "Une erreur est survenue"),
            ("setup.database", "Base de données"),
            ("setup.admin", "Administrateur"),
            ("setup.roles", "Rôles"),
            ("setup.seed", "Données d'exemple"),
            // Actions
            ("action.close", "Fermer"),
            ("action.close_esc", "Fermer (Échap)"),
            ("action.confirm", "Confirmer"),
            ("action.retry", "Réessayer"),
            ("action.retry_request", "Relancer la requête"),
            ("action.retrying", "Nouvelle tentative…"),
            ("action.refresh", "Actualiser"),
            ("action.refetch", "Recharger depuis le fournisseur"),
            ("action.clear", "Effacer"),
            ("action.reset_filters", "Réinitialiser les filtres"),
            ("action.apply", "Appliquer"),
            ("action.add", "Ajouter"),
            ("action.quick_edit", "Modifier"),
            ("action.discard", "Ignorer"),
            ("action.discard_changes", "Ignorer les modifications"),
            ("action.discard_and_leave", "Ignorer et quitter"),
            ("action.stay", "Rester"),
            ("action.keep_editing", "Continuer l'édition"),
            ("action.leave_without_saving", "Quitter sans enregistrer"),
            ("action.save_changes", "Enregistrer"),
            ("action.saving", "Enregistrement…"),
            ("action.working", "En cours…"),
            ("action.undo", "Annuler"),
            ("action.redo", "Rétablir"),
            ("action.back", "Retour"),
            ("action.next", "Suivant"),
            ("action.finish", "Terminer"),
            ("action.skip", "Passer"),
            ("tour.step_progress", "Étape {current} sur {total}"),
            (
                "tour.target_missing",
                "L'élément mis en surbrillance n'est pas disponible pour le moment ; cette étape s'affiche au centre.",
            ),
            ("action.previous_step", "Étape précédente"),
            ("action.continue", "Continuer"),
            ("action.complete_save", "Terminer et enregistrer"),
            ("action.sign_in", "Se connecter"),
            ("action.sign_out", "Se déconnecter"),
            ("action.back_to_dashboard", "Retour au tableau de bord"),
            ("action.open_commands", "Ouvrir ⌘K"),
            ("action.restore", "Restaurer"),
            ("action.purge", "Purger"),
            ("action.permanently_delete", "Supprimer définitivement"),
            ("action.move_to_bin", "Mettre à la corbeille"),
            ("action.empty_bin", "Vider la corbeille"),
            ("action.purge_shown", "Purger {count} affichés"),
            ("action.purge_page", "Purger {count} éléments sur cette page"),
            ("action.purge_search_results", "Purger {count} résultats de recherche"),
            ("action.import_file", "Importer un fichier"),
            ("action.export_all", "Tout exporter"),
            ("action.export_csv", "CSV / Excel"),
            ("action.export_json", "JSON"),
            ("action.delete_selected", "Supprimer la sélection"),
            ("action.delete_admin_only", "Supprimer (Admin)"),
            ("action.clear_log", "Vider le journal"),
            ("action.clear_selection", "Effacer la sélection (Échap)"),
            ("action.select_rows", "Sélectionner {count} lignes"),
            ("action.collapse_all", "Tout réduire"),
            ("action.today", "Aujourd'hui"),
            ("action.previous_month", "Mois précédent"),
            ("action.next_month", "Mois suivant"),
            ("action.revert_to_version", "Revenir à v{version}"),
            ("action.reconnect", "Reconnecter"),
            ("action.reconnecting", "Reconnexion…"),
            // Navigation & shell
            ("nav.setup", "Configuration"),
            ("nav.resources", "Ressources"),
            ("nav.workspace", "Espace de travail"),
            ("nav.menu", "Menu"),
            ("nav.breadcrumb", "Fil d'Ariane"),
            ("breadcrumb.create", "Créer"),
            ("breadcrumb.edit", "Modifier"),
            ("breadcrumb.show", "Afficher"),
            ("shell.quick_actions", "Actions rapides…"),
            ("shell.theme", "Thème"),
            ("shell.role", "Rôle :"),
            ("shell.audit_log", "Journal d'audit"),
            ("shell.language", "Langue"),
            ("shell.switch_language", "Changer de langue"),
            // ResourcePage & views
            (
                "resource.subtitle",
                "Cache SWR, mutations optimistes et édition en ligne sur un jeu de données virtualisé.",
            ),
            (
                "resource.filter_placeholder",
                "Filtrer {resource}… (ex. status:Active)",
            ),
            ("resource.loading_badge", "Chargement…"),
            ("resource.revalidating_badge", "Revalidation SWR"),
            ("resource.readonly_badge", "Rôle en lecture seule"),
            ("resource.loading_rows", "Chargement des lignes…"),
            (
                "resource.row_summary",
                "{filtered} sur {total} lignes • {selected} sélectionnée(s)",
            ),
            ("resource.view_menu", "Affichage"),
            ("resource.row_density", "Densité"),
            ("resource.columns", "Colonnes"),
            ("resource.footer_totals", "Totaux de pied"),
            ("resource.move_left", "Déplacer à gauche"),
            ("resource.move_right", "Déplacer à droite"),
            ("resource.pin_left", "Épingler à gauche"),
            ("resource.unpin_left", "Détacher"),
            ("resource.tab_fields", "Champs"),
            ("resource.tab_history", "Historique"),
            (
                "resource.footer_hints",
                "Double-cliquez pour modifier • ⌘K commandes • ⌘Z annuler • ⌘⇧Z rétablir",
            ),
            ("resource.bulk_set", "Définir"),
            ("resource.bulk_selected", "{count} sélectionnée(s)"),
            ("resource.bulk_apply_fast", "Appliquer (0ms)"),
            ("resource.refreshing_short", "Actualisation…"),
            ("resource.reload_required", "Rechargement requis"),
            ("resource.edit_title", "Modifier {resource}"),
            (
                "resource.edit_description",
                "Chaque modification est validée, auditée et appliquée de manière optimiste.",
            ),
            (
                "resource.draft_found",
                "Brouillon non enregistré trouvé. Restaurez-le ou ignorez-le pour conserver l'enregistrement actuel.",
            ),
            (
                "resource.draft_found_at",
                "Brouillon non enregistré trouvé (enregistré à {saved_at}). Restaurez-le ou ignorez-le pour conserver l'enregistrement actuel.",
            ),
            (
                "resource.unsaved_title",
                "Ignorer les modifications non enregistrées ?",
            ),
            (
                "resource.unsaved_default_description",
                "Vous avez des modifications non enregistrées. Quitter sans enregistrer ?",
            ),
            (
                "resource.unsaved_form_description",
                "Ce formulaire contient des modifications non enregistrées. Ignorer et continuer ?",
            ),
            ("view.grid", "Grille"),
            ("view.kanban", "Kanban"),
            ("view.tree", "Arbre"),
            ("view.calendar", "Calendrier"),
            ("view.all_records", "Tous"),
            ("view.save_current", "+ Enregistrer la vue"),
            ("view.preset_name_placeholder", "Nom de la vue…"),
            ("view.delete_view", "Supprimer la vue"),
            ("density.compact", "Compacte"),
            ("density.standard", "Standard"),
            ("density.comfortable", "Confortable"),
            ("filter.add", "+ Filtre"),
            ("filter.field_aria", "Champ à filtrer"),
            ("filter.value_aria", "Valeur du filtre"),
            ("filter.value_placeholder", "Valeur"),
            ("filter.remove", "Supprimer ce filtre"),
            // Recycle bin
            ("trash.button", "Corbeille"),
            ("trash.button_count", "Corbeille ({count})"),
            ("trash.open_title", "Ouvrir la corbeille"),
            ("trash.title", "Corbeille – {resource}"),
            (
                "trash.description",
                "Restaurez les enregistrements supprimés ou purgez-les définitivement.",
            ),
            ("trash.refresh_title", "Actualiser la corbeille"),
            ("trash.showing_of", "{loaded} sur {total} affichés"),
            ("trash.count_one", "{count} élément"),
            ("trash.count_many", "{count} éléments"),
            (
                "trash.admin_required",
                "Des droits d'administrateur sont requis pour consulter ou gérer la corbeille.",
            ),
            ("trash.loading", "Chargement de la corbeille…"),
            (
                "trash.empty",
                "La corbeille est vide. Les enregistrements supprimés apparaissent ici et peuvent être restaurés ou purgés.",
            ),
            ("trash.soft_deleted", "Dans la corbeille"),
            ("trash.deleted_at", "Supprimé le {timestamp}"),
            ("trash.refreshing", "Actualisation de la corbeille…"),
            (
                "trash.stale",
                "La corbeille n'est plus à jour — actualisez avant de modifier.",
            ),
            (
                "trash.confirm_move_title",
                "Mettre {resource} à la corbeille ?",
            ),
            (
                "trash.confirm_delete_title",
                "Supprimer les {resource} sélectionnés ?",
            ),
            (
                "trash.confirm_move_desc_one",
                "Déplace {count} élément de {resource} vers la corbeille. Vous pourrez le restaurer ou appuyer sur ⌘Z.",
            ),
            (
                "trash.confirm_move_desc_many",
                "Déplace {count} éléments de {resource} vers la corbeille. Vous pourrez les restaurer ou appuyer sur ⌘Z.",
            ),
            (
                "trash.confirm_delete_desc_one",
                "Supprime définitivement {count} élément sélectionné de {resource}. Cette action est irréversible.",
            ),
            (
                "trash.confirm_delete_desc_many",
                "Supprime définitivement {count} éléments sélectionnés de {resource}. Cette action est irréversible.",
            ),
            (
                "trash.confirm_purge_title",
                "Supprimer définitivement de la corbeille ?",
            ),
            (
                "trash.confirm_purge_single",
                "Supprime définitivement l'élément #{id} de {resource}. Cette action est irréversible.",
            ),
            (
                "trash.confirm_purge_many_one",
                "Supprime définitivement {count} élément de la corbeille. Cette action est irréversible.",
            ),
            (
                "trash.confirm_purge_many",
                "Supprime définitivement {count} éléments de la corbeille. Cette action est irréversible.",
            ),
            (
                "trash.confirm_purge_truncated_one",
                "Supprime définitivement uniquement le {count} élément actuellement chargé de la corbeille.",
            ),
            (
                "trash.confirm_purge_truncated",
                "Supprime définitivement uniquement les {count} éléments actuellement chargés de la corbeille.",
            ),
            ("trash.search_placeholder", "Rechercher des éléments supprimés…"),
            ("trash.range", "{start}–{end} sur {total}"),
            ("trash.page", "Page {page} sur {pages}"),
            ("trash.previous_page", "Page précédente"),
            ("trash.next_page", "Page suivante"),
            ("trash.empty_search", "Aucun élément supprimé ne correspond à votre recherche."),
            ("trash.confirm_purge_page_one", "Supprime définitivement uniquement le {count} élément de la page actuelle de la corbeille. Cette action est irréversible."),
            ("trash.confirm_purge_page", "Supprime définitivement uniquement les {count} éléments de la page actuelle de la corbeille. Cette action est irréversible."),
            ("trash.confirm_purge_search_one", "Supprime définitivement uniquement le {count} élément correspondant à la recherche actuelle dans la corbeille. Cette action est irréversible."),
            ("trash.confirm_purge_search", "Supprime définitivement uniquement les {count} éléments correspondant à la recherche actuelle dans la corbeille. Cette action est irréversible."),
            // Grids & aggregations
            ("grid.total_rows", "LIGNES TOTALES :"),
            ("grid.dom_rows", "LIGNES DOM :"),
            ("grid.window", "FENÊTRE :"),
            ("grid.tree_nodes", "NŒUDS :"),
            ("grid.visible", "VISIBLES :"),
            ("grid.selected_suffix", "sélectionnée(s)"),
            ("grid.loading_records", "Chargement…"),
            (
                "grid.loading_provider",
                "Chargement des données depuis le fournisseur…",
            ),
            ("grid.empty_matching", "Aucun enregistrement correspondant."),
            ("grid.empty_tree", "Aucun nœud trouvé."),
            (
                "grid.virtualized_hint",
                "défilement virtualisé · hauteur {height}px",
            ),
            (
                "grid.sort_hint",
                "Cliquer pour trier · Maj+clic pour un tri secondaire",
            ),
            ("grid.resize_hint", "Glisser pour redimensionner"),
            ("grid.expand_hint", "Afficher tous les champs"),
            ("grid.masked_hint", "Masqué par RBAC au niveau du champ"),
            ("grid.actions", "Actions"),
            ("grid.aggregates", "agrégats"),
            ("grid.no_aggregate_values", "Aucune valeur à agréger"),
            ("agg.none", "Aucun"),
            ("agg.count", "Nombre"),
            ("agg.sum", "Somme"),
            ("agg.average", "Moyenne"),
            ("agg.min", "Min"),
            ("agg.max", "Max"),
            ("agg.median", "Médiane"),
            ("agg.unique", "Valeurs uniques"),
            // Lifecycle states
            ("state.empty_title", "Aucun(e) {resource} pour le moment"),
            (
                "state.empty_subtitle",
                "Il n'y a pas encore de {resource} dans cet espace de travail.",
            ),
            (
                "state.empty_subtitle_drop",
                "Aucun(e) {resource} pour le moment. Déposez un fichier {extensions} ici ou utilisez une action ci-dessous.",
            ),
            ("state.empty_create_first", "+ Créer le premier {resource}"),
            ("state.empty_seed", "Générer {count} lignes d'exemple"),
            ("state.empty_drop_prefix", "Déposez"),
            ("state.empty_drop_suffix", "ici pour ouvrir l'import"),
            (
                "state.filtered_no_query",
                "Aucun enregistrement ne correspond à vos filtres.",
            ),
            ("state.filtered_with_query_prefix", "Aucun résultat pour "),
            ("state.not_found_badge", "404 · Introuvable"),
            ("state.not_found_title", "Ressource ou page introuvable"),
            ("state.not_found_resource", "Ressource introuvable"),
            ("state.not_found_prefix", "Impossible de trouver "),
            (
                "state.not_found_suffix",
                ". L'élément a peut-être été supprimé ou renommé.",
            ),
            ("state.unauthorized_badge", "401 · Connexion requise"),
            ("state.unauthorized_title", "Authentification requise"),
            (
                "state.unauthorized_body",
                "Votre session est absente ou expirée. Connectez-vous pour continuer.",
            ),
            ("state.forbidden_badge", "403 · Accès refusé"),
            (
                "state.forbidden_title",
                "Vous n'avez pas l'autorisation de consulter cette vue",
            ),
            ("state.forbidden_short", "Accès refusé"),
            (
                "state.offline_default",
                "Vous semblez hors ligne. Les modifications pourraient ne pas être synchronisées avant le retour du réseau.",
            ),
            ("state.error_badge", "Erreur"),
            (
                "state.error_load_title",
                "Impossible de charger les enregistrements",
            ),
            (
                "state.error_refresh_title",
                "Impossible d'actualiser les enregistrements",
            ),
            ("state.error_network", "Erreur réseau"),
            (
                "state.checking_auth",
                "Vérification du mode d'authentification…",
            ),
            (
                "state.backend_offline",
                "Backend REST Axum inaccessible — bascule en mémoire active.",
            ),
            // Setup wizard
            ("setup.title", "Configuration de l'espace"),
            (
                "setup.subtitle",
                "Chaque étape appelle le serveur ; rien ici n'est un aperçu local.",
            ),
            ("setup.refresh_status", "Actualiser le statut"),
            ("setup.admin_heading", "1. Premier administrateur"),
            (
                "setup.admin_dev_mode",
                "Ce serveur fonctionne en mode en-tête de développement : il fait confiance à x-admin-role et n'a pas de base d'utilisateurs. Lancez-le avec secure_auth (ou with_auth_service) pour de vrais comptes.",
            ),
            (
                "setup.admin_intro",
                "Aucun administrateur n'existe encore. Cela crée un compte avec mot de passe Argon2id et un cookie de session HttpOnly.",
            ),
            ("setup.admin_email", "E-mail"),
            ("setup.admin_display_name", "Nom affiché"),
            ("setup.admin_password", "Mot de passe (8+ caractères)"),
            ("setup.admin_create", "Créer l'administrateur"),
            ("setup.admin_exists_prefix", "Cet espace compte déjà "),
            (
                "setup.admin_exists_signed_in",
                " utilisateur(s) ; vous êtes connecté et pouvez continuer.",
            ),
            (
                "setup.admin_exists_signed_out",
                " utilisateur(s) ; le serveur refuse un second bootstrap. Connectez-vous depuis l'écran de connexion.",
            ),
            ("setup.db_heading", "2. Connexion base de données"),
            (
                "setup.db_intro",
                "« Tester » ouvre un pool et exécute une vraie requête. « Activer » bascule le backend actif ; en cas d'échec, l'ancien backend est restauré.",
            ),
            ("setup.db_test", "Tester"),
            ("setup.db_activate", "Activer"),
            ("setup.db_active", "actif"),
            ("setup.db_not_tested", "non testé"),
            ("setup.db_connected", "connecté · {latency}ms · {rows} lignes"),
            ("setup.db_error", "erreur : {error}"),
            ("setup.roles_heading", "3. Rôles et permissions"),
            (
                "setup.roles_intro",
                "L'autorisation provient du rôle de session côté serveur, et non d'un en-tête de requête.",
            ),
            ("setup.roles_col_role", "Rôle"),
            ("setup.roles_col_read", "Lecture"),
            ("setup.roles_col_create", "Création"),
            ("setup.roles_col_edit", "Édition"),
            ("setup.roles_col_delete", "Suppression"),
            ("setup.roles_col_audit", "Audit"),
            (
                "setup.roles_signed_in",
                "Vous êtes connecté ; les changements de rôle prennent effet à la prochaine requête.",
            ),
            (
                "setup.roles_signed_out",
                "Connectez-vous en tant qu'administrateur pour gérer les utilisateurs.",
            ),
            ("setup.seed_heading", "4. Données d'exemple"),
            (
                "setup.seed_intro",
                "Le remplissage reconstruit le stockage en mémoire. Zéro crée un espace vide ; le serveur limite au volume fourni.",
            ),
            ("setup.seed_rows_label", "Lignes à conserver par ressource"),
            ("setup.seed_apply", "Appliquer"),
            ("setup.seed_counts", "{rows} lignes · {available} disponibles"),
            // Settings, translatable fields, audit & revisions
            ("settings.locale", "Langue"),
            ("translatable.placeholder", "Saisir la valeur en {locale}…"),
            ("translatable.copy_from", "Copier depuis {locale}"),
            ("translatable.tablist_label", "Traductions du champ"),
            ("audit.title", "Journal de sécurité et d'activité"),
            (
                "audit.description",
                "Registre en temps réel des mutations et contrôles RBAC.",
            ),
            ("audit.recorded_events", "{count} événements enregistrés"),
            ("revisions.title", "Historique des révisions et diffs"),
            ("revisions.versions", "{count} versions"),
            (
                "revisions.empty",
                "Aucune révision enregistrée pour le moment. Modifiez un champ pour générer un diff.",
            ),
            ("editor.markdown", "Markdown"),
            ("editor.markdown_placeholder", "Saisir du Markdown…"),
            ("editor.json", "JSON"),
            ("editor.json_placeholder", "Saisir un JSON valide…"),
            ("editor.edit", "Modifier"),
            ("editor.preview", "Aperçu"),
            ("editor.split", "Fractionné"),
            ("editor.bold", "Gras"),
            ("editor.italic", "Italique"),
            ("editor.link", "Lien"),
            ("editor.heading", "Titre"),
            ("editor.list", "Liste"),
            ("editor.code", "Code"),
            ("editor.mode", "Mode d'édition"),
            ("editor.json_valid", "JSON valide"),
            ("editor.json_required", "JSON requis"),
            ("editor.json_invalid", "JSON invalide : {error}"),
        ],
        Locale::EsEs => &[
            // Core original 15 keys
            ("action.save", "Guardar"),
            ("action.cancel", "Cancelar"),
            ("action.delete", "Eliminar"),
            ("action.create", "Crear"),
            ("action.import", "Importar"),
            ("action.export", "Exportar"),
            ("nav.dashboard", "Panel"),
            ("nav.settings", "Ajustes"),
            ("state.loading", "Cargando"),
            ("state.empty", "Sin resultados"),
            ("state.error", "Algo salió mal"),
            ("setup.database", "Base de datos"),
            ("setup.admin", "Administrador"),
            ("setup.roles", "Roles"),
            ("setup.seed", "Datos de ejemplo"),
            // Actions
            ("action.close", "Cerrar"),
            ("action.close_esc", "Cerrar (Esc)"),
            ("action.confirm", "Confirmar"),
            ("action.retry", "Reintentar"),
            ("action.retry_request", "Reintentar solicitud"),
            ("action.retrying", "Reintentando…"),
            ("action.refresh", "Actualizar"),
            ("action.refetch", "Recargar desde el proveedor"),
            ("action.clear", "Limpiar"),
            ("action.reset_filters", "Restablecer filtros"),
            ("action.apply", "Aplicar"),
            ("action.add", "Añadir"),
            ("action.quick_edit", "Editar"),
            ("action.discard", "Descartar"),
            ("action.discard_changes", "Descartar cambios"),
            ("action.discard_and_leave", "Descartar y salir"),
            ("action.stay", "Permanecer"),
            ("action.keep_editing", "Seguir editando"),
            ("action.leave_without_saving", "Salir sin guardar"),
            ("action.save_changes", "Guardar cambios"),
            ("action.saving", "Guardando…"),
            ("action.working", "Procesando…"),
            ("action.undo", "Deshacer"),
            ("action.redo", "Rehacer"),
            ("action.back", "Atrás"),
            ("action.next", "Siguiente"),
            ("action.finish", "Finalizar"),
            ("action.skip", "Omitir"),
            ("tour.step_progress", "Paso {current} de {total}"),
            (
                "tour.target_missing",
                "El elemento resaltado no está disponible en este momento; este paso se muestra centrado.",
            ),
            ("action.previous_step", "Paso anterior"),
            ("action.continue", "Continuar"),
            ("action.complete_save", "Completar y guardar"),
            ("action.sign_in", "Iniciar sesión"),
            ("action.sign_out", "Cerrar sesión"),
            ("action.back_to_dashboard", "Volver al panel"),
            ("action.open_commands", "Abrir ⌘K"),
            ("action.restore", "Restaurar"),
            ("action.purge", "Purgar"),
            ("action.permanently_delete", "Eliminar permanentemente"),
            ("action.move_to_bin", "Mover a la papelera"),
            ("action.empty_bin", "Vaciar papelera"),
            ("action.purge_shown", "Purgar {count} mostrados"),
            ("action.purge_page", "Purgar {count} registros de esta página"),
            ("action.purge_search_results", "Purgar {count} resultados de búsqueda"),
            ("action.import_file", "Importar archivo"),
            ("action.export_all", "Exportar todo"),
            ("action.export_csv", "CSV / Excel"),
            ("action.export_json", "JSON"),
            ("action.delete_selected", "Eliminar selección"),
            ("action.delete_admin_only", "Eliminar (Admin)"),
            ("action.clear_log", "Limpiar registro"),
            ("action.clear_selection", "Limpiar selección (Esc)"),
            ("action.select_rows", "Seleccionar {count} filas"),
            ("action.collapse_all", "Contraer todo"),
            ("action.today", "Hoy"),
            ("action.previous_month", "Mes anterior"),
            ("action.next_month", "Mes siguiente"),
            ("action.revert_to_version", "Revertir a v{version}"),
            ("action.reconnect", "Reconectar"),
            ("action.reconnecting", "Reconectando…"),
            // Navigation & shell
            ("nav.setup", "Configuración"),
            ("nav.resources", "Recursos"),
            ("nav.workspace", "Espacio de trabajo"),
            ("nav.menu", "Menú"),
            ("nav.breadcrumb", "Ruta de navegación"),
            ("breadcrumb.create", "Crear"),
            ("breadcrumb.edit", "Editar"),
            ("breadcrumb.show", "Ver"),
            ("shell.quick_actions", "Acciones rápidas…"),
            ("shell.theme", "Tema"),
            ("shell.role", "Rol:"),
            ("shell.audit_log", "Auditoría"),
            ("shell.language", "Idioma"),
            ("shell.switch_language", "Cambiar idioma"),
            // ResourcePage & views
            (
                "resource.subtitle",
                "Caché SWR, mutaciones optimistas y edición en línea sobre un conjunto virtualizado.",
            ),
            (
                "resource.filter_placeholder",
                "Filtrar {resource}… (p. ej. status:Active)",
            ),
            ("resource.loading_badge", "Cargando…"),
            ("resource.revalidating_badge", "Revalidando SWR"),
            ("resource.readonly_badge", "Rol de solo lectura"),
            ("resource.loading_rows", "Cargando filas…"),
            (
                "resource.row_summary",
                "{filtered} de {total} filas • {selected} seleccionadas",
            ),
            ("resource.view_menu", "Vista"),
            ("resource.row_density", "Densidad"),
            ("resource.columns", "Columnas"),
            ("resource.footer_totals", "Totales al pie"),
            ("resource.move_left", "Mover a la izquierda"),
            ("resource.move_right", "Mover a la derecha"),
            ("resource.pin_left", "Fijar a la izquierda"),
            ("resource.unpin_left", "Desfijar"),
            ("resource.tab_fields", "Campos"),
            ("resource.tab_history", "Historial"),
            (
                "resource.footer_hints",
                "Doble clic para editar • ⌘K comandos • ⌘Z deshacer • ⌘⇧Z rehacer",
            ),
            ("resource.bulk_set", "Asignar"),
            ("resource.bulk_selected", "{count} seleccionadas"),
            ("resource.bulk_apply_fast", "Aplicar (0ms)"),
            ("resource.refreshing_short", "Actualizando…"),
            ("resource.reload_required", "Recarga necesaria"),
            ("resource.edit_title", "Editar {resource}"),
            (
                "resource.edit_description",
                "Cada cambio se valida, audita y aplica de forma optimista.",
            ),
            (
                "resource.draft_found",
                "Se encontró un borrador sin guardar. Restáuralo o descártalo para mantener el registro actual.",
            ),
            (
                "resource.draft_found_at",
                "Se encontró un borrador sin guardar (guardado a las {saved_at}). Restáuralo o descártalo para mantener el registro actual.",
            ),
            ("resource.unsaved_title", "¿Descartar cambios sin guardar?"),
            (
                "resource.unsaved_default_description",
                "Tienes cambios sin guardar. ¿Salir sin guardar?",
            ),
            (
                "resource.unsaved_form_description",
                "Tienes ediciones sin guardar en este formulario. ¿Descartarlas y continuar?",
            ),
            ("view.grid", "Tabla"),
            ("view.kanban", "Kanban"),
            ("view.tree", "Árbol"),
            ("view.calendar", "Calendario"),
            ("view.all_records", "Todos"),
            ("view.save_current", "+ Guardar vista"),
            ("view.preset_name_placeholder", "Nombre de la vista…"),
            ("view.delete_view", "Eliminar vista"),
            ("density.compact", "Compacta"),
            ("density.standard", "Estándar"),
            ("density.comfortable", "Cómoda"),
            ("filter.add", "+ Filtro"),
            ("filter.field_aria", "Campo de filtro"),
            ("filter.value_aria", "Valor de filtro"),
            ("filter.value_placeholder", "Valor"),
            ("filter.remove", "Quitar este filtro"),
            // Recycle bin
            ("trash.button", "Papelera"),
            ("trash.button_count", "Papelera ({count})"),
            ("trash.open_title", "Abrir papelera de reciclaje"),
            ("trash.title", "Papelera de {resource}"),
            (
                "trash.description",
                "Restaura registros eliminados o púrgalos permanentemente.",
            ),
            ("trash.refresh_title", "Actualizar papelera"),
            ("trash.showing_of", "Mostrando {loaded} de {total}"),
            ("trash.count_one", "{count} registro"),
            ("trash.count_many", "{count} registros"),
            (
                "trash.admin_required",
                "Se requieren permisos de administrador para ver o gestionar la papelera.",
            ),
            ("trash.loading", "Cargando registros eliminados…"),
            (
                "trash.empty",
                "La papelera está vacía. Los registros eliminados aparecen aquí y pueden restaurarse o purgarse.",
            ),
            ("trash.soft_deleted", "En la papelera"),
            ("trash.deleted_at", "Eliminado el {timestamp}"),
            ("trash.refreshing", "Actualizando papelera…"),
            (
                "trash.stale",
                "La papelera está desactualizada — actualiza antes de modificar.",
            ),
            ("trash.confirm_move_title", "¿Mover {resource} a la papelera?"),
            (
                "trash.confirm_delete_title",
                "¿Eliminar {resource} seleccionados?",
            ),
            (
                "trash.confirm_move_desc_one",
                "Mueve {count} registro de {resource} a la papelera. Puedes restaurarlo después o pulsar ⌘Z.",
            ),
            (
                "trash.confirm_move_desc_many",
                "Mueve {count} registros de {resource} a la papelera. Puedes restaurarlos después o pulsar ⌘Z.",
            ),
            (
                "trash.confirm_delete_desc_one",
                "Elimina permanentemente {count} registro seleccionado de {resource}. No se puede deshacer.",
            ),
            (
                "trash.confirm_delete_desc_many",
                "Elimina permanentemente {count} registros seleccionados de {resource}. No se puede deshacer.",
            ),
            (
                "trash.confirm_purge_title",
                "¿Eliminar permanentemente de la papelera?",
            ),
            (
                "trash.confirm_purge_single",
                "Elimina permanentemente el registro #{id} de {resource}. No se puede deshacer.",
            ),
            (
                "trash.confirm_purge_many_one",
                "Elimina permanentemente {count} registro de la papelera. No se puede deshacer.",
            ),
            (
                "trash.confirm_purge_many",
                "Elimina permanentemente {count} registros de la papelera. No se puede deshacer.",
            ),
            (
                "trash.confirm_purge_truncated_one",
                "Elimina permanentemente solo el {count} registro cargado actualmente de la papelera.",
            ),
            (
                "trash.confirm_purge_truncated",
                "Elimina permanentemente solo los {count} registros cargados actualmente de la papelera.",
            ),
            ("trash.search_placeholder", "Buscar registros eliminados…"),
            ("trash.range", "{start}–{end} de {total}"),
            ("trash.page", "Página {page} de {pages}"),
            ("trash.previous_page", "Página anterior"),
            ("trash.next_page", "Página siguiente"),
            ("trash.empty_search", "Ningún registro eliminado coincide con tu búsqueda."),
            ("trash.confirm_purge_page_one", "Elimina permanentemente solo el {count} registro de la página actual de la papelera. No se puede deshacer."),
            ("trash.confirm_purge_page", "Elimina permanentemente solo los {count} registros de la página actual de la papelera. No se puede deshacer."),
            ("trash.confirm_purge_search_one", "Elimina permanentemente solo el {count} registro que coincide con la búsqueda actual de la papelera. No se puede deshacer."),
            ("trash.confirm_purge_search", "Elimina permanentemente solo los {count} registros que coinciden con la búsqueda actual de la papelera. No se puede deshacer."),
            // Grids & aggregations
            ("grid.total_rows", "FILAS TOTALES:"),
            ("grid.dom_rows", "FILAS DOM:"),
            ("grid.window", "VENTANA:"),
            ("grid.tree_nodes", "NODOS:"),
            ("grid.visible", "VISIBLES:"),
            ("grid.selected_suffix", "seleccionadas"),
            ("grid.loading_records", "Cargando registros…"),
            (
                "grid.loading_provider",
                "Cargando registros desde el proveedor…",
            ),
            ("grid.empty_matching", "No se encontraron registros."),
            ("grid.empty_tree", "No se encontraron nodos."),
            (
                "grid.virtualized_hint",
                "desplazamiento virtualizado · altura {height}px",
            ),
            (
                "grid.sort_hint",
                "Clic para ordenar · Shift+clic para orden secundario",
            ),
            ("grid.resize_hint", "Arrastra para redimensionar"),
            ("grid.expand_hint", "Mostrar todos los campos"),
            ("grid.masked_hint", "Oculto por RBAC a nivel de campo"),
            ("grid.actions", "Acciones"),
            ("grid.aggregates", "agregados"),
            ("grid.no_aggregate_values", "Sin valores para agregar"),
            ("agg.none", "Ninguno"),
            ("agg.count", "Conteo"),
            ("agg.sum", "Suma"),
            ("agg.average", "Promedio"),
            ("agg.min", "Mín"),
            ("agg.max", "Máx"),
            ("agg.median", "Mediana"),
            ("agg.unique", "Valores únicos"),
            // Lifecycle states
            ("state.empty_title", "Aún no hay {resource}"),
            (
                "state.empty_subtitle",
                "Todavía no hay {resource} en este espacio de trabajo.",
            ),
            (
                "state.empty_subtitle_drop",
                "Aún no hay {resource}. Suelta un archivo {extensions} aquí o usa una acción abajo para empezar.",
            ),
            ("state.empty_create_first", "+ Crear primer {resource}"),
            ("state.empty_seed", "Cargar {count} filas de ejemplo"),
            ("state.empty_drop_prefix", "Suelta"),
            ("state.empty_drop_suffix", "aquí para abrir el importador"),
            (
                "state.filtered_no_query",
                "Ningún registro coincide con los filtros actuales.",
            ),
            ("state.filtered_with_query_prefix", "Sin registros para "),
            ("state.not_found_badge", "404 · No encontrado"),
            ("state.not_found_title", "Recurso o página no encontrados"),
            ("state.not_found_resource", "Recurso no encontrado"),
            ("state.not_found_prefix", "No encontramos "),
            (
                "state.not_found_suffix",
                ". Puede que haya sido eliminado o renombrado.",
            ),
            ("state.unauthorized_badge", "401 · Inicio de sesión requerido"),
            ("state.unauthorized_title", "Autenticación requerida"),
            (
                "state.unauthorized_body",
                "Tu sesión falta o ha expirado. Inicia sesión para continuar.",
            ),
            ("state.forbidden_badge", "403 · Acceso denegado"),
            (
                "state.forbidden_title",
                "No tienes permiso para ver esto",
            ),
            ("state.forbidden_short", "Acceso denegado"),
            (
                "state.offline_default",
                "Parece que estás sin conexión. Los cambios pueden no sincronizarse hasta recuperar la red.",
            ),
            ("state.error_badge", "Error"),
            (
                "state.error_load_title",
                "No se pudieron cargar los registros",
            ),
            (
                "state.error_refresh_title",
                "No se pudieron actualizar los registros",
            ),
            ("state.error_network", "Error de red"),
            (
                "state.checking_auth",
                "Comprobando el modo de autenticación…",
            ),
            (
                "state.backend_offline",
                "Backend REST de Axum inaccesible — usando respaldo en memoria.",
            ),
            // Setup wizard
            ("setup.title", "Configuración del espacio"),
            (
                "setup.subtitle",
                "Cada paso llama al servidor; nada aquí es una vista previa local.",
            ),
            ("setup.refresh_status", "Actualizar estado"),
            ("setup.admin_heading", "1. Primer administrador"),
            (
                "setup.admin_dev_mode",
                "Este servidor funciona en modo cabecera de desarrollo: confía en x-admin-role y no tiene almacén de usuarios. Inícialo con secure_auth (o with_auth_service) para cuentas reales.",
            ),
            (
                "setup.admin_intro",
                "Aún no existe ningún administrador. Esto crea uno con contraseña Argon2id y te inicia sesión con una cookie HttpOnly.",
            ),
            ("setup.admin_email", "Correo electrónico"),
            ("setup.admin_display_name", "Nombre visible"),
            ("setup.admin_password", "Contraseña (8+ caracteres)"),
            ("setup.admin_create", "Crear administrador"),
            ("setup.admin_exists_prefix", "Este espacio ya tiene "),
            (
                "setup.admin_exists_signed_in",
                " usuario(s); has iniciado sesión y puedes continuar con la base de datos.",
            ),
            (
                "setup.admin_exists_signed_out",
                " usuario(s); el servidor rechaza un segundo arranque. Inicia sesión desde la pantalla de acceso.",
            ),
            ("setup.db_heading", "2. Conexión a la base de datos"),
            (
                "setup.db_intro",
                "«Probar» abre un pool y ejecuta una consulta real. «Activar» cambia el backend activo; si falla, se restaura el anterior.",
            ),
            ("setup.db_test", "Probar"),
            ("setup.db_activate", "Activar"),
            ("setup.db_active", "activo"),
            ("setup.db_not_tested", "sin probar"),
            ("setup.db_connected", "conectado · {latency}ms · {rows} filas"),
            ("setup.db_error", "error: {error}"),
            ("setup.roles_heading", "3. Roles y permisos"),
            (
                "setup.roles_intro",
                "La autorización se deriva del rol de sesión en el servidor, no de una cabecera.",
            ),
            ("setup.roles_col_role", "Rol"),
            ("setup.roles_col_read", "Leer"),
            ("setup.roles_col_create", "Crear"),
            ("setup.roles_col_edit", "Editar"),
            ("setup.roles_col_delete", "Eliminar"),
            ("setup.roles_col_audit", "Auditoría"),
            (
                "setup.roles_signed_in",
                "Has iniciado sesión; los cambios de rol se aplican en la siguiente solicitud.",
            ),
            (
                "setup.roles_signed_out",
                "Inicia sesión como administrador para gestionar usuarios.",
            ),
            ("setup.seed_heading", "4. Datos de ejemplo"),
            (
                "setup.seed_intro",
                "La carga reconstruye el almacén en memoria. Cero genera un espacio vacío; el servidor limita al conjunto disponible.",
            ),
            ("setup.seed_rows_label", "Filas a mantener por recurso"),
            ("setup.seed_apply", "Aplicar datos"),
            ("setup.seed_counts", "{rows} filas · {available} disponibles"),
            // Settings, translatable fields, audit & revisions
            ("settings.locale", "Idioma"),
            ("translatable.placeholder", "Introduce valor en {locale}…"),
            ("translatable.copy_from", "Copiar desde {locale}"),
            ("translatable.tablist_label", "Traducciones del campo"),
            ("audit.title", "Registro de seguridad y actividad"),
            (
                "audit.description",
                "Registro en tiempo real de mutaciones y comprobaciones RBAC.",
            ),
            ("audit.recorded_events", "{count} eventos registrados"),
            ("revisions.title", "Historial de revisiones y diferencias"),
            ("revisions.versions", "{count} versiones"),
            (
                "revisions.empty",
                "Aún no hay revisiones registradas. Edita cualquier campo para generar una diferencia.",
            ),
            ("editor.markdown", "Markdown"),
            ("editor.markdown_placeholder", "Escribe Markdown…"),
            ("editor.json", "JSON"),
            ("editor.json_placeholder", "Introduce un JSON válido…"),
            ("editor.edit", "Editar"),
            ("editor.preview", "Vista previa"),
            ("editor.split", "Dividido"),
            ("editor.bold", "Negrita"),
            ("editor.italic", "Cursiva"),
            ("editor.link", "Enlace"),
            ("editor.heading", "Encabezado"),
            ("editor.list", "Lista"),
            ("editor.code", "Código"),
            ("editor.mode", "Modo del editor"),
            ("editor.json_valid", "JSON válido"),
            ("editor.json_required", "JSON obligatorio"),
            ("editor.json_invalid", "JSON no válido: {error}"),
        ],
        Locale::JaJp => &[
            // Core original 15 keys
            ("action.save", "保存"),
            ("action.cancel", "キャンセル"),
            ("action.delete", "削除"),
            ("action.create", "作成"),
            ("action.import", "インポート"),
            ("action.export", "エクスポート"),
            ("nav.dashboard", "ダッシュボード"),
            ("nav.settings", "設定"),
            ("state.loading", "読み込み中"),
            ("state.empty", "一致するレコードがありません"),
            ("state.error", "問題が発生しました"),
            ("setup.database", "データベース"),
            ("setup.admin", "管理者"),
            ("setup.roles", "ロール"),
            ("setup.seed", "サンプルデータ"),
            // Actions
            ("action.close", "閉じる"),
            ("action.close_esc", "閉じる (Esc)"),
            ("action.confirm", "確認"),
            ("action.retry", "再試行"),
            ("action.retry_request", "リクエストを再試行"),
            ("action.retrying", "再試行中…"),
            ("action.refresh", "更新"),
            ("action.refetch", "プロバイダから再取得"),
            ("action.clear", "クリア"),
            ("action.reset_filters", "フィルターをリセット"),
            ("action.apply", "適用"),
            ("action.add", "追加"),
            ("action.quick_edit", "編集"),
            ("action.discard", "破棄"),
            ("action.discard_changes", "変更を破棄"),
            ("action.discard_and_leave", "破棄して移動"),
            ("action.stay", "留まる"),
            ("action.keep_editing", "編集を続ける"),
            ("action.leave_without_saving", "保存せずに移動"),
            ("action.save_changes", "変更を保存"),
            ("action.saving", "保存中…"),
            ("action.working", "処理中…"),
            ("action.undo", "元に戻す"),
            ("action.redo", "やり直す"),
            ("action.back", "戻る"),
            ("action.next", "次へ"),
            ("action.finish", "完了"),
            ("action.skip", "スキップ"),
            ("tour.step_progress", "ステップ {current} / {total}"),
            (
                "tour.target_missing",
                "ハイライトされた要素は現在利用できません。このステップは中央に表示されます。",
            ),
            ("action.previous_step", "前のステップ"),
            ("action.continue", "次へ進む"),
            ("action.complete_save", "完了して保存"),
            ("action.sign_in", "サインイン"),
            ("action.sign_out", "サインアウト"),
            ("action.back_to_dashboard", "ダッシュボードへ戻る"),
            ("action.open_commands", "⌘K を開く"),
            ("action.restore", "復元"),
            ("action.purge", "完全削除"),
            ("action.permanently_delete", "完全に削除"),
            ("action.move_to_bin", "ゴミ箱へ移動"),
            ("action.empty_bin", "ゴミ箱を空にする"),
            ("action.purge_shown", "表示中の {count} 件を削除"),
            ("action.purge_page", "このページで {count} 件を完全に削除"),
            ("action.purge_search_results", "検索結果の {count} 件を完全に削除"),
            ("action.import_file", "ファイルをインポート"),
            ("action.export_all", "すべてエクスポート"),
            ("action.export_csv", "CSV / Excel"),
            ("action.export_json", "JSON"),
            ("action.delete_selected", "選択項目を削除"),
            ("action.delete_admin_only", "削除 (管理者)"),
            ("action.clear_log", "ログを消去"),
            ("action.clear_selection", "選択を解除 (Esc)"),
            ("action.select_rows", "{count} 行を選択"),
            ("action.collapse_all", "すべて折りたたむ"),
            ("action.today", "今日"),
            ("action.previous_month", "前の月"),
            ("action.next_month", "次の月"),
            ("action.revert_to_version", "v{version} に戻す"),
            ("action.reconnect", "再接続"),
            ("action.reconnecting", "再接続中…"),
            // Navigation & shell
            ("nav.setup", "セットアップ"),
            ("nav.resources", "リソース"),
            ("nav.workspace", "ワークスペース"),
            ("nav.menu", "メニュー"),
            ("nav.breadcrumb", "パンくずリスト"),
            ("breadcrumb.create", "作成"),
            ("breadcrumb.edit", "編集"),
            ("breadcrumb.show", "表示"),
            ("shell.quick_actions", "クイックアクション…"),
            ("shell.theme", "テーマ"),
            ("shell.role", "ロール:"),
            ("shell.audit_log", "監査ログ"),
            ("shell.language", "言語"),
            ("shell.switch_language", "言語を切り替え"),
            // ResourcePage & views
            (
                "resource.subtitle",
                "仮想化データセット上の SWR キャッシュ、楽観的更新、インライン編集。",
            ),
            (
                "resource.filter_placeholder",
                "{resource} を絞り込み… (例: status:Active)",
            ),
            ("resource.loading_badge", "読み込み中…"),
            ("resource.revalidating_badge", "SWR 再検証中"),
            ("resource.readonly_badge", "読み取り専用ロール"),
            ("resource.loading_rows", "行を読み込み中…"),
            (
                "resource.row_summary",
                "{total} 件中 {filtered} 件表示 • {selected} 件選択",
            ),
            ("resource.view_menu", "表示"),
            ("resource.row_density", "行の高さ"),
            ("resource.columns", "列"),
            ("resource.footer_totals", "フッター集計"),
            ("resource.move_left", "左へ移動"),
            ("resource.move_right", "右へ移動"),
            ("resource.pin_left", "左に固定"),
            ("resource.unpin_left", "固定を解除"),
            ("resource.tab_fields", "フィールド"),
            ("resource.tab_history", "履歴"),
            (
                "resource.footer_hints",
                "ダブルクリックで編集 • ⌘K コマンド • ⌘Z 元に戻す • ⌘⇧Z やり直す",
            ),
            ("resource.bulk_set", "設定"),
            ("resource.bulk_selected", "{count} 件選択"),
            ("resource.bulk_apply_fast", "適用 (0ms)"),
            ("resource.refreshing_short", "更新中…"),
            ("resource.reload_required", "再読み込みが必要"),
            ("resource.edit_title", "{resource} を編集"),
            (
                "resource.edit_description",
                "すべての変更は検証・監査され、楽観的に適用されます。",
            ),
            (
                "resource.draft_found",
                "未保存の下書きが見つかりました。復元するか破棄してください。",
            ),
            (
                "resource.draft_found_at",
                "未保存の下書きが見つかりました ({saved_at} 保存)。復元するか破棄してください。",
            ),
            ("resource.unsaved_title", "未保存の変更を破棄しますか？"),
            (
                "resource.unsaved_default_description",
                "未保存の変更があります。保存せずに移動しますか？",
            ),
            (
                "resource.unsaved_form_description",
                "このフォームには未保存の編集があります。破棄して続行しますか？",
            ),
            ("view.grid", "グリッド"),
            ("view.kanban", "カンバン"),
            ("view.tree", "ツリー"),
            ("view.calendar", "カレンダー"),
            ("view.all_records", "すべて"),
            ("view.save_current", "+ 現在のビューを保存"),
            ("view.preset_name_placeholder", "プリセット名…"),
            ("view.delete_view", "ビューを削除"),
            ("density.compact", "コンパクト"),
            ("density.standard", "標準"),
            ("density.comfortable", "ゆったり"),
            ("filter.add", "+ フィルター"),
            ("filter.field_aria", "フィルター項目"),
            ("filter.value_aria", "フィルター値"),
            ("filter.value_placeholder", "値"),
            ("filter.remove", "このフィルターを削除"),
            // Recycle bin
            ("trash.button", "ゴミ箱"),
            ("trash.button_count", "ゴミ箱 ({count})"),
            ("trash.open_title", "ゴミ箱を開く"),
            ("trash.title", "{resource} のゴミ箱"),
            (
                "trash.description",
                "論理削除されたレコードを復元するか、完全に削除します。",
            ),
            ("trash.refresh_title", "ゴミ箱を更新"),
            ("trash.showing_of", "{total} 件中 {loaded} 件を表示"),
            ("trash.count_one", "{count} 件"),
            ("trash.count_many", "{count} 件"),
            (
                "trash.admin_required",
                "ゴミ箱の閲覧・管理には管理者権限が必要です。",
            ),
            ("trash.loading", "削除済みレコードを読み込み中…"),
            (
                "trash.empty",
                "ゴミ箱は空です。論理削除されたレコードがここに表示され、復元または完全削除できます。",
            ),
            ("trash.soft_deleted", "論理削除済み"),
            ("trash.deleted_at", "削除日時: {timestamp}"),
            ("trash.refreshing", "ゴミ箱を更新中…"),
            (
                "trash.stale",
                "ゴミ箱が最新ではありません — 操作前に更新してください。",
            ),
            ("trash.confirm_move_title", "{resource} をゴミ箱へ移動しますか？"),
            ("trash.confirm_delete_title", "選択した {resource} を削除しますか？"),
            (
                "trash.confirm_move_desc_one",
                "{resource} の {count} 件をゴミ箱へ移動します。後で復元するか ⌘Z で元に戻せます。",
            ),
            (
                "trash.confirm_move_desc_many",
                "{resource} の {count} 件をゴミ箱へ移動します。後で復元するか ⌘Z で元に戻せます。",
            ),
            (
                "trash.confirm_delete_desc_one",
                "{resource} の選択した {count} 件を完全に削除します。元に戻せません。",
            ),
            (
                "trash.confirm_delete_desc_many",
                "{resource} の選択した {count} 件を完全に削除します。元に戻せません。",
            ),
            ("trash.confirm_purge_title", "ゴミ箱から完全に削除しますか？"),
            (
                "trash.confirm_purge_single",
                "{resource} のレコード #{id} を完全に削除します。元に戻せません。",
            ),
            (
                "trash.confirm_purge_many_one",
                "ゴミ箱の {count} 件を完全に削除します。元に戻せません。",
            ),
            (
                "trash.confirm_purge_many",
                "ゴミ箱の {count} 件を完全に削除します。元に戻せません。",
            ),
            (
                "trash.confirm_purge_truncated_one",
                "ゴミ箱で現在読み込まれている {count} 件のみを完全に削除します。元に戻せません。",
            ),
            (
                "trash.confirm_purge_truncated",
                "ゴミ箱で現在読み込まれている {count} 件のみを完全に削除します。元に戻せません。",
            ),
            ("trash.search_placeholder", "削除済みレコードを検索…"),
            ("trash.range", "{total} 件中 {start}–{end} 件"),
            ("trash.page", "{pages} ページ中 {page} ページ"),
            ("trash.previous_page", "前のページ"),
            ("trash.next_page", "次のページ"),
            ("trash.empty_search", "検索に一致する削除済みレコードはありません。"),
            ("trash.confirm_purge_page_one", "ゴミ箱の現在のページの {count} 件のみを完全に削除します。元に戻せません。"),
            ("trash.confirm_purge_page", "ゴミ箱の現在のページの {count} 件のみを完全に削除します。元に戻せません。"),
            ("trash.confirm_purge_search_one", "ゴミ箱で現在の検索に一致する {count} 件のみを完全に削除します。元に戻せません。"),
            ("trash.confirm_purge_search", "ゴミ箱で現在の検索に一致する {count} 件のみを完全に削除します。元に戻せません。"),
            // Grids & aggregations
            ("grid.total_rows", "合計行数:"),
            ("grid.dom_rows", "DOM 行数:"),
            ("grid.window", "表示範囲:"),
            ("grid.tree_nodes", "ノード数:"),
            ("grid.visible", "表示中:"),
            ("grid.selected_suffix", "件選択"),
            ("grid.loading_records", "レコード読み込み中…"),
            (
                "grid.loading_provider",
                "プロバイダからレコードを読み込み中…",
            ),
            ("grid.empty_matching", "一致するレコードが見つかりません。"),
            ("grid.empty_tree", "ツリーノードが見つかりません。"),
            (
                "grid.virtualized_hint",
                "仮想スクロール · 行高 {height}px",
            ),
            (
                "grid.sort_hint",
                "クリックで並べ替え · Shift+クリックで第2キーを追加",
            ),
            ("grid.resize_hint", "ドラッグして幅を変更"),
            ("grid.expand_hint", "すべてのフィールドを表示"),
            ("grid.masked_hint", "フィールド RBAC によりマスク済み"),
            ("grid.actions", "操作"),
            ("grid.aggregates", "集計"),
            ("grid.no_aggregate_values", "集計する値がありません"),
            ("agg.none", "なし"),
            ("agg.count", "件数"),
            ("agg.sum", "合計"),
            ("agg.average", "平均"),
            ("agg.min", "最小"),
            ("agg.max", "最大"),
            ("agg.median", "中央値"),
            ("agg.unique", "重複なし"),
            // Lifecycle states
            ("state.empty_title", "{resource} はまだありません"),
            (
                "state.empty_subtitle",
                "このワークスペースにはまだ {resource} がありません。",
            ),
            (
                "state.empty_subtitle_drop",
                "{resource} はまだありません。{extensions} ファイルをドロップするか、下の操作から追加してください。",
            ),
            ("state.empty_create_first", "+ 最初の {resource} を作成"),
            ("state.empty_seed", "サンプル {count} 件を投入"),
            ("state.empty_drop_prefix", ""),
            ("state.empty_drop_suffix", "をここにドロップしてインポート"),
            (
                "state.filtered_no_query",
                "現在のフィルターに一致するレコードがありません。",
            ),
            ("state.filtered_with_query_prefix", "一致するレコードがありません: "),
            ("state.not_found_badge", "404 · 見つかりません"),
            ("state.not_found_title", "リソースまたはページが見つかりません"),
            ("state.not_found_resource", "リソースが見つかりません"),
            ("state.not_found_prefix", "見つかりませんでした: "),
            (
                "state.not_found_suffix",
                " — 削除または名前変更された可能性があります。",
            ),
            ("state.unauthorized_badge", "401 · サインインが必要"),
            ("state.unauthorized_title", "認証が必要です"),
            (
                "state.unauthorized_body",
                "セッションが存在しないか期限切れです。続行するにはサインインしてください。",
            ),
            ("state.forbidden_badge", "403 · アクセス拒否"),
            ("state.forbidden_title", "この表示への権限がありません"),
            ("state.forbidden_short", "アクセス拒否"),
            (
                "state.offline_default",
                "オフラインのようです。接続が回復するまで変更が同期されない場合があります。",
            ),
            ("state.error_badge", "エラー"),
            ("state.error_load_title", "レコードを読み込めませんでした"),
            ("state.error_refresh_title", "レコードを更新できませんでした"),
            ("state.error_network", "ネットワークエラー"),
            ("state.checking_auth", "サーバーの認証モードを確認中…"),
            (
                "state.backend_offline",
                "Axum REST バックエンドに接続できません — インメモリフォールバックを使用中。",
            ),
            // Setup wizard
            ("setup.title", "ワークスペースのセットアップ"),
            (
                "setup.subtitle",
                "各ステップは実際にサーバーを呼び出します。ローカルプレビューではありません。",
            ),
            ("setup.refresh_status", "状態を更新"),
            ("setup.admin_heading", "1. 最初の管理者"),
            (
                "setup.admin_dev_mode",
                "このサーバーは開発ヘッダーモードで動作しており、x-admin-role を信頼します。実アカウントを使うには secure_auth（または with_auth_service）で起動してください。",
            ),
            (
                "setup.admin_intro",
                "管理者がまだ存在しません。Argon2id ハッシュのパスワードで作成し、HttpOnly セッション Cookie でサインインします。",
            ),
            ("setup.admin_email", "メールアドレス"),
            ("setup.admin_display_name", "表示名"),
            ("setup.admin_password", "パスワード (8文字以上)"),
            ("setup.admin_create", "管理者を作成"),
            ("setup.admin_exists_prefix", "このワークスペースにはすでに "),
            (
                "setup.admin_exists_signed_in",
                " 名のユーザーがいます。サインイン済みのため、データベース設定へ進めます。",
            ),
            (
                "setup.admin_exists_signed_out",
                " 名のユーザーがいます。2回目のブートストラップは拒否されます。ログイン画面からサインインしてください。",
            ),
            ("setup.db_heading", "2. データベース接続"),
            (
                "setup.db_intro",
                "「テスト」はプールを開いて実際にクエリを実行します。「有効化」は稼働中のバックエンドを切り替えます（失敗時は元に戻ります）。",
            ),
            ("setup.db_test", "テスト"),
            ("setup.db_activate", "有効化"),
            ("setup.db_active", "有効"),
            ("setup.db_not_tested", "未テスト"),
            ("setup.db_connected", "接続済み · {latency}ms · {rows} 件"),
            ("setup.db_error", "エラー: {error}"),
            ("setup.roles_heading", "3. ロールと権限"),
            (
                "setup.roles_intro",
                "認可はリクエストヘッダーではなくサーバー側のセッションロールから決定されます。",
            ),
            ("setup.roles_col_role", "ロール"),
            ("setup.roles_col_read", "閲覧"),
            ("setup.roles_col_create", "作成"),
            ("setup.roles_col_edit", "編集"),
            ("setup.roles_col_delete", "削除"),
            ("setup.roles_col_audit", "監査ログ"),
            (
                "setup.roles_signed_in",
                "サインイン済みです。ロール変更は次のリクエストから反映されます。",
            ),
            (
                "setup.roles_signed_out",
                "ユーザー管理には管理者としてサインインしてください。",
            ),
            ("setup.seed_heading", "4. サンプルデータ"),
            (
                "setup.seed_intro",
                "シードはインメモリストアを再構築します。0 で空のワークスペースを作成します。",
            ),
            ("setup.seed_rows_label", "リソースごとの件数"),
            ("setup.seed_apply", "シードを適用"),
            ("setup.seed_counts", "{rows} 件 · {available} 件利用可能"),
            // Settings, translatable fields, audit & revisions
            ("settings.locale", "言語"),
            ("translatable.placeholder", "{locale} の値を入力…"),
            ("translatable.copy_from", "{locale} からコピー"),
            ("translatable.tablist_label", "フィールドの翻訳"),
            ("audit.title", "セキュリティ・操作監査ログ"),
            (
                "audit.description",
                "ワークスペースの変更と RBAC チェックのリアルタイム履歴。",
            ),
            ("audit.recorded_events", "{count} 件のイベント"),
            ("revisions.title", "変更履歴とフィールド差分"),
            ("revisions.versions", "{count} バージョン"),
            (
                "revisions.empty",
                "まだリビジョンが記録されていません。フィールドを編集すると差分が作成されます。",
            ),
                    ("editor.markdown", "マークダウン"),
            ("editor.markdown_placeholder", "マークダウンを入力…"),
            ("editor.json", "JSON"),
            ("editor.json_placeholder", "有効な JSON を入力…"),
            ("editor.edit", "編集"),
            ("editor.preview", "プレビュー"),
            ("editor.split", "分割"),
            ("editor.bold", "太字"),
            ("editor.italic", "斜体"),
            ("editor.link", "リンク"),
            ("editor.heading", "見出し"),
            ("editor.list", "リスト"),
            ("editor.code", "コード"),
            ("editor.mode", "エディターモード"),
            ("editor.json_valid", "有効な JSON"),
            ("editor.json_required", "JSON は必須です"),
            ("editor.json_invalid", "無効な JSON: {error}"),
],
    }
}

fn catalog_lookup(locale: Locale, key: &str) -> Option<&'static str> {
    catalog(locale)
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
}

/// Translates `key` for `locale`, falling back to English. `None` means the key
/// is absent from every catalog, which is a programming error, not a locale
/// problem.
pub fn translate(locale: Locale, key: &str) -> Option<&'static str> {
    catalog_lookup(locale, key).or_else(|| catalog_lookup(Locale::EnUs, key))
}

/// Like [`translate`], but returns the key itself when it is missing, so a typo
/// shows up in the UI and in logs instead of rendering blank.
pub fn translate_owned(locale: Locale, key: &str) -> String {
    translate(locale, key)
        .map(str::to_string)
        .unwrap_or_else(|| key.to_string())
}

/// Translates `key` for `locale` and substitutes `{name}` placeholders in a
/// single pass (see [`interpolate`]).
pub fn translate_with(locale: Locale, key: &str, args: &[(&str, &str)]) -> String {
    interpolate(&translate_owned(locale, key), args)
}

/// Resolves `key` using locale-first precedence across optional host
/// `overrides` and the built-in [`catalog`]:
///
/// 1. `overrides[locale][key]`
/// 2. `catalog(locale)[key]`
/// 3. `overrides[Locale::EnUs][key]`
/// 4. `catalog(Locale::EnUs)[key]`
/// 5. `key` itself (never silently blank)
pub fn resolve_translation<'a>(
    locale: Locale,
    key: &'a str,
    overrides: Option<&'a TranslationOverrides>,
) -> &'a str {
    if let Some(map) = overrides.and_then(|all| all.get(&locale)) {
        if let Some(value) = map.get(key) {
            return value.as_str();
        }
    }
    if let Some(value) = catalog_lookup(locale, key) {
        return value;
    }
    if locale != Locale::EnUs {
        if let Some(map) = overrides.and_then(|all| all.get(&Locale::EnUs)) {
            if let Some(value) = map.get(key) {
                return value.as_str();
            }
        }
        if let Some(value) = catalog_lookup(Locale::EnUs, key) {
            return value;
        }
    }
    key
}

#[cfg(test)]
mod navigation_keys {
    use super::*;

    /// The grouped navigation and breadcrumbs render these keys, so every locale
    /// must translate them rather than echoing the key.
    const NAV_KEYS: [&str; 5] = [
        "nav.menu",
        "nav.breadcrumb",
        "breadcrumb.create",
        "breadcrumb.edit",
        "breadcrumb.show",
    ];

    #[test]
    fn every_locale_translates_the_navigation_keys() {
        for locale in Locale::ALL {
            for key in NAV_KEYS {
                let translated = resolve_translation(locale, key, None);
                assert_ne!(translated, key, "{locale:?} is missing {key}");
                assert!(
                    !translated.trim().is_empty(),
                    "{locale:?} has a blank {key}"
                );
            }
        }
    }

    #[test]
    fn navigation_keys_do_not_collide_with_existing_ones() {
        for locale in Locale::ALL {
            let keys: Vec<&str> = catalog(locale).iter().map(|(key, _)| *key).collect();
            for key in NAV_KEYS {
                assert_eq!(
                    keys.iter().filter(|existing| **existing == key).count(),
                    1,
                    "{locale:?} declares {key} more than once"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};

    fn extract_placeholders(text: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                let name = &after[..close];
                if !name.is_empty() && !name.contains('{') {
                    names.insert(name.to_string());
                    rest = &after[close + 1..];
                    continue;
                }
            }
            rest = after;
        }
        names
    }

    #[test]
    fn locales_round_trip() {
        assert_eq!(Locale::default(), Locale::EnUs);
        for locale in Locale::ALL {
            assert_eq!(Locale::from_id(locale.id()), Some(locale));
            assert_eq!(Locale::from_id_or_language(locale.id()), Some(locale));
            assert_eq!(
                Locale::from_id_or_language(locale.language_code()),
                Some(locale)
            );
            assert_eq!(
                Locale::from_id_or_language(locale.short_code()),
                Some(locale)
            );
            assert_eq!(locale.to_string(), locale.id());
        }
        assert_eq!(Locale::from_id("xx-YY"), None);
        assert_eq!(Locale::from_id("en"), None);
        assert_eq!(Locale::from_id_or_language("  de_DE "), Some(Locale::DeDe));
        assert_eq!(Locale::from_id_or_language("fr-ca"), Some(Locale::FrFr));
        assert_eq!(Locale::from_id_or_language("en-GB"), Some(Locale::EnUs));
        assert_eq!(Locale::from_id_or_language(""), None);
        assert_eq!(Locale::from_id_or_language("zh-CN"), None);
    }

    #[test]
    fn every_locale_covers_the_english_keys_without_duplicates() {
        let english: Vec<&str> = catalog(Locale::EnUs).iter().map(|(key, _)| *key).collect();
        let unique: HashSet<&str> = english.iter().copied().collect();
        assert_eq!(unique.len(), english.len(), "duplicate keys in EnUs");
        assert!(english.len() > 150, "expected expanded catalog");

        for locale in Locale::ALL {
            let keys: Vec<&str> = catalog(locale).iter().map(|(key, _)| *key).collect();
            assert_eq!(keys, english, "{:?} key set drifted", locale);
            for (key, value) in catalog(locale) {
                if locale == Locale::JaJp && *key == "state.empty_drop_prefix" {
                    // Japanese places the object token before the verb phrase.
                    continue;
                }
                assert!(
                    !value.is_empty(),
                    "{:?} has an empty translation for '{key}'",
                    locale
                );
            }
        }
    }

    #[test]
    fn placeholders_match_english_in_every_locale() {
        for (key, en_value) in catalog(Locale::EnUs) {
            let expected = extract_placeholders(en_value);
            for locale in Locale::ALL {
                let actual = extract_placeholders(translate(locale, key).unwrap());
                assert_eq!(
                    actual, expected,
                    "placeholder mismatch for '{key}' in {:?}",
                    locale
                );
            }
        }
    }

    #[test]
    fn missing_keys_fall_back_to_english_then_the_key() {
        assert_eq!(
            translate_owned(Locale::DeDe, "nope.nothing"),
            "nope.nothing"
        );
        assert_eq!(translate(Locale::DeDe, "action.save"), Some("Speichern"));
        assert_eq!(translate(Locale::EnUs, "action.save"), Some("Save"));
        assert_eq!(translate(Locale::EnUs, "nope.nothing"), None);
    }

    #[test]
    fn resolve_translation_uses_locale_first_override_precedence() {
        let mut overrides = TranslationOverrides::new();
        overrides.insert(
            Locale::EnUs,
            HashMap::from([
                ("action.save".to_string(), "Publish".to_string()),
                ("custom.only_en".to_string(), "Custom EN".to_string()),
            ]),
        );
        overrides.insert(
            Locale::FrFr,
            HashMap::from([("action.save".to_string(), "Publier".to_string())]),
        );

        assert_eq!(
            resolve_translation(Locale::EnUs, "action.save", Some(&overrides)),
            "Publish"
        );
        assert_eq!(
            resolve_translation(Locale::FrFr, "action.save", Some(&overrides)),
            "Publier"
        );
        // Built-in German wins over English override for a standard key.
        assert_eq!(
            resolve_translation(Locale::DeDe, "action.save", Some(&overrides)),
            "Speichern"
        );
        // Custom key absent from German falls back to English override.
        assert_eq!(
            resolve_translation(Locale::DeDe, "custom.only_en", Some(&overrides)),
            "Custom EN"
        );
        // Unknown key falls back to the key string itself.
        assert_eq!(
            resolve_translation(Locale::DeDe, "custom.missing", Some(&overrides)),
            "custom.missing"
        );
    }

    #[test]
    fn interpolate_is_single_pass_and_preserves_unknown_braces() {
        assert_eq!(
            interpolate("Hello {name}, {count}!", &[("name", "Ada"), ("count", "3")]),
            "Hello Ada, 3!"
        );
        // Replacement containing another placeholder must not be re-expanded.
        assert_eq!(
            interpolate("{a} / {b}", &[("a", "{b}"), ("b", "SAFE")]),
            "{b} / SAFE"
        );
        assert_eq!(
            interpolate("Keep {unknown}, {}, and {unclosed", &[("a", "1")]),
            "Keep {unknown}, {}, and {unclosed"
        );
        assert_eq!(
            translate_with(Locale::EsEs, "action.purge_shown", &[("count", "12")]),
            "Purgar 12 mostrados"
        );
    }

    #[test]
    fn numbers_and_integers_use_locale_separators() {
        assert_eq!(Locale::EnUs.format_number(1_284_500.5, 1), "1,284,500.5");
        assert_eq!(Locale::DeDe.format_number(1_284_500.5, 1), "1.284.500,5");
        assert_eq!(
            Locale::FrFr.format_number(1_284_500.5, 1),
            "1\u{202f}284\u{202f}500,5"
        );
        assert_eq!(Locale::EsEs.format_number(1_284_500.5, 1), "1.284.500,5");
        assert_eq!(Locale::JaJp.format_number(1_284_500.5, 1), "1,284,500.5");

        assert_eq!(Locale::EnUs.format_count(100_000), "100,000");
        assert_eq!(Locale::DeDe.format_count(100_000), "100.000");
        assert_eq!(Locale::FrFr.format_count(100_000), "100\u{202f}000");
        // Above 2^53: stays exact unlike f64 formatting.
        assert_eq!(
            Locale::EnUs.format_count(9_007_199_254_740_993),
            "9,007,199,254,740,993"
        );
        assert_eq!(
            Locale::EnUs.format_integer(i64::MIN),
            "-9,223,372,036,854,775,808"
        );
        assert_eq!(Locale::EnUs.format_integer(0), "0");
    }

    #[test]
    fn numbers_keep_signs_and_rounding() {
        assert_eq!(Locale::EnUs.format_number(-1234.567, 2), "-1,234.57");
        assert_eq!(Locale::EnUs.format_number(0.0, 0), "0");
        assert_eq!(Locale::EnUs.format_number(-0.0, 0), "0");
        assert_eq!(Locale::EnUs.format_number(-0.001, 2), "0.00");
        assert_eq!(Locale::EnUs.format_number(999.0, 0), "999");
        assert_eq!(Locale::EnUs.format_number(1000.0, 0), "1,000");
        assert_eq!(Locale::EnUs.format_number(f64::NAN, 2), "NaN");
    }

    #[test]
    fn dates_use_locale_field_order() {
        let date = CivilDate::new(2026, 3, 4).unwrap();
        assert_eq!(Locale::EnUs.format_date(date), "03/04/2026");
        assert_eq!(Locale::DeDe.format_date(date), "04.03.2026");
        assert_eq!(Locale::FrFr.format_date(date), "04/03/2026");
        assert_eq!(Locale::EsEs.format_date(date), "04/03/2026");
        assert_eq!(Locale::JaJp.format_date(date), "2026/03/04");
    }

    #[test]
    fn localized_maps_and_json_round_trip() {
        let mut map = BTreeMap::new();
        map.insert(Locale::EnUs, "Widget".to_string());
        map.insert(Locale::EsEs, "Artículo".to_string());
        map.insert(Locale::FrFr, String::new());

        let json = serialize_localized_json(&map).unwrap();
        assert_eq!(json, r#"{"en-US":"Widget","es-ES":"Artículo"}"#);

        let parsed = parse_localized_json(&json).unwrap();
        assert_eq!(
            parsed.get(&Locale::EnUs).map(String::as_str),
            Some("Widget")
        );
        assert_eq!(
            parsed.get(&Locale::EsEs).map(String::as_str),
            Some("Artículo")
        );
        assert!(!parsed.contains_key(&Locale::FrFr));

        // Exact canonical tag wins over shorthand when both are present.
        let mixed = parse_localized_json(
            r#"{"en":"Short","en-US":"Exact","zz-ZZ":"Ignored","de":"Hallo"}"#,
        )
        .unwrap();
        assert_eq!(mixed.get(&Locale::EnUs).map(String::as_str), Some("Exact"));
        assert_eq!(mixed.get(&Locale::DeDe).map(String::as_str), Some("Hallo"));
        assert_eq!(mixed.len(), 2);

        assert!(parse_localized_json("   ").unwrap().is_empty());
    }

    #[test]
    fn interpolate_is_linear_and_handles_unmatched_braces() {
        assert_eq!(interpolate("{a", &[("a", "1")]), "{a");
        assert_eq!(interpolate("{}", &[("", "x")]), "{}");
        assert_eq!(interpolate("{bad {name}", &[("name", "Ada")]), "{bad Ada");
        assert_eq!(interpolate("{{name}}", &[("name", "Ada")]), "{Ada}");
        // Replacement values are never re-scanned as placeholders.
        assert_eq!(interpolate("{a}", &[("a", "{b}"), ("b", "nope")]), "{b}");
        // Many unmatched `{` must complete without quadratic rescanning.
        let many_opens = "{".repeat(100_000);
        assert_eq!(interpolate(&many_opens, &[("a", "1")]).len(), 100_000);
    }
}
