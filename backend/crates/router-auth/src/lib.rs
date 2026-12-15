//! API key and admin authentication for the Weave Router.

pub mod admin;
pub mod encrypt;
pub mod error;
pub mod extract;
pub mod key;
pub mod memory;
pub mod token;

pub use admin::{
    AdminAuth, AdminPrincipal, ADMIN_INSTALLATION_EXTERNAL_ID, ADMIN_INSTALLATION_NAME,
    ADMIN_LOGIN_FAILURE_TTL, ADMIN_LOGIN_MAX_FAILURES, ADMIN_SESSION_COOKIE_NAME,
    DEFAULT_ADMIN_SESSION_TTL,
};
pub use encrypt::{aad_for, byok_fingerprint, Aes256GcmEncryptor, Encryptor, NoOpEncryptor};
pub use error::AuthError;
pub use extract::{
    authenticate_routing_token, AuthContext, AuthStore, HasAuthStore, ResolvedApiKey,
};
pub use key::{
    api_token_fingerprint, generate_id, generate_routing_key, has_api_key_prefix,
    hash_api_key_sha256, hashes_equal, is_routing_key, verify_api_key_hash,
    ANALYTICS_API_KEY_PREFIX, API_KEY_PREFIX,
};
pub use memory::MemoryAuthStore;
pub use token::{bearer_token, routing_token_from_headers, ROUTER_KEY_HEADER};
