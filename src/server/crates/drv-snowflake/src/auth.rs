//! Key-pair authentication (`auth_keypair.js`): an RS256 JWT signed with the
//! user's private key, identified by the SHA-256 fingerprint of its public key.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use dblumi_driver::{DriverError, DriverResult};
use ring::signature::{KeyPair, RsaKeyPair, RSA_PKCS1_SHA256};
use sha2::{Digest, Sha256};

/// `LIFETIME` (120 s) in ms: the SDK sends `iat`/`exp` from `Date.now()`.
const LIFETIME_MS: i64 = 120_000;

fn der_len(len: usize) -> Vec<u8> {
    if len < 0x80 {
        return vec![len as u8];
    }
    let bytes: Vec<u8> = len.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
    let mut out = vec![0x80 | bytes.len() as u8];
    out.extend(bytes);
    out
}

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    out.extend(der_len(content.len()));
    out.extend_from_slice(content);
    out
}

/// SubjectPublicKeyInfo of an RSA public key (PKCS#1 `RSAPublicKey`).
fn spki(pkcs1: &[u8]) -> Vec<u8> {
    // SEQUENCE { OID rsaEncryption, NULL }
    let algorithm: &[u8] = &[0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut bits = vec![0u8];
    bits.extend_from_slice(pkcs1);
    let mut content = algorithm.to_vec();
    content.extend(der(0x03, &bits));
    der(0x30, &content)
}

fn pem_der(pem: &str) -> DriverResult<(String, Vec<u8>)> {
    let label = pem
        .lines()
        .find_map(|l| l.trim().strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")))
        .unwrap_or("")
        .to_string();
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let bytes = STANDARD.decode(body).map_err(|e| key_error(&e.to_string()))?;
    Ok((label, bytes))
}

fn key_error(detail: &str) -> DriverError {
    DriverError::new(format!("Invalid private key: {detail}")).with_code("404026")
}

pub struct KeyPairAuth {
    key: RsaKeyPair,
    fingerprint: String,
}

impl KeyPairAuth {
    pub fn from_pem(pem: &str) -> DriverResult<Self> {
        let (label, der) = pem_der(pem)?;
        let key = match label.as_str() {
            "PRIVATE KEY" => RsaKeyPair::from_pkcs8(&der),
            "RSA PRIVATE KEY" => RsaKeyPair::from_der(&der),
            // An encrypted key needs `privateKeyPass`, which dblumi never sets.
            _ => return Err(key_error("encrypted private keys are not supported (no passphrase)")),
        }
        .map_err(|e| key_error(&e.to_string()))?;
        let digest = Sha256::digest(spki(key.public_key().as_ref()));
        Ok(Self { key, fingerprint: format!("SHA256:{}", STANDARD.encode(digest)) })
    }

    /// The `TOKEN` of the login request.
    pub fn jwt(&self, account: &str, user: &str, now_ms: i64) -> DriverResult<String> {
        let account = account.to_uppercase();
        let user = user.to_uppercase();
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = serde_json::json!({
            "iss": format!("{account}.{user}.{}", self.fingerprint),
            "sub": format!("{account}.{user}"),
            "iat": now_ms,
            "exp": now_ms + LIFETIME_MS,
        });
        let signing_input = format!("{header}.{}", URL_SAFE_NO_PAD.encode(payload.to_string()));
        let mut sig = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(&RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), signing_input.as_bytes(), &mut sig)
            .map_err(|_| key_error("signing failed"))?;
        Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_der_lengths() {
        assert_eq!(der_len(5), vec![5]);
        assert_eq!(der_len(0x80), vec![0x81, 0x80]);
        assert_eq!(der_len(270), vec![0x82, 0x01, 0x0e]);
    }

    #[test]
    fn rejects_garbage_and_encrypted_keys() {
        let enc = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nAAAA\n-----END ENCRYPTED PRIVATE KEY-----\n";
        assert!(KeyPairAuth::from_pem(enc).is_err());
        let bad = "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n";
        assert_eq!(KeyPairAuth::from_pem(bad).err().unwrap().code.as_deref(), Some("404026"));
    }
}
