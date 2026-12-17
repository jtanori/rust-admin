//! # admin-ui
//!
//! shadcn/ui-inspired primitives, composed in pure Leptos + Tailwind CSS.
//!
//! Every component is developer-owned: copy, edit or extend any file in this
//! crate without fighting an opaque dependency.

pub mod admin_client;
pub mod app_shell;
pub mod array_input;
pub mod auth_views;
pub mod autosave;
pub mod badge;
pub mod bulk_toolbar;
pub mod button;
pub mod command_palette;
pub mod export;
pub mod file_upload;
pub mod form_item;
pub mod form_layouts;
pub mod i18n;
pub mod import_modal;
pub mod input;
pub mod kanban;
pub mod label;
pub mod preferences;
pub mod presence;
pub mod recycle_bin;
pub mod reference;
pub mod revision_history;
pub mod saved_views;
pub mod select;
pub mod settings_panel;
pub mod setup_wizard;
pub mod sheet;
pub mod skeleton;
pub mod states;
pub mod theme;
pub mod toast;
pub mod translatable;
pub mod utils;
pub mod visual_filter;

pub use admin_client::*;
pub use app_shell::*;
pub use array_input::*;
pub use auth_views::*;
pub use autosave::*;
pub use badge::*;
pub use bulk_toolbar::*;
pub use button::*;
pub use command_palette::*;
pub use export::*;
pub use file_upload::*;
pub use form_item::*;
pub use form_layouts::*;
pub use i18n::*;
pub use import_modal::*;
pub use input::*;
pub use kanban::*;
pub use label::*;
pub use preferences::*;
pub use presence::*;
pub use recycle_bin::*;
pub use reference::*;
pub use revision_history::*;
pub use saved_views::*;
pub use select::*;
pub use settings_panel::*;
pub use setup_wizard::*;
pub use sheet::*;
pub use skeleton::*;
pub use states::*;
pub use theme::*;
pub use toast::*;
pub use translatable::*;
pub use utils::*;
pub use visual_filter::*;
