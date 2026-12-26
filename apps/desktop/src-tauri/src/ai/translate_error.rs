//! Typed error for the AI natural-language translation commands.
//!
//! Search and Selection both translate a prompt into a structured query via
//! [`crate::ai::client::chat_completion`]. When that fails (provider off, key rejected,
//! quota / rate limit, timeout, empty answer), the dialogs need to show a SPECIFIC toast,
//! not a generic "something went wrong". A bare `String` error would force the frontend to
//! string-match the message, so we cross the IPC
//! boundary with a typed `kind` plus a human-readable `message`. The frontend branches on
//! `kind`; `message` is detail for logs, never for control flow.

use super::client::AiError;
pub use cmdr_search::translate::{AiTranslateError, AiTranslateErrorKind};

impl From<AiError> for AiTranslateError {
    fn from(e: AiError) -> Self {
        use AiTranslateErrorKind as K;
        if let AiError::Managed(refusal) = e {
            return Self::from_refusal(refusal);
        }
        let kind = match e {
            AiError::Unavailable => K::Unavailable,
            AiError::Timeout => K::Timeout,
            AiError::AuthFailed(_) => K::AuthFailed,
            AiError::RateLimited(_) => K::RateLimited,
            // No dedicated kind: a 404 reads to a user as "the provider misbehaved", and the
            // detail line already carries its sentence. Give it its own `AiTranslateErrorKind`
            // (and toast copy, in every catalog) only if we decide a wrong model id deserves a
            // headline of its own.
            AiError::NotFound(_) => K::ServerError,
            // A website at the endpoint: the detail line says what answered.
            AiError::NotAnAiApi(_) => K::ServerError,
            // Same reasoning: a translation prompt is small, so a 413 there is rare, and the
            // detail line names the provider's limit.
            AiError::RequestTooLarge(_) => K::ServerError,
            // The rate-limit toast already says "check your plan", the nearest headline we have;
            // the detail line carries the provider's own sentence.
            AiError::ModelNotInPlan(_) => K::RateLimited,
            // The rate-limit toast's "busy" half is exactly this; a translation isn't retried.
            AiError::Overloaded { .. } => K::RateLimited,
            AiError::EmptyResponse => K::EmptyResponse,
            // A rejected request reads like "the provider misbehaved" too; the detail line
            // carries the provider's own sentence.
            AiError::BadRequest(_) | AiError::ServerError(_) => K::ServerError,
            AiError::ParseError(_) => K::ParseError,
            AiError::Managed(_) => K::Managed,
        };
        Self::new(kind, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::ManagedAiRefusal;

    #[test]
    fn maps_each_ai_error_to_its_kind() {
        use AiTranslateErrorKind as K;
        let cases = [
            (AiError::Unavailable, K::Unavailable),
            (AiError::Timeout, K::Timeout),
            (AiError::AuthFailed("x".into()), K::AuthFailed),
            (AiError::RateLimited("x".into()), K::RateLimited),
            (AiError::NotFound("x".into()), K::ServerError),
            (AiError::RequestTooLarge("x".into()), K::ServerError),
            (AiError::ModelNotInPlan("x".into()), K::RateLimited),
            (
                AiError::Overloaded {
                    detail: "x".into(),
                    retry_after: None,
                },
                K::RateLimited,
            ),
            (AiError::EmptyResponse, K::EmptyResponse),
            (AiError::ServerError("x".into()), K::ServerError),
            (AiError::ParseError("x".into()), K::ParseError),
        ];
        for (err, expected) in cases {
            assert_eq!(AiTranslateError::from(err).kind, expected);
        }
    }

    #[test]
    fn a_managed_refusal_keeps_its_rule() {
        let err = AiTranslateError::from(AiError::Managed(ManagedAiRefusal::HostNotAllowed));
        assert_eq!(err.kind, AiTranslateErrorKind::Managed);
        assert_eq!(err.managed, Some(ManagedAiRefusal::HostNotAllowed));
        assert_eq!(AiTranslateError::from(AiError::Timeout).managed, None);
        assert_eq!(
            serde_json::to_value(&err).expect("serializes"),
            serde_json::json!({ "kind": "managed", "message": err.message, "managed": "hostNotAllowed" })
        );
    }

    /// The frontend branches on this token (`translate-error-toast.ts`), so it's pinned here.
    #[test]
    fn no_cloud_consent_crosses_ipc_as_its_own_token() {
        assert_eq!(
            serde_json::to_value(AiTranslateErrorKind::NoCloudConsent).expect("serializes"),
            serde_json::json!("noCloudConsent")
        );
    }

    #[test]
    fn carries_the_detail_message() {
        // The detail flows through verbatim (the source error's Display), so logs / the
        // toast's secondary line keep the provider's wording. We compare against Display
        // rather than substring-matching the message.
        let src = AiError::RateLimited("HTTP 429: out of quota".into());
        let expected = src.to_string();
        let err = AiTranslateError::from(src);
        assert_eq!(err.kind, AiTranslateErrorKind::RateLimited);
        assert_eq!(err.message, expected);
    }
}
