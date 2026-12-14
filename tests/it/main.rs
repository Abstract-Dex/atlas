//! Integration tests at Atlas's seams, against real services.
//!
//! With `.env.dev` present (or `ATLAS_*` set) they use those services, touching
//! only `atlas_*` names and the `atlas` bucket. Otherwise they start their own
//! containers. Everything is one test binary, so containers start once.

mod answers;
mod api;
mod boot;
mod captioning;
mod chat;
mod converter;
mod fallback;
mod gateway;
mod harness;
mod jobs;
mod lifecycle;
mod memory;
mod monthly_cap;
mod onboarding;
mod pipeline;
mod pool;
mod retrieval;
mod routing;
mod search;
mod stub;
mod support;
mod trace;
mod usage;
mod viewer;
mod web;
mod workspaces;
