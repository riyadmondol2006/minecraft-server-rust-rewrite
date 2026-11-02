//! mcrs-panel: web dashboard and supervisor for Minecraft server instances.

pub mod advisor; // feature D: performance advisor
pub mod alerts;
pub mod api;
pub mod app;
pub mod archive;
pub mod audit;
pub mod auth;
pub mod backup;
pub mod bench;
pub mod config;
pub mod console;
pub mod db;
pub mod diag_bundle;
pub mod diagnostics;
pub mod diff;
pub mod fsutil;
pub mod gamerules;
pub mod instance;
pub mod java_console;
pub mod mcrs_toml;
pub mod metrics;
pub mod notifications;
pub mod panel_log;
pub mod player_actions;
pub mod playerdata;
pub mod players;
pub mod procfs;
pub mod properties;
pub mod props_schema;
pub mod rbac;
pub mod rpc;
pub mod scheduler;
pub mod skins;
pub mod tls;
pub mod web;
pub mod world;
