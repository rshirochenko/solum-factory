//! Admin password verification and signed session cookies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

/// Max failed admin login attempts per peer IP before lockout (upstream).
pub const ADMIN_LOGIN_MAX_FAILURES: u32 = 5;

/// How long failed-login counters stick per peer IP (upstream: 5 minutes).
pub const ADMIN_LOGIN_FAILURE_TTL: Duration = Duration::from_secs(300);

const ADMIN_LOGIN_FAILURE_CAPACITY: usize = 1024;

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

#[derive(Debug, Clone)]
struct FailureEntry {
    count: u32,
    expires_at: Instant,
}

#[derive(Debug, Default)]
struct LoginFailureTracker {
    entries: HashMap<String, FailureEntry>,
}

impl LoginFailureTracker {
    fn failure_count(&mut self, ip: &str, now: Instant) -> u32 {
        match self.entries.get(ip) {
            Some(entry) if entry.expires_at > now => entry.count,
            Some(_) => {
                self.entries.remove(ip);
                0
            }
            None => 0,
        }
    }

    fn record_failure(&mut self, ip: &str, now: Instant) {
        self.evict_expired(now);
        if self.entries.len() >= ADMIN_LOGIN_FAILURE_CAPACITY && !self.entries.contains_key(ip) {
            // Bound memory: drop an arbitrary entry when at capacity.
            if let Some(victim) = self.entries.keys().next().cloned() {
                self.entries.remove(&victim);
            }
        }
        let count = self.failure_count(ip, now).saturating_add(1);
        self.entries.insert(
            ip.to_string(),
            FailureEntry {
                count,
                expires_at: now + ADMIN_LOGIN_FAILURE_TTL,
            },
        );
    }

    fn clear(&mut self, ip: &str) {
        self.entries.remove(ip);
    }

    fn evict_expired(&mut self, now: Instant) {
        self.entries.retain(|_, entry| entry.expires_at > now);
    }
}

/// HMAC-signed admin session helper derived from `ROUTER_ADMIN_PASSWORD`.
#[derive(Debug, Clone)]
pub struct AdminAuth {
    /// Fixed-length HMAC key; plaintext password is not retained.
    session_key: [u8; 32],
    /// Per-peer login failure counters (shared across clones).
    login_failures: Arc<Mutex<LoginFailureTracker>>,
}

impl AdminAuth {
    /// Build from a configured admin password. Empty passwords are rejected.
    pub fn new(password: impl AsRef<str>) -> Result<Self, AuthError> {
        let password = password.as_ref();
        if password.is_empty() {
            return Err(AuthError::AdminPasswordNotConfigured);
        }
        Ok(Self {
            session_key: derive_session_key(password)?,
            login_failures: Arc::new(Mutex::new(LoginFailureTracker::default())),
        })
    }

    /// Constant-time password check via fixed-length session-key derivation.
    pub fn verify_password(&self, password: &str) -> Result<(), AuthError> {
        let candidate = derive_session_key(password)?;
        let ok: bool = self.session_key.ct_eq(&candidate).into();
        if ok {
            Ok(())
        } else {
            Err(AuthError::AdminSessionInvalid)
        }
    }

