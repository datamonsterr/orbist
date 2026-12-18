#![allow(clippy::missing_errors_doc)]

#[macro_use]
pub mod locale;

rust_i18n::i18n!("locales", fallback = "en");

pub mod announce;
pub mod assets;
pub mod audio;
pub mod autostart;
pub mod brand;
pub mod card;
pub mod cases;
pub mod cloud;
pub mod configuration;
pub mod cues;
pub mod deck;
mod dictation;
pub mod fixture;
mod fixture_cloud;
pub mod fixture_settings;
pub mod flows;
pub mod keys;
pub mod layout;
pub mod live;
pub mod model;
pub mod motion;
pub mod os_motion;
pub mod pages;
mod provider_cli;
pub mod records;
pub mod search;
pub mod session;
pub mod settings;
#[cfg(feature = "snapshot")]
pub mod snapshot;
pub mod sources;
pub mod theme;
pub mod tray;
pub mod ui;
mod updates;
