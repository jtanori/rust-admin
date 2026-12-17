//! Reactive controllers, hooks and the turnkey resource page.

pub mod auth_context;
pub mod calendar_view;
pub mod keyboard;
pub mod realtime;
pub mod resource_page;
pub mod undo_stack;
pub mod unsaved_guard;
pub mod use_list;

pub use admin_macros::AdminResource;
pub use admin_ui::i18n::{provide_i18n, try_use_i18n, use_i18n, I18nController, I18nProvider};
pub use auth_context::*;
pub use calendar_view::*;
pub use keyboard::*;
pub use realtime::*;
pub use resource_page::*;
pub use undo_stack::*;
pub use unsaved_guard::*;
pub use use_list::*;
