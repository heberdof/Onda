//! Onda: a music and video player.

#[cfg(all(feature = "test-hooks", not(debug_assertions)))]
compile_error!("the `test-hooks` feature is for tests only: it cannot go in a release build");

pub mod app;
pub mod config;
pub mod cover;
pub mod cue;
pub mod device_bus;
pub mod devices;
mod elsewhere;
pub mod failure;
pub mod i18n;
pub mod intake;
pub mod library;
pub mod look;
pub mod lyrics;
pub mod mpris;
pub mod opener;
pub mod player;
pub mod probe;
pub mod scan;
pub mod signal;
pub mod track;
pub mod ui;
