//! Axum extractor that rejects deep nesting and duplicate top-level JSON keys
//! before typed deserialization (upstream `91ca3231ecfd`).

use axum::extract::FromRequest;
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use router_translate::validate_json_object;
use serde::de::DeserializeOwned;
use serde_json::json;

/// JSON body that passed [`validate_json_object`] before serde decode.
pub struct ValidatedJson<T>(pub T);

/// Rejection for [`ValidatedJson`].
#[derive(Debug)]
pub enum ValidatedJsonRejection {
    NotJsonObject(String),
    Serde(String),
    Bytes(String),
}

impl IntoResponse for ValidatedJsonRejection {
    fn into_response(self) -> Response {
        let message = match &self {
            Self::NotJsonObject(msg) | Self::Serde(msg) | Self::Bytes(msg) => msg.clone(),
        };
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": {
                    "type": "invalid_request_error",
                    "message": message,
                }
            })),
        )
            .into_response()
    }
}

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ValidatedJsonRejection;

    async fn from_request(
        req: Request<axum::body::Body>,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|err| ValidatedJsonRejection::Bytes(err.to_string()))?;
        validate_json_object(&bytes)
            .map_err(|err| ValidatedJsonRejection::NotJsonObject(err.to_string()))?;
        let mut de = serde_json::Deserializer::from_slice(&bytes);
        de.disable_recursion_limit();
        let value = T::deserialize(&mut de)
            .map_err(|err| ValidatedJsonRejection::Serde(err.to_string()))?;
        Ok(Self(value))
    }
}
