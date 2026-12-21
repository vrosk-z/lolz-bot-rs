//! lolz-bot library.
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::print_stdout,
    clippy::print_stderr
)]

pub mod app;
pub mod bot;
pub mod config;
pub mod context;
pub mod domain;
pub mod jobs;
pub mod lolz;
pub mod presentation;
pub mod storage;
pub mod telegram;
