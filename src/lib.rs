//! Atlas: a self-hosted document AI platform in one binary.
//!
//! The binary runs as `atlas serve` (API, console, Harness), `atlas worker`
//! (ingestion) or `atlas init` (secrets). This library holds everything they
//! share, so the integration tests can drive the same code.

pub mod api_keys;
pub mod app;
pub mod captioning;
pub mod catalog;
pub mod config;
pub mod converter;
pub mod conversations;
pub mod crypto;
pub mod db;
pub mod documents;
pub mod embedder;
pub mod evidence;
pub mod gateway;
pub mod harness;
pub mod init;
pub mod jobs;
pub mod knowledge;
pub mod ledger;
pub mod meili;
pub mod monthly_cap;
pub mod openrouter;
pub mod pool;
pub mod usage;
pub mod qdrant;
pub mod routing;
pub mod storage;
pub mod trace;
pub mod users;
pub mod web;
pub mod workspaces;
pub mod worker;
