//! Admin password verification and signed session cookies.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::error::AuthError;

type HmacSha256 = Hmac<Sha256>;

/// Cookie name used by the self-hosted admin UI.
pub const ADMIN_SESSION_COOKIE_NAME: &str = "router_admin_session";

/// Default admin session lifetime (7 days), matching upstream.
pub const DEFAULT_ADMIN_SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// External id for the seed / dashboard installation.
pub const ADMIN_INSTALLATION_EXTERNAL_ID: &str = "__router_admin__";

/// Display name for the seed / dashboard installation.
pub const ADMIN_INSTALLATION_NAME: &str = "Dashboard";

const ADMIN_SESSION_LABEL: &[u8] = b"router-admin-session-v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct AdminClaims {
    sub: String,
    iat: i64,
    exp: i64,
}

/// Verified admin principal from a session cookie/token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminPrincipal {
    pub subject: String,
    pub expires_at_unix: i64,
}

/// HMAC-signed admin session helper derived from `ROUTER_ADMIN_PASSWORD`.
#[derive(Debug, Clone)]
pub struct AdminAuth {
    /// Fixed-length HMAC key; plaintext password is not retained.
    session_key: [u8; 32],
}

impl AdminAuth {
    /// Build from a configured admin password. Empty passwords are rejected.
    pub fn new(password: impl AsRef<str>) -> Result<Self, AuthError> {
        let password = password.as_ref();
        if password.is_empty() {
            return Err(AuthError::AdminPasswordNotConfigured);
        }
        Ok(Self {
            session_key: derive_session_key(password),
        })
    }

    /// Constant-time password check via fixed-length session-key derivation.
    pub fn verify_password(&self, password: &str) -> Result<(), AuthError> {
        let candidate = derive_session_key(password);
        let ok: bool = self.session_key.ct_eq(&candidate).into();
        if ok {
            Ok(())
        } else {
            Err(AuthError::AdminSessionInvalid)
        }
    }

    /// Issue a signed admin session token (`payload.sig`, base64url).
    pub fn issue_session(&self) -> Result<(String, i64), AuthError> {
        self.issue_session_at(now_unix(), DEFAULT_ADMIN_SESSION_TTL)
    }

    /// Issue a session with an explicit clock (tests).
    pub fn issue_session_at(
        &self,
        now_unix: i64,
        ttl: Duration,
    ) -> Result<(String, i64), AuthError> {
        let expires_at = now_unix + i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX);
        let claims = AdminClaims {
            sub: "admin".to_string(),
            iat: now_unix,
            exp: expires_at,
        };
        let payload = serde_json::to_vec(&claims)
            .map_err(|err| AuthError::Failed(format!("marshal admin claims: {err}")))?;
        let encoded_payload = URL_SAFE_NO_PAD.encode(payload);
        let mut mac =
            HmacSha256::new_from_slice(&self.session_key).expect("HMAC accepts any key length");
        mac.update(encoded_payload.as_bytes());
        let encoded_sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok((format!("{encoded_payload}.{encoded_sig}"), expires_at))
    }

    /// Verify a signed admin session token.
    pub fn verify_session(&self, token: &str) -> Result<AdminPrincipal, AuthError> {
        self.verify_session_at(token, now_unix())
    }

    /// Verify a session with an explicit clock (tests).
    pub fn verify_session_at(
        &self,
        token: &str,
        now_unix: i64,
    ) -> Result<AdminPrincipal, AuthError> {
        let (encoded_payload, encoded_sig) = token
            .split_once('.')
            .filter(|(p, s)| !p.is_empty() && !s.is_empty())
            .ok_or(AuthError::AdminSessionInvalid)?;

        let got_sig = URL_SAFE_NO_PAD
            .decode(encoded_sig)
            .map_err(|_| AuthError::AdminSessionInvalid)?;

        let mut mac =
            HmacSha256::new_from_slice(&self.session_key).expect("HMAC accepts any key length");
        mac.update(encoded_payload.as_bytes());
        let want_sig = mac.finalize().into_bytes();
        if !bool::from(got_sig.as_slice().ct_eq(want_sig.as_slice())) {
            return Err(AuthError::AdminSessionInvalid);
        }

        let payload = URL_SAFE_NO_PAD
            .decode(encoded_payload)
            .map_err(|_| AuthError::AdminSessionInvalid)?;
        let claims: AdminClaims =
            serde_json::from_slice(&payload).map_err(|_| AuthError::AdminSessionInvalid)?;

        if now_unix >= claims.exp {
            return Err(AuthError::AdminSessionInvalid);
        }

        Ok(AdminPrincipal {
            subject: claims.sub,
            expires_at_unix: claims.exp,
        })
    }
}

