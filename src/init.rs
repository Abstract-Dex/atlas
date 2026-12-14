//! `atlas init`: generates the install's secrets on first run.
//!
//! Compose runs this once before anything else. Each secret is written to the
//! shared secrets volume only if it is missing, so later runs keep the
//! existing values and the data encrypted or protected by them stays usable.

use std::path::Path;

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rand::RngCore;

/// Writes any missing secret into `dir`, leaving existing ones untouched.
pub fn run(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    ensure(dir, "postgres_password", || hex(24))?;
    ensure(dir, "meili_master_key", || hex(32))?;
    ensure(dir, "app_key", || B64.encode(random(32)))?;
    let access_key = ensure(dir, "s3_access_key", || hex(10))?;
    let secret_key = ensure(dir, "s3_secret_key", || hex(20))?;
    // SeaweedFS accepts any request until it has identities, so Compose starts it only after this file exists.
    ensure(dir, "s3.json", || seaweed_identities(&access_key, &secret_key))?;
    tracing::info!(dir = %dir.display(), "secrets ready");
    Ok(())
}

fn ensure(dir: &Path, name: &str, generate: impl FnOnce() -> String) -> Result<String> {
    let path = dir.join(name);
    if let Ok(existing) = std::fs::read_to_string(&path) {
        return Ok(existing.trim().to_string());
    }
    let value = generate();
    std::fs::write(&path, &value).with_context(|| format!("writing {}", path.display()))?;
    Ok(value)
}

fn seaweed_identities(access_key: &str, secret_key: &str) -> String {
    serde_json::json!({
        "identities": [{
            "name": "atlas",
            "credentials": [{ "accessKey": access_key, "secretKey": secret_key }],
            "actions": ["Admin", "Read", "Write", "List", "Tagging"]
        }]
    })
    .to_string()
}

fn random(len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

fn hex(len: usize) -> String {
    random(len).iter().map(|b| format!("{b:02x}")).collect()
}
