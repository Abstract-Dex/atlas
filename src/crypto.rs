//! Stored secrets: those Atlas must read back, and those it only checks.
//!
//! Secrets it reads back, such as OpenRouter and Brave Search keys, are
//! sealed with XChaCha20-Poly1305 under the app key that `atlas init`
//! generates. Secrets it only checks, the password and API keys, are hashed
//! with argon2. Either way the database never holds them in plaintext.

use anyhow::{Result, anyhow};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, AeadCore, OsRng},
};

const NONCE_LEN: usize = 24;

/// Encrypts `plaintext`, returning the nonce followed by the ciphertext.
pub fn seal(app_key: &[u8; 32], plaintext: &str) -> Vec<u8> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = XChaCha20Poly1305::new(app_key.into())
        .encrypt(&nonce, plaintext.as_bytes())
        .expect("encrypting in memory cannot fail");
    [&nonce[..], &ciphertext].concat()
}

/// Decrypts what `seal` produced.
pub fn open(app_key: &[u8; 32], sealed: &[u8]) -> Result<String> {
    if sealed.len() < NONCE_LEN {
        return Err(anyhow!("sealed secret is too short"));
    }
    let (nonce, ciphertext) = sealed.split_at(NONCE_LEN);
    let nonce: &XNonce = nonce.into();
    let plaintext = XChaCha20Poly1305::new(app_key.into())
        .decrypt(nonce, ciphertext)
        .map_err(|_| anyhow!("secret does not decrypt with this app key"))?;
    Ok(String::from_utf8(plaintext)?)
}

/// Hashes a secret with argon2 and a random salt, off the async runtime.
pub async fn hash(secret: String) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let mut bytes = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut bytes);
        let salt = SaltString::encode_b64(&bytes).map_err(|e| anyhow!("salt: {e}"))?;
        let hash = Argon2::default().hash_password(secret.as_bytes(), &salt).map_err(|e| anyhow!("hashing: {e}"))?;
        Ok(hash.to_string())
    })
    .await?
}

/// Whether `secret` matches a hash `hash` produced, checked off the async runtime.
pub async fn verify(secret: String, hash: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&hash).map_err(|e| anyhow!("stored hash: {e}"))?;
        Ok(Argon2::default().verify_password(secret.as_bytes(), &parsed).is_ok())
    })
    .await?
}
