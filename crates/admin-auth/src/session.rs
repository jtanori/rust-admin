//! Stateless signed session tokens.
//!
//! A token is `base64url(json claims) "." base64url(HMAC-SHA256)`. The server
//! never stores session state; the HMAC is what makes the claims trustworthy,
//! and `exp` bounds their lifetime. Cookies are built by the Axum layer with
//! `HttpOnly`, `SameSite=Lax` and `Path=/`.

use admin_core::Role;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_TTL_SECS: u64 = 60 * 60 * 12;
pub const MIN_SECRET_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionClaims {
    /// User id (`usr_...`).
    pub sub: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    /// Expiry as a Unix timestamp in seconds.
    pub exp: u64,
    /// Issued-at, for the audit trail.
    pub iat: u64,
}

impl SessionClaims {
    pub fn is_expired(&self, now: u64) -> bool {
        self.exp <= now
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    SecretTooShort { min: usize },
    Malformed,
    BadSignature,
    Expired,
    NotYetValid,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SecretTooShort { min } => {
                write!(f, "session secret must be at least {min} bytes")
            }
            Self::Malformed => write!(f, "session token is malformed"),
            Self::BadSignature => write!(f, "session token signature does not match"),
            Self::Expired => write!(f, "session has expired"),
            Self::NotYetValid => write!(f, "session is not valid yet"),
        }
    }
}

impl std::error::Error for SessionError {}

/// Signs and verifies session tokens with HMAC-SHA256.
#[derive(Clone)]
pub struct SessionSigner {
    secret: Vec<u8>,
    ttl_secs: u64,
}

impl SessionSigner {
    pub fn new(secret: impl AsRef<[u8]>, ttl_secs: u64) -> Result<Self, SessionError> {
        let secret = secret.as_ref().to_vec();
        if secret.len() < MIN_SECRET_LEN {
            return Err(SessionError::SecretTooShort {
                min: MIN_SECRET_LEN,
            });
        }
        Ok(Self {
            secret,
            ttl_secs: ttl_secs.max(60),
        })
    }

    /// Random 32-byte secret, for `AdminAxumRouter::secure_auth_ephemeral`.
    pub fn random_secret() -> Vec<u8> {
        use rand::RngCore;
        let mut bytes = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        bytes
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl_secs
    }

    pub fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0)
    }

    pub fn issue(&self, user_id: &str, email: &str, name: &str, role: Role) -> String {
        let now = Self::now();
        let claims = SessionClaims {
            sub: user_id.to_string(),
            email: email.to_string(),
            name: name.to_string(),
            role,
            exp: now + self.ttl_secs,
            iat: now,
        };
        self.issue_claims(&claims)
    }

    pub fn issue_claims(&self, claims: &SessionClaims) -> String {
        let payload = serde_json::to_vec(claims).unwrap_or_default();
        let encoded = URL_SAFE_NO_PAD.encode(&payload);
        let signature = self.sign(encoded.as_bytes());
        format!("{encoded}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    pub fn verify(&self, token: &str) -> Result<SessionClaims, SessionError> {
        self.verify_at(token, Self::now())
    }

    /// `now` is injectable so expiry can be tested deterministically.
    pub fn verify_at(&self, token: &str, now: u64) -> Result<SessionClaims, SessionError> {
        let (encoded, signature) = token.split_once('.').ok_or(SessionError::Malformed)?;
        let provided = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| SessionError::Malformed)?;
        let expected = self.sign(encoded.as_bytes());

        // Constant-time comparison.
        if provided.len() != expected.len()
            || provided
                .iter()
                .zip(expected.iter())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                != 0
        {
            return Err(SessionError::BadSignature);
        }

        let payload = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| SessionError::Malformed)?;
        let claims: SessionClaims =
            serde_json::from_slice(&payload).map_err(|_| SessionError::Malformed)?;

        if claims.is_expired(now) {
            return Err(SessionError::Expired);
        }
        if claims.iat > now + 300 {
            return Err(SessionError::NotYetValid);
        }
        Ok(claims)
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        let mut mac =
            HmacSha256::new_from_slice(&self.secret).expect("HMAC accepts keys of any size");
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> SessionSigner {
        SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap()
    }

    #[test]
    fn round_trips_claims() {
        let signer = signer();
        let token = signer.issue("usr_1", "ada@example.com", "Ada", Role::Admin);
        let claims = signer.verify(&token).unwrap();
        assert_eq!(claims.sub, "usr_1");
        assert_eq!(claims.email, "ada@example.com");
        assert_eq!(claims.role, Role::Admin);
    }

    #[test]
    fn rejects_tampered_payload() {
        let signer = signer();
        let token = signer.issue("usr_1", "ada@example.com", "Ada", Role::Viewer);
        let (_, signature) = token.split_once('.').unwrap();
        let forged_payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&SessionClaims {
                sub: "usr_1".into(),
                email: "ada@example.com".into(),
                name: "Ada".into(),
                role: Role::Admin,
                exp: SessionSigner::now() + 3600,
                iat: SessionSigner::now(),
            })
            .unwrap(),
        );
        let forged = format!("{forged_payload}.{signature}");
        assert_eq!(signer.verify(&forged), Err(SessionError::BadSignature));
    }

    #[test]
    fn rejects_a_different_key() {
        let token = signer().issue("usr_1", "ada@example.com", "Ada", Role::Admin);
        let other = SessionSigner::new("another-32-byte-secret-0987654321", 3600).unwrap();
        assert_eq!(other.verify(&token), Err(SessionError::BadSignature));
    }

    #[test]
    fn expiry_is_enforced() {
        let signer = signer();
        let claims = SessionClaims {
            sub: "usr_1".into(),
            email: "ada@example.com".into(),
            name: "Ada".into(),
            role: Role::Admin,
            exp: 1_000,
            iat: 500,
        };
        let token = signer.issue_claims(&claims);
        assert!(signer.verify_at(&token, 999).is_ok());
        assert_eq!(signer.verify_at(&token, 1_001), Err(SessionError::Expired));
    }

    #[test]
    fn short_secrets_are_rejected() {
        // `SessionSigner` deliberately does not implement `Debug` (it holds the
        // signing key), so compare the error through `Option`.
        assert_eq!(
            SessionSigner::new("too-short", 3600).err(),
            Some(SessionError::SecretTooShort {
                min: MIN_SECRET_LEN
            })
        );
    }

    #[test]
    fn malformed_tokens_are_rejected() {
        let signer = signer();
        assert_eq!(signer.verify("garbage"), Err(SessionError::Malformed));
        assert_eq!(signer.verify("a.b"), Err(SessionError::Malformed));
        assert_eq!(
            signer.verify(&format!("{}.{}", URL_SAFE_NO_PAD.encode("{}"), "!!!")),
            Err(SessionError::Malformed)
        );
    }
}
