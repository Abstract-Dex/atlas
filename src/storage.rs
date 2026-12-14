//! The object store adapter: original files in SeaweedFS over S3.
//!
//! Atlas uses one bucket. Every key starts with the workspace id (ADR 0001).
//! rusty-s3 signs each request and reqwest sends it, so Atlas needs no full
//! AWS SDK for the four operations it uses: put, get, list and delete.

use std::time::Duration;

use anyhow::{Context, Result};
use rusty_s3::{
    Bucket, Credentials, S3Action, UrlStyle,
    actions::ListObjectsV2,
};

use crate::config::S3Config;

/// How long a signed request stays valid; each one is sent at once.
const SIGNED_FOR: Duration = Duration::from_secs(300);

/// A handle on Atlas's bucket.
#[derive(Clone)]
pub struct Storage {
    bucket: Bucket,
    credentials: Credentials,
    http: reqwest::Client,
}

impl Storage {
    /// Builds a path-style S3 client for SeaweedFS.
    pub fn new(config: &S3Config) -> Result<Self> {
        let endpoint = config.endpoint.parse().context("ATLAS_S3_ENDPOINT")?;
        let bucket = Bucket::new(endpoint, UrlStyle::Path, config.bucket.clone(), config.region.clone())?;
        let credentials = Credentials::new(config.access_key.clone(), config.secret_key.clone());
        Ok(Self { bucket, credentials, http: reqwest::Client::new() })
    }

    /// Creates the bucket if it does not exist yet.
    pub async fn ensure_bucket(&self) -> Result<()> {
        let head = self.bucket.head_bucket(Some(&self.credentials)).sign(SIGNED_FOR);
        if self.http.head(head).send().await?.status().is_success() {
            return Ok(());
        }
        let create = self.bucket.create_bucket(&self.credentials);
        self.http.put(create.sign(SIGNED_FOR)).body(create.body()).send().await?.error_for_status()?;
        Ok(())
    }

    /// Stores an object.
    pub async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<()> {
        let url = self.bucket.put_object(Some(&self.credentials), key).sign(SIGNED_FOR);
        self.http.put(url).header(reqwest::header::CONTENT_TYPE, content_type).body(bytes).send().await?.error_for_status()?;
        Ok(())
    }

    /// Reads a whole object.
    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let url = self.bucket.get_object(Some(&self.credentials), key).sign(SIGNED_FOR);
        Ok(self.http.get(url).send().await?.error_for_status()?.bytes().await?.to_vec())
    }

    /// Deletes every object whose key starts with `prefix`.
    pub async fn delete_prefix(&self, prefix: &str) -> Result<()> {
        let mut token = None;
        loop {
            let mut list = self.bucket.list_objects_v2(Some(&self.credentials));
            list.with_prefix(prefix);
            if let Some(token) = &token {
                list.with_continuation_token(token);
            }
            let body = self.http.get(list.sign(SIGNED_FOR)).send().await?.error_for_status()?.text().await?;
            let page = ListObjectsV2::parse_response(&body)?;
            for object in &page.contents {
                let url = self.bucket.delete_object(Some(&self.credentials), &object.key).sign(SIGNED_FOR);
                self.http.delete(url).send().await?.error_for_status()?;
            }
            match page.next_continuation_token {
                Some(next) => token = Some(next),
                None => return Ok(()),
            }
        }
    }
}
