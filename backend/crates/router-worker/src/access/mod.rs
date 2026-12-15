//! Cloudflare Access JWT verification (Zero Trust).
//!
//! Pure Rust RS256 checks against a JWKS document. Used by the Worker to
//! gate `/ui` and `/admin*` behind `Cf-Access-Jwt-Assertion`. Team domain and
//! AUD are never hardcoded — callers pass them from Worker vars.
//!
//! Env-bound JWKS fetch / HTTP gate lives in [`gate`] (wasm32 only).

#[cfg(target_arch = "wasm32")]
pub mod gate;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::sha2::Sha256;
use rsa::signature::Verifier;
use rsa::{BoxedUint, PublicKey};
use serde::Deserialize;
use serde_json::Value;

/// Header Cloudflare Access attaches after a successful identity check.
pub const ACCESS_JWT_HEADER: &str = "cf-access-jwt-assertion";

/// Worker var: team domain (`myteam` or `https://myteam.cloudflareaccess.com`).
pub const VAR_TEAM_DOMAIN: &str = "CF_ACCESS_TEAM_DOMAIN";

/// Worker var: Access application AUD tag.
pub const VAR_AUD: &str = "CF_ACCESS_AUD";

/// Clock skew leeway for `exp` / `nbf` / `iat` (seconds).
pub const LEEWAY_SECS: u64 = 60;

/// Paths that must present a valid Access JWT (fail closed if unset/invalid).
#[must_use]
pub fn requires_access(path: &str) -> bool {
    path == "/ui" || path == "/" || path == "/admin" || path.starts_with("/admin/")
}

/// Normalized Access policy (issuer URL + audience).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessConfig {
    /// `https://<team>.cloudflareaccess.com` (no trailing slash).
    pub issuer: String,
    pub audience: String,
}

impl AccessConfig {
    /// Build from Worker vars. Empty team domain or audience → [`AccessError::MissingConfig`].
    pub fn from_parts(team_domain: &str, audience: &str) -> Result<Self, AccessError> {
        let audience = audience.trim();
        if audience.is_empty() {
            return Err(AccessError::MissingConfig);
        }
        let issuer = normalize_issuer(team_domain)?;
        Ok(Self {
            issuer,
            audience: audience.to_string(),
        })
    }

    /// JWKS URL for this team (`…/cdn-cgi/access/certs`).
    #[must_use]
    pub fn certs_url(&self) -> String {
        format!("{}/cdn-cgi/access/certs", self.issuer)
    }
}

/// Identity claims extracted after a successful verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessIdentity {
    pub email: Option<String>,
    pub sub: String,
    /// Present on Access service tokens.
    pub common_name: Option<String>,
}

impl AccessIdentity {
    /// True when this looks like an Access service token (machine caller).
    #[must_use]
    pub fn is_service_token(&self) -> bool {
        self.common_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }
}

/// Denial / parse failure reasons (mapped to HTTP 403 by the Worker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessError {
    MissingConfig,
    MissingToken,
    MalformedToken,
    UnsupportedAlgorithm,
    MissingKeyId,
    UnknownKey,
    BadSignature,
    BadIssuer,
    BadAudience,
    Expired,
    NotYetValid,
    Jwks(String),
}

impl AccessError {
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MissingConfig => "cloudflare access not configured",
            Self::MissingToken => "missing cf-access-jwt-assertion",
            Self::MalformedToken => "malformed access jwt",
            Self::UnsupportedAlgorithm => "unsupported access jwt algorithm",
            Self::MissingKeyId => "access jwt missing kid",
            Self::UnknownKey => "access jwt kid not in jwks",
            Self::BadSignature => "access jwt bad signature",
            Self::BadIssuer => "access jwt bad issuer",
            Self::BadAudience => "access jwt bad audience",
            Self::Expired => "access jwt expired",
            Self::NotYetValid => "access jwt not yet valid",
            Self::Jwks(_) => "access jwks error",
        }
    }
}

impl std::fmt::Display for AccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Jwks(msg) => write!(f, "access jwks error: {msg}"),
            other => f.write_str(other.as_str()),
        }
    }
}

/// RSA JWKS document (`keys` array from Access certs endpoint).
#[derive(Debug, Clone, Default)]
pub struct Jwks {
    keys: Vec<RsaJwk>,
}

