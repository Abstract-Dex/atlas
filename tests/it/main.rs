//! Integration tests at Atlas's seams, against real services.
//!
//! With `.env.dev` present (or `ATLAS_*` set) they use those services, touching
//! only `atlas_*` names and the `atlas` bucket. Otherwise they start their own
//! containers. Everything is one test binary, so containers start once.

mod boot;
mod chat;
mod fallback;
mod gateway;
mod monthly_cap;
mod onboarding;
mod pool;
mod routing;
mod stub;
mod support;
mod workspaces;
