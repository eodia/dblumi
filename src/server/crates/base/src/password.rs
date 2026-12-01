//! Password hashes: argon2id PHC strings, with the defaults of
//! `@node-rs/argon2` (m=19456, t=2, p=1) — the same as the `argon2` crate.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};

pub fn hash(password: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2 hashing")
        .to_string()
}

pub fn verify(phc: &str, password: &str) -> bool {
    PasswordHash::new(phc)
        .map(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
        .unwrap_or(false)
}

/// Hashing is CPU-bound: off the async workers.
pub async fn hash_async(password: String) -> String {
    tokio::task::spawn_blocking(move || hash(&password)).await.expect("argon2 task")
}

pub async fn verify_async(phc: String, password: String) -> bool {
    tokio::task::spawn_blocking(move || verify(&phc, &password)).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_a_node_hash() {
        let node = "$argon2id$v=19$m=19456,t=2,p=1$C+xnnTIgRKZjXBsqXPuC6A$gXO9HNuKKT3XozmRqXaRS0a/ieWzwCrz63VM6Z7OG6o";
        assert!(verify(node, "correct horse"));
        assert!(!verify(node, "wrong"));
    }

    #[test]
    fn hashes_with_node_parameters() {
        let h = hash("pw");
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify(&h, "pw"));
        assert!(!verify("not a hash", "pw"));
    }
}
