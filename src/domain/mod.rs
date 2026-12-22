//! Pure domain types and rules with no I/O.

pub mod bump;
pub mod callback;
pub mod event;
pub mod i18n;
pub mod ids;
pub mod settings;
pub mod subscription;
pub mod text;
pub mod thread;
pub mod thread_ref;

pub use ids::{IdError, ThreadId};