impl Jwks {
    /// Parse Cloudflare Access certs JSON (`{ "keys": [ … ] }`).
    pub fn parse(json: &str) -> Result<Self, AccessError> {
        let doc: JwksDoc = serde_json::from_str(json)
            .map_err(|e| AccessError::Jwks(format!("invalid jwks json: {e}")))?;
        let mut keys = Vec::with_capacity(doc.keys.len());
        for raw in doc.keys {
            if raw.kty != "RSA" {
                continue;
            }
            if raw.n.trim().is_empty() || raw.e.trim().is_empty() {
                continue;
            }
            keys.push(raw);
        }
        if keys.is_empty() {
            return Err(AccessError::Jwks("jwks has no rsa keys".into()));
        }
        Ok(Self { keys })
    }

    /// Verify compact JWT: RS256 signature + `iss` / `aud` / `exp` (+ optional `nbf`/`iat`).
    pub fn verify(
        &self,
        token: &str,
        config: &AccessConfig,
        now_unix: u64,
    ) -> Result<AccessIdentity, AccessError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(AccessError::MissingToken);
        }

        let mut parts = token.split('.');
        let (h64, p64, s64, none) = (parts.next(), parts.next(), parts.next(), parts.next());
        let (Some(h64), Some(p64), Some(s64), None) = (h64, p64, s64, none) else {
            return Err(AccessError::MalformedToken);
        };

        let header: JwtHeader = decode_json(h64)?;
        if !header.alg.eq_ignore_ascii_case("RS256") {
            return Err(AccessError::UnsupportedAlgorithm);
        }
        if header.crit.is_some() {
            return Err(AccessError::MalformedToken);
        }
        let kid = header
            .kid
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or(AccessError::MissingKeyId)?;

        let jwk = self
            .keys
            .iter()
            .find(|k| k.kid.as_deref() == Some(kid))
            .ok_or(AccessError::UnknownKey)?;

        let sig_bytes = URL_SAFE_NO_PAD
            .decode(s64)
            .map_err(|_| AccessError::MalformedToken)?;
        let signature =
            Signature::try_from(sig_bytes.as_slice()).map_err(|_| AccessError::BadSignature)?;

        let public = jwk.to_public_key()?;
        let verifying = VerifyingKey::<Sha256>::new(public);
        let signed = &token[..h64.len() + 1 + p64.len()];
        verifying
            .verify(signed.as_bytes(), &signature)
            .map_err(|_| AccessError::BadSignature)?;

        let claims: JwtClaims = decode_json(p64)?;
        if claims.iss.as_deref() != Some(config.issuer.as_str()) {
            return Err(AccessError::BadIssuer);
        }
        if !audience_matches(&claims.aud, &config.audience) {
            return Err(AccessError::BadAudience);
        }

        let now = now_unix as i64;
        let leeway = LEEWAY_SECS as i64;
        match claims.exp {
            None => return Err(AccessError::Expired),
            Some(exp) if now > exp + leeway => return Err(AccessError::Expired),
            Some(_) => {}
        }
        if claims.nbf.is_some_and(|nbf| now + leeway < nbf) {
            return Err(AccessError::NotYetValid);
        }
        if claims.iat.is_some_and(|iat| now + leeway < iat) {
            return Err(AccessError::NotYetValid);
        }

        let nonempty =
            |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Ok(AccessIdentity {
            email: nonempty(claims.email),
            sub: claims.sub.unwrap_or_default(),
            common_name: nonempty(claims.common_name),
        })
    }
}

fn normalize_issuer(team_domain: &str) -> Result<String, AccessError> {
    let raw = team_domain.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Err(AccessError::MissingConfig);
    }
    let with_scheme = if raw.starts_with("https://") || raw.starts_with("http://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    // Accept bare team name → https://<team>.cloudflareaccess.com
    let issuer = if with_scheme.contains("cloudflareaccess.com") {
        with_scheme
    } else {
        // `https://myteam` or `myteam` already handled; append access host.
        let host = with_scheme
            .strip_prefix("https://")
            .or_else(|| with_scheme.strip_prefix("http://"))
            .unwrap_or(with_scheme.as_str());
        if host.contains('.') {
            // Full hostname that is not cloudflareaccess.com — reject to avoid SSRF-ish confusion.
            return Err(AccessError::MissingConfig);
        }
        format!("https://{host}.cloudflareaccess.com")
    };
    if !(issuer.starts_with("https://") && issuer.ends_with(".cloudflareaccess.com")) {
        return Err(AccessError::MissingConfig);
    }
    Ok(issuer.trim_end_matches('/').to_string())
}

