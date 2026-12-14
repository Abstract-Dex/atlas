//! Encryption of stored secrets, such as OpenRouter and Brave Search keys.
//!
//! Secrets are sealed with XChaCha20-Poly1305 under the app key that
//! `atlas init` generates, so the database never holds them in plaintext.

use anyhow::{Result, anyhow};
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