    /// Verify the admin password while honouring a per-peer IP lockout.
    ///
    /// The lockout check, password verification, and failure counter update run
    /// under a single mutex so concurrent guesses cannot race past
    /// [`ADMIN_LOGIN_MAX_FAILURES`]. Empty `remote_ip` skips rate limiting
    /// (matching upstream when the peer address is unavailable).
    pub fn verify_password_from_ip(
        &self,
        remote_ip: &str,
        password: &str,
    ) -> Result<(), AuthError> {
        let Ok(mut guard) = self.login_failures.lock() else {
            return Err(AuthError::Failed("admin login lock poisoned".into()));
        };
        let now = Instant::now();
        if !remote_ip.is_empty() && guard.failure_count(remote_ip, now) >= ADMIN_LOGIN_MAX_FAILURES
        {
            return Err(AuthError::AdminLoginRateLimited);
        }
        match self.verify_password(password) {
            Ok(()) => {
                if !remote_ip.is_empty() {
                    guard.clear(remote_ip);
                }
                Ok(())
            }
            Err(err) => {
                if !remote_ip.is_empty() && matches!(err, AuthError::AdminSessionInvalid) {
                    guard.record_failure(remote_ip, now);
                }
                Err(err)
            }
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
        let mut mac = hmac_sha256(&self.session_key)?;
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

        let mut mac = hmac_sha256(&self.session_key)?;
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

fn hmac_sha256(key: &[u8]) -> Result<HmacSha256, AuthError> {
    HmacSha256::new_from_slice(key).map_err(|err| AuthError::Failed(format!("HMAC key: {err}")))
}

fn derive_session_key(password: &str) -> Result<[u8; 32], AuthError> {
    let mut mac = hmac_sha256(password.as_bytes())?;
    mac.update(ADMIN_SESSION_LABEL);
    let digest = mac.finalize().into_bytes();
    let mut session_key = [0u8; 32];
    session_key.copy_from_slice(&digest);
    Ok(session_key)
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
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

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

    #[test]
    fn verify_password_from_ip_locks_out_after_max_failures() {
        let auth = AdminAuth::new("secret").unwrap();
        let ip = "203.0.113.10";
        for _ in 0..ADMIN_LOGIN_MAX_FAILURES {
            assert!(matches!(
                auth.verify_password_from_ip(ip, "wrong"),
                Err(AuthError::AdminSessionInvalid)
            ));
        }
        assert!(matches!(
            auth.verify_password_from_ip(ip, "wrong"),
            Err(AuthError::AdminLoginRateLimited)
        ));
        assert!(matches!(
            auth.verify_password_from_ip(ip, "secret"),
            Err(AuthError::AdminLoginRateLimited)
        ));
    }

    #[test]
    fn login_failure_ttl_is_exactly_five_minutes() {
        assert_eq!(
            ADMIN_LOGIN_FAILURE_TTL,
            Duration::from_secs(300),
            "upstream admin login failure TTL is five minutes"
        );
    }

    #[test]
    fn verify_password_from_ip_success_clears_failures() {
        let auth = AdminAuth::new("secret").unwrap();
        let ip = "203.0.113.11";
        assert!(matches!(
            auth.verify_password_from_ip(ip, "wrong"),
            Err(AuthError::AdminSessionInvalid)
        ));
        assert!(auth.verify_password_from_ip(ip, "secret").is_ok());
        // After a success, the counter resets: exactly MAX failures evaluate,
        // then lockout (kills clear→noop and inverted empty-IP clear guards).
        let mut invalid = 0u32;
        let mut limited = 0u32;
        for _ in 0..(ADMIN_LOGIN_MAX_FAILURES + 1) {
            match auth.verify_password_from_ip(ip, "wrong") {
                Err(AuthError::AdminSessionInvalid) => invalid += 1,
                Err(AuthError::AdminLoginRateLimited) => limited += 1,
                other => panic!("unexpected: {other:?}"),
            }
        }
        assert_eq!(invalid, ADMIN_LOGIN_MAX_FAILURES);
        assert_eq!(limited, 1);
    }

    #[test]
    fn empty_peer_ip_skips_lockout_and_does_not_record() {
        let auth = AdminAuth::new("secret").unwrap();
        for _ in 0..(ADMIN_LOGIN_MAX_FAILURES + 5) {
            assert!(matches!(
                auth.verify_password_from_ip("", "wrong"),
                Err(AuthError::AdminSessionInvalid)
            ));
        }
        // Empty peer must not create a tracker row (kills `&&`→`||` on record).
        {
            let guard = auth.login_failures.lock().expect("lock");
            assert!(
                !guard.entries.contains_key(""),
                "empty peer IP must not be recorded"
            );
            assert!(guard.entries.is_empty());
        }
        // A real IP starts from a clean counter.
        assert!(matches!(
            auth.verify_password_from_ip("203.0.113.50", "wrong"),
            Err(AuthError::AdminSessionInvalid)
        ));
    }

    #[test]
    fn failure_tracker_treats_expired_and_boundary_as_zero() {
        let mut tracker = LoginFailureTracker::default();
        let now = Instant::now();
        tracker.entries.insert(
            "expired".into(),
            FailureEntry {
                count: ADMIN_LOGIN_MAX_FAILURES,
                expires_at: now,
            },
        );
        // `expires_at > now` (not >=): exact boundary is expired.
        assert_eq!(tracker.failure_count("expired", now), 0);
        assert!(!tracker.entries.contains_key("expired"));

        tracker.entries.insert(
            "fresh".into(),
            FailureEntry {
                count: 2,
                expires_at: now + Duration::from_secs(1),
            },
        );
        assert_eq!(tracker.failure_count("fresh", now), 2);
    }

    #[test]
    fn failure_tracker_evict_expired_uses_strict_greater_than() {
        let mut tracker = LoginFailureTracker::default();
        let now = Instant::now();
        tracker.entries.insert(
            "boundary".into(),
            FailureEntry {
                count: 1,
                expires_at: now,
            },
        );
        tracker.entries.insert(
            "alive".into(),
            FailureEntry {
                count: 1,
                expires_at: now + Duration::from_millis(5),
            },
        );
        tracker.evict_expired(now);
        assert!(!tracker.entries.contains_key("boundary"));
        assert!(tracker.entries.contains_key("alive"));
    }

    #[test]
    fn failure_tracker_clear_removes_entry() {
        let mut tracker = LoginFailureTracker::default();
        let now = Instant::now();
        tracker.record_failure("ip", now);
        assert_eq!(tracker.failure_count("ip", now), 1);
        tracker.clear("ip");
        assert_eq!(tracker.failure_count("ip", now), 0);
    }

    #[test]
    fn failure_tracker_under_capacity_does_not_drop_peers() {
        let mut tracker = LoginFailureTracker::default();
        let now = Instant::now();
        tracker.record_failure("a", now);
        tracker.record_failure("b", now);
        tracker.record_failure("c", now);
        assert!(tracker.entries.contains_key("a"));
        assert!(tracker.entries.contains_key("b"));
        assert!(tracker.entries.contains_key("c"));
        assert_eq!(tracker.entries.len(), 3);
    }

    #[test]
    fn failure_tracker_at_capacity_new_ip_does_not_grow_past_cap() {
        let mut tracker = LoginFailureTracker::default();
        let now = Instant::now();
        for i in 0..ADMIN_LOGIN_FAILURE_CAPACITY {
            tracker.entries.insert(
                format!("ip-{i}"),
                FailureEntry {
                    count: 1,
                    expires_at: now + Duration::from_secs(60),
                },
            );
        }
        assert_eq!(tracker.entries.len(), ADMIN_LOGIN_FAILURE_CAPACITY);
        tracker.record_failure("brand-new", now);
        assert!(
            tracker.entries.len() <= ADMIN_LOGIN_FAILURE_CAPACITY,
            "capacity bound must hold after inserting a new peer"
        );
        assert!(tracker.entries.contains_key("brand-new"));
    }

    #[test]
    fn verify_password_from_ip_parallel_guesses_honour_lockout() {
        let auth = AdminAuth::new("secret").unwrap();
        let ip = "203.0.113.12";
        const GOROUTINES: u32 = 200;

        let start = Arc::new(std::sync::Barrier::new(GOROUTINES as usize));
        let invalid = Arc::new(AtomicU32::new(0));
        let rate_limited = Arc::new(AtomicU32::new(0));
        let other = Arc::new(AtomicU32::new(0));

        let mut handles = Vec::with_capacity(GOROUTINES as usize);
        for _ in 0..GOROUTINES {
            let auth = auth.clone();
            let start = Arc::clone(&start);
            let invalid = Arc::clone(&invalid);
            let rate_limited = Arc::clone(&rate_limited);
            let other = Arc::clone(&other);
            handles.push(thread::spawn(move || {
                start.wait();
                match auth.verify_password_from_ip(ip, "wrong-password") {
                    Err(AuthError::AdminSessionInvalid) => {
                        invalid.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(AuthError::AdminLoginRateLimited) => {
                        rate_limited.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {
                        other.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }));
        }

        for handle in handles {
            handle.join().expect("thread");
        }

        assert_eq!(
            invalid.load(Ordering::Relaxed),
            ADMIN_LOGIN_MAX_FAILURES,
            "exactly ADMIN_LOGIN_MAX_FAILURES guesses may be evaluated"
        );
        assert_eq!(
            rate_limited.load(Ordering::Relaxed),
            GOROUTINES - ADMIN_LOGIN_MAX_FAILURES,
            "remaining guesses must be rate limited"
        );
        assert_eq!(other.load(Ordering::Relaxed), 0, "no unexpected errors");
    }
}
