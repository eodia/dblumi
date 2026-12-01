//! AES-256-GCM, byte for byte the layout of `src/api/src/lib/crypto.ts`:
//! iv (12 bytes) + auth tag (16 bytes) + ciphertext.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use rand::RngCore;

pub fn encrypt(key: &[u8; 32], plaintext: &str) -> Vec<u8> {
    let cipher = Aes256Gcm::new(key.into());
    let mut iv = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut iv);
    // aes-gcm appends the tag; Node stores it before the ciphertext.
    let sealed = cipher
        .encrypt(Nonce::from_slice(&iv), Payload { msg: plaintext.as_bytes(), aad: &[] })
        .expect("AES-GCM encryption");
    let (ciphertext, tag) = sealed.split_at(sealed.len() - 16);
    let mut out = Vec::with_capacity(12 + sealed.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(tag);
    out.extend_from_slice(ciphertext);
    out
}

#[derive(Debug)]
pub struct DecryptError;

impl std::fmt::Display for DecryptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unsupported state or unable to authenticate data")
    }
}

pub fn decrypt(key: &[u8; 32], data: &[u8]) -> Result<String, DecryptError> {
    if data.len() < 28 {
        return Err(DecryptError);
    }
    let (iv, rest) = data.split_at(12);
    let (tag, ciphertext) = rest.split_at(16);
    let mut sealed = Vec::with_capacity(rest.len());
    sealed.extend_from_slice(ciphertext);
    sealed.extend_from_slice(tag);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(iv), Payload { msg: &sealed, aad: &[] })
        .map_err(|_| DecryptError)?;
    String::from_utf8(plain).map_err(|_| DecryptError)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x11,
        0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    ];

    #[test]
    fn decrypts_what_node_encrypted() {
        let node = hex::decode("4d40a1692171aabc8ba69ad78a05b9194378d2b18c967483be6054471dc1792ab492f3f301").unwrap();
        assert_eq!(decrypt(&KEY, &node).unwrap(), "s3cr3t é");
    }

    #[test]
    fn round_trips_and_rejects_tampering() {
        let mut sealed = encrypt(&KEY, "hello");
        assert_eq!(decrypt(&KEY, &sealed).unwrap(), "hello");
        let last = sealed.len() - 1;
        sealed[last] ^= 1;
        assert!(decrypt(&KEY, &sealed).is_err());
    }
}