fn derive_session_key(password: &str) -> [u8; 32] {
    let mut mac =
        HmacSha256::new_from_slice(password.as_bytes()).expect("HMAC accepts any key length");
    mac.update(ADMIN_SESSION_LABEL);
    let digest = mac.finalize().into_bytes();
    let mut session_key = [0u8; 32];
    session_key.copy_from_slice(&digest);
    session_key
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip_constant_time_path() {
        let auth = AdminAuth::new("secret").unwrap();
        assert!(auth.verify_password("secret").is_ok());
        assert!(matches!(
            auth.verify_password("nope"),
            Err(AuthError::AdminSessionInvalid)
        ));
    }

    #[test]
    fn session_round_trip() {
        let auth = AdminAuth::new("secret").unwrap();
        let (token, exp) = auth
            .issue_session_at(1_700_000_000, Duration::from_secs(60))
            .unwrap();
        let principal = auth.verify_session_at(&token, 1_700_000_010).unwrap();
        assert_eq!(principal.subject, "admin");
        assert_eq!(principal.expires_at_unix, exp);
    }

    #[test]
    fn session_rejects_tamper_and_expiry() {
        let auth = AdminAuth::new("secret").unwrap();
        let (token, _) = auth
            .issue_session_at(1_700_000_000, Duration::from_secs(10))
            .unwrap();
        assert!(auth.verify_session_at(&token, 1_700_000_020).is_err());

        let mut bad = token.clone();
        bad.push('x');
        assert!(auth.verify_session_at(&bad, 1_700_000_001).is_err());

        let other = AdminAuth::new("other").unwrap();
        assert!(other.verify_session_at(&token, 1_700_000_001).is_err());
    }

    #[test]
    fn empty_password_rejected() {
        assert!(matches!(
            AdminAuth::new(""),
            Err(AuthError::AdminPasswordNotConfigured)
        ));
    }

    #[test]
    fn default_session_ttl_is_seven_days() {
        assert_eq!(
            DEFAULT_ADMIN_SESSION_TTL.as_secs(),
            7 * 24 * 60 * 60,
            "admin sessions must last exactly seven days"
        );
    }

    #[test]
    fn issue_session_uses_live_clock_and_verifies() {
        let auth = AdminAuth::new("secret").unwrap();
        let before = now_unix();
        let (token, exp) = auth.issue_session().unwrap();
        let after = now_unix();

        assert!(token.contains('.'), "token must be payload.sig");
        assert!(token.len() > 10);
        assert!(exp >= before + i64::try_from(DEFAULT_ADMIN_SESSION_TTL.as_secs()).unwrap());
        assert!(exp <= after + i64::try_from(DEFAULT_ADMIN_SESSION_TTL.as_secs()).unwrap() + 1);

        let principal = auth.verify_session(&token).unwrap();
        assert_eq!(principal.subject, "admin");
        assert_eq!(principal.expires_at_unix, exp);
    }

    #[test]
    fn verify_session_rejects_empty_payload_or_signature_parts() {
        let auth = AdminAuth::new("secret").unwrap();
        // Empty payload / empty sig must fail closed (kills `!p.is_empty() && !s.is_empty()` → `||`).
        assert!(matches!(
            auth.verify_session_at(".sig", 1_700_000_000),
            Err(AuthError::AdminSessionInvalid)
        ));
        assert!(matches!(
            auth.verify_session_at("abc.", 1_700_000_000),
            Err(AuthError::AdminSessionInvalid)
        ));
        assert!(matches!(
            auth.verify_session_at(".", 1_700_000_000),
            Err(AuthError::AdminSessionInvalid)
        ));
        assert!(matches!(
            auth.verify_session_at("nosplit", 1_700_000_000),
            Err(AuthError::AdminSessionInvalid)
        ));
    }
}
