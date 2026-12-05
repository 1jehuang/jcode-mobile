//! Cloud inference is remote even while the workspace is still VM-backed.
use jcode_sdk::ApiEvent;

pub(super) const UPGRADE_REQUIRED: &str = "This cloud workspace is not connected to the Jcode serverless runtime. Update Jcode on the cloud workspace and reconnect. No mobile prompt was sent.";

pub(super) fn require_serverless(event: &ApiEvent, expected_session: &str) -> Result<(), String> {
    match event {
        ApiEvent::RuntimeInfo {
            session_id,
            provider: Some(provider),
            ..
        } if session_id == expected_session && provider == "serverless" => Ok(()),
        _ => Err(UPGRADE_REQUIRED.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity(session: &str, provider: Option<&str>, model: &str) -> ApiEvent {
        serde_json::from_value(json!({
            "ev": "runtime_info", "session_id": session,
            "provider": provider, "model": model, "routes": []
        }))
        .unwrap()
    }

    #[test]
    fn cloud_accepts_actual_gateway_provider_not_a_model_name_or_label() {
        assert!(
            require_serverless(
                &identity("s", Some("serverless"), "anthropic (runtime.jcode.sh)"),
                "s"
            )
            .is_ok()
        );
        for provider in [Some("anthropic"), Some("openai"), Some("jcode"), None] {
            assert!(require_serverless(&identity("s", provider, "serverless"), "s").is_err());
        }
    }

    #[test]
    fn another_session_identity_cannot_authorize_cloud_prompt() {
        assert!(
            require_serverless(&identity("another", Some("serverless"), "Claude"), "s").is_err()
        );
    }

    #[test]
    fn old_or_unexpected_reply_fails_closed() {
        let event: ApiEvent = serde_json::from_value(json!({"ev":"ok"})).unwrap();
        assert_eq!(
            require_serverless(&event, "s"),
            Err(UPGRADE_REQUIRED.into())
        );
    }
}
