//! chappe-bus: a message log with rules, the registry of agent sessions, and the
//! owner's page. Design: `docs/architecture/agent-coordination.md`.

mod access_log;
pub mod activity;
pub mod api;
pub mod auth;
pub mod chat;
#[cfg(test)]
mod closed_tests;
pub mod collision;
pub mod config;
pub mod coord;
pub mod dash;
#[cfg(test)]
mod delivery_tests;
pub mod dormant;
pub mod forge;
pub mod forges;
pub mod hooks;
pub mod hosts;
pub mod html;
pub mod http;
pub mod i18n;
pub mod links;
pub mod message;
pub mod messaging;
pub mod metrics;
pub mod migrate;
pub mod nav_view;
pub mod notifications;
pub mod pages;
pub mod policy;
pub mod registry;
pub mod repos;
pub mod retention;
pub mod session_label;
pub mod stats;
pub mod storage;
pub mod store;
pub mod subagents;
pub mod tasks;
pub mod usage;
pub mod wakes;
pub mod web;