fn audience_matches(aud: &Option<Value>, expected: &str) -> bool {
    match aud {
        Some(Value::String(a)) => a == expected,
        Some(Value::Array(items)) => items.iter().any(|v| v.as_str() == Some(expected)),
        _ => false,
    }
}

fn decode_json<T: for<'de> Deserialize<'de>>(b64: &str) -> Result<T, AccessError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(b64)
        .map_err(|_| AccessError::MalformedToken)?;
    serde_json::from_slice(&bytes).map_err(|_| AccessError::MalformedToken)
}

#[derive(Debug, Deserialize)]
struct JwksDoc {
    keys: Vec<RsaJwk>,
}

#[derive(Debug, Clone, Deserialize)]
struct RsaJwk {
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    kty: String,
    n: String,
    e: String,
}

impl RsaJwk {
    fn to_public_key(&self) -> Result<PublicKey, AccessError> {
        let n_bytes = URL_SAFE_NO_PAD
            .decode(self.n.trim())
            .map_err(|_| AccessError::Jwks("invalid jwk n".into()))?;
        let e_bytes = URL_SAFE_NO_PAD
            .decode(self.e.trim())
            .map_err(|_| AccessError::Jwks("invalid jwk e".into()))?;
        if n_bytes.is_empty() || e_bytes.is_empty() {
            return Err(AccessError::Jwks("empty jwk modulus/exponent".into()));
        }
        // Match limb precision to byte length (rounded up to 64-bit limbs by BoxedUint).
        let n_bits = (n_bytes.len() as u32).saturating_mul(8).max(8);
        let e_bits = (e_bytes.len() as u32).saturating_mul(8).max(8);
        let n = BoxedUint::from_be_slice(&n_bytes, n_bits)
            .map_err(|_| AccessError::Jwks("jwk n decode".into()))?;
        let e = BoxedUint::from_be_slice(&e_bytes, e_bits)
            .map_err(|_| AccessError::Jwks("jwk e decode".into()))?;
        PublicKey::new(n, e).map_err(|_| AccessError::Jwks("invalid rsa public key".into()))
    }
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    crit: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct JwtClaims {
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    aud: Option<Value>,
    #[serde(default)]
    exp: Option<i64>,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    iat: Option<i64>,
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    common_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::PrivateKey;

    const TEAM: &str = "https://example.cloudflareaccess.com";
    const AUD: &str = "test-aud-tag-00000000000000000000000000000000";
    const KID: &str = "test-kid-1";

    fn test_key() -> (PrivateKey, PublicKey) {
        let privk = PrivateKey::new(&mut crypto_common::getrandom::SysRng, 2048)
            .expect("rsa keygen for tests");
        let pubk = PublicKey::from(&privk);
        (privk, pubk)
    }

    fn jwk_for(pubk: &PublicKey, kid: &str) -> Value {
        let n = URL_SAFE_NO_PAD.encode(pubk.n().to_be_bytes_trimmed_vartime());
        let e = URL_SAFE_NO_PAD.encode(pubk.e().to_be_bytes_trimmed_vartime());
        serde_json::json!({
            "keys": [{
                "kid": kid,
                "kty": "RSA",
                "alg": "RS256",
                "use": "sig",
                "n": n,
                "e": e
            }]
        })
    }

    fn b64url_json(v: &Value) -> String {
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(v).expect("json"))
    }

    fn sign_jwt(privk: PrivateKey, header: Value, claims: Value) -> String {
        let h = b64url_json(&header);
        let p = b64url_json(&claims);
        let signing = SigningKey::<Sha256>::new(privk);
        let signed = format!("{h}.{p}");
        let sig = signing.sign(signed.as_bytes());
        let s = URL_SAFE_NO_PAD.encode(sig.to_bytes());
        format!("{signed}.{s}")
    }

