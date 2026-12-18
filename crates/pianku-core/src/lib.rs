//! PianKu core: domain model and services. Deliberately free of any UI / Tauri
//! dependency so it can back both the web (Tauri) skin and a future native skin.

pub mod clipper;
pub mod config;
pub mod ffmpeg;
pub mod gdrive;
pub mod jsonio;
pub mod logger;
pub mod media;
pub mod model;
pub mod player;
pub mod scanner;
pub mod secrets;
pub mod store;
