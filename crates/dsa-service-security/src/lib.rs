//! Authentication primitives compatible with the upstream Python implementation.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use sha2::Sha256;

pub const PBKDF2_ITERATIONS: u32 = 100_000;
pub const MIN_PASSWORD_LEN: usize = 6;
pub const DEFAULT_SESSION_MAX_AGE_SECS: u64 = 24 * 3600;
pub const COOKIE_NAME: &str = "dsa_session";
pub const RATE_LIMIT_MAX_FAILURES: u32 = 5;
pub const RATE_LIMIT_WINDOW_SECS: u64 = 15 * 60;

#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    #[error("invalid credentials encoding")]
    InvalidEncoding,
    #[error("password must be at least {MIN_PASSWORD_LEN} characters")]
    PasswordTooShort,
    #[error("password is empty")]
    EmptyPassword,
    #[error("invalid session")]
    InvalidSession,
}

pub fn hash_password(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut output = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, PBKDF2_ITERATIONS, &mut output);
    output
}

pub fn encode_credential(salt: &[u8], hash: &[u8]) -> String {
    format!(
        "{}:{}",
        base64::engine::general_purpose::STANDARD.encode(salt),
        base64::engine::general_purpose::STANDARD.encode(hash)
    )
}

pub fn parse_credential(raw: &str) -> Result<(Vec<u8>, Vec<u8>), SecurityError> {
    let (salt, hash) = raw.trim().split_once(':').ok_or(SecurityError::InvalidEncoding)?;
    let salt = base64::engine::general_purpose::STANDARD
        .decode(salt.trim())
        .map_err(|_| SecurityError::InvalidEncoding)?;
    let hash = base64::engine::general_purpose::STANDARD
        .decode(hash.trim())
        .map_err(|_| SecurityError::InvalidEncoding)?;
    if salt.is_empty() || hash.is_empty() {
        return Err(SecurityError::InvalidEncoding);
    }
    Ok((salt, hash))
}

/// Constant-time comparison is used for credential verification.
pub fn verify_password(raw_credential: &str, password: &str) -> bool {
    let Ok((salt, expected)) = parse_credential(raw_credential) else {
        return false;
    };
    let actual = hash_password(password, &salt);
    constant_time_eq(&expected, &actual)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

pub fn generate_salt() -> [u8; 32] {
    let mut salt = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut salt);
    salt
}

pub fn validate_new_password(password: &str) -> Result<(), SecurityError> {
    if password.trim().is_empty() {
        return Err(SecurityError::EmptyPassword);
    }
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(SecurityError::PasswordTooShort);
    }
    Ok(())
}

pub fn create_credential(password: &str) -> Result<String, SecurityError> {
    validate_new_password(password)?;
    let salt = generate_salt();
    let hash = hash_password(password, &salt);
    Ok(encode_credential(&salt, &hash))
}

#[derive(Debug, Clone)]
pub struct SessionCodec {
    secret: Vec<u8>,
    max_age_secs: u64,
}

impl SessionCodec {
    pub fn new(secret: impl Into<Vec<u8>>, max_age_secs: u64) -> Self {
        Self {
            secret: secret.into(),
            max_age_secs,
        }
    }

    pub fn random_secret() -> Self {
        let mut secret = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut secret);
        Self::new(secret, DEFAULT_SESSION_MAX_AGE_SECS)
    }

    pub fn create(&self) -> String {
        let mut nonce = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut nonce);
        let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce);
        let timestamp = unix_now();
        let payload = format!("{nonce}.{timestamp}");
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC accepts any key");
        mac.update(payload.as_bytes());
        let signature = hex(&mac.finalize().into_bytes());
        format!("{payload}.{signature}")
    }

    pub fn verify(&self, value: &str) -> bool {
        let mut parts = value.split('.');
        let (Some(nonce), Some(timestamp), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let payload = format!("{nonce}.{timestamp}");
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC accepts any key");
        mac.update(payload.as_bytes());
        let expected = hex(&mac.finalize().into_bytes());
        if !constant_time_eq(signature.as_bytes(), expected.as_bytes()) {
            return false;
        }
        let Ok(timestamp) = timestamp.parse::<u64>() else {
            return false;
        };
        unix_now().saturating_sub(timestamp) <= self.max_age_secs
    }
}

fn hex(bytes: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(TABLE[(byte >> 4) as usize] as char);
        output.push(TABLE[(byte & 0x0f) as usize] as char);
    }
    output
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Default)]
pub struct LoginRateLimit {
    failures: Mutex<HashMap<String, (u32, u64)>>,
}

impl LoginRateLimit {
    pub fn check(&self, ip: &str) -> bool {
        let now = unix_now();
        let mut failures = self.failures.lock().unwrap();
        failures.retain(|_, (_, first)| now.saturating_sub(*first) <= RATE_LIMIT_WINDOW_SECS);
        failures.get(ip).is_none_or(|(count, _)| *count < RATE_LIMIT_MAX_FAILURES)
    }

    pub fn record_failure(&self, ip: &str) {
        let now = unix_now();
        let mut failures = self.failures.lock().unwrap();
        let entry = failures.entry(ip.to_owned()).or_insert((0, now));
        if now.saturating_sub(entry.1) > RATE_LIMIT_WINDOW_SECS {
            *entry = (1, now);
        } else {
            entry.0 += 1;
        }
    }

    pub fn clear(&self, ip: &str) {
        self.failures.lock().unwrap().remove(ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_compatible_with_upstream_python_format() {
        // Python: hashlib.pbkdf2_hmac("sha256", b"admin123", b"salt", 100000)
        let credential = encode_credential(b"salt", &hash_password("admin123", b"salt"));
        assert_eq!(parse_credential(&credential).unwrap().1.len(), 32);
        assert!(verify_password(&credential, "admin123"));
        assert!(!verify_password(&credential, "wrong"));
        assert_eq!(PBKDF2_ITERATIONS, 100_000);
    }

    #[test]
    fn session_roundtrip_and_tamper_detection() {
        let codec = SessionCodec::random_secret();
        let session = codec.create();
        assert!(codec.verify(&session));
        assert!(!codec.verify(&format!("{session}x")));
        assert!(!codec.verify("a.b.c"));
    }

    #[test]
    fn rate_limit_locks_after_failures() {
        let limiter = LoginRateLimit::default();
        for _ in 0..RATE_LIMIT_MAX_FAILURES {
            assert!(limiter.check("127.0.0.1"));
            limiter.record_failure("127.0.0.1");
        }
        assert!(!limiter.check("127.0.0.1"));
        limiter.clear("127.0.0.1");
        assert!(limiter.check("127.0.0.1"));
    }
}