    fn config() -> AccessConfig {
        AccessConfig::from_parts(TEAM, AUD).expect("config")
    }

    #[test]
    fn requires_access_paths() {
        assert!(requires_access("/ui"));
        assert!(requires_access("/"));
        assert!(requires_access("/admin"));
        assert!(requires_access("/admin/v1/keys"));
        assert!(!requires_access("/healthz"));
        assert!(!requires_access("/v1/route"));
        assert!(!requires_access("/validate"));
    }

    #[test]
    fn normalize_team_name_and_url() {
        assert_eq!(
            AccessConfig::from_parts("example", AUD).unwrap().issuer,
            TEAM
        );
        assert_eq!(AccessConfig::from_parts(TEAM, AUD).unwrap().issuer, TEAM);
        assert!(AccessConfig::from_parts("", AUD).is_err());
        assert!(AccessConfig::from_parts("example", "").is_err());
        assert!(AccessConfig::from_parts("https://evil.example.com", AUD).is_err());
    }

    #[test]
    fn valid_jwt_passes() {
        let (privk, pubk) = test_key();
        let jwks = Jwks::parse(&jwk_for(&pubk, KID).to_string()).unwrap();
        let now = 1_700_000_000_i64;
        let token = sign_jwt(
            privk,
            serde_json::json!({"alg":"RS256","kid":KID}),
            serde_json::json!({
                "iss": TEAM,
                "aud": AUD,
                "exp": now + 3600,
                "iat": now - 10,
                "sub": "user-1",
                "email": "owner@example.com"
            }),
        );
        let id = jwks.verify(&token, &config(), now as u64).unwrap();
        assert_eq!(id.email.as_deref(), Some("owner@example.com"));
        assert_eq!(id.sub, "user-1");
        assert!(!id.is_service_token());
    }

    #[test]
    fn missing_token_fails() {
        let (_privk, pubk) = test_key();
        let jwks = Jwks::parse(&jwk_for(&pubk, KID).to_string()).unwrap();
        assert_eq!(
            jwks.verify("", &config(), 1_700_000_000),
            Err(AccessError::MissingToken)
        );
    }

    #[test]
    fn expired_jwt_fails() {
        let (privk, pubk) = test_key();
        let jwks = Jwks::parse(&jwk_for(&pubk, KID).to_string()).unwrap();
        let now = 1_700_000_000_i64;
        let token = sign_jwt(
            privk,
            serde_json::json!({"alg":"RS256","kid":KID}),
            serde_json::json!({
                "iss": TEAM,
                "aud": AUD,
                "exp": now - 120,
                "sub": "user-1"
            }),
        );
        assert_eq!(
            jwks.verify(&token, &config(), now as u64),
            Err(AccessError::Expired)
        );
    }

    #[test]
    fn wrong_aud_fails() {
        let (privk, pubk) = test_key();
        let jwks = Jwks::parse(&jwk_for(&pubk, KID).to_string()).unwrap();
        let now = 1_700_000_000_i64;
        let token = sign_jwt(
            privk,
            serde_json::json!({"alg":"RS256","kid":KID}),
            serde_json::json!({
                "iss": TEAM,
                "aud": "other-aud",
                "exp": now + 3600,
                "sub": "user-1"
            }),
        );
        assert_eq!(
            jwks.verify(&token, &config(), now as u64),
            Err(AccessError::BadAudience)
        );
    }

    #[test]
    fn service_token_common_name() {
        let (privk, pubk) = test_key();
        let jwks = Jwks::parse(&jwk_for(&pubk, KID).to_string()).unwrap();
        let now = 1_700_000_000_i64;
        let token = sign_jwt(
            privk,
            serde_json::json!({"alg":"RS256","kid":KID}),
            serde_json::json!({
                "iss": TEAM,
                "aud": [AUD, "extra"],
                "exp": now + 3600,
                "sub": "svc",
                "common_name": "ci-deploy"
            }),
        );
        let id = jwks.verify(&token, &config(), now as u64).unwrap();
        assert!(id.is_service_token());
        assert_eq!(id.common_name.as_deref(), Some("ci-deploy"));
    }

    #[test]
    fn missing_config_from_parts() {
        assert_eq!(
            AccessConfig::from_parts("  ", "aud"),
            Err(AccessError::MissingConfig)
        );
    }
}
