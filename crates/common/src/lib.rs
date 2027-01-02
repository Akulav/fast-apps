//! What the Fast Apps share. See docs/ARCHITECTURE.md.

pub mod apps;
pub mod canvas;
pub mod defaults;
pub mod dialog;
pub mod explorer;
pub mod folders;
pub mod frost;
pub mod glow;
pub mod gpu;
pub mod hive;
pub mod menu;
pub mod notepad;
pub mod page;
pub mod pictures;
pub mod query;
pub mod registry;
pub mod resident;
pub mod scroll;
pub mod search;
pub mod service;
pub mod services;
pub mod settings;
pub mod shell;
pub mod startup;
pub mod text;
pub mod theme;
pub mod update;
pub mod window;

/// The version of every Fast App: they are built and released together.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
