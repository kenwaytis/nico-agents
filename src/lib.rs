//! Nico Agents — a little agent with a long memory.
//!
//! The runtime is organised by responsibility, not by layer: the agent loop
//! (`agent`), the workspace as documents (`workspace`, `tools`), the providers
//! (`model`, `openai`), the channel (`ilink`), Dreaming (`dream`) and the
//! product surface around them (`cli`, `setup`, `service`, `status`, `doctor`,
//! `update`).

pub mod agent;
pub mod art;
pub mod auth;
pub mod cli;
pub mod compaction;
pub mod config;
pub mod configure;
pub mod context;
pub mod doctor;
pub mod dream;
pub mod effort;
pub mod i18n;
pub mod ilink;
pub mod install;
pub mod lifecycle;
pub mod model;
pub mod modelctl;
pub mod models;
pub mod openai;
pub mod paths;
pub mod prompt;
mod release_source;
pub mod runtime;
pub mod service;
pub mod session;
pub mod setup;
pub mod skills;
pub mod state;
pub mod status;
pub mod task;
pub mod tools;
pub mod tz;
pub mod uninstall;
pub mod update;
pub mod ux;
pub mod workspace;

#[cfg(test)]
#[path = "../tests/support/http.rs"]
mod mock_http;
