use crate::{Error, Result, types::ModelRef};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Public Codex protocol revision supported by this gateway's adapter.
pub const CODEX_PROTOCOL_VERSION: &str = "0.175.0";
const LEGACY_PROFILE_VERSION: &str = "0.153.4";
const GATEWAY_USER_AGENT: &str = concat!("xxgate/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DisableReason {
    AdminDisabled,
    Quota5hExhausted,
    Quota7dExhausted,
    QuotaExhausted,
    OauthInvalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "StoredClientProfile")]
pub struct ClientProfile {
    pub installation_id: Uuid,
    pub codex_version: String,
    pub user_agent: String,
    pub tls_backend: String,
}

#[derive(Deserialize)]
struct StoredClientProfile {
    installation_id: Uuid,
    codex_version: String,
    user_agent: String,
    tls_backend: String,
}

impl From<StoredClientProfile> for ClientProfile {
    fn from(stored: StoredClientProfile) -> Self {
        let mut profile = Self {
            installation_id: stored.installation_id,
            codex_version: stored.codex_version,
            user_agent: stored.user_agent,
            tls_backend: stored.tls_backend,
        };
        // Upgrade the former built-in profile when loading existing accounts.
        // Preserve installation identity, TLS choice and custom UA text.
        if profile.codex_version == LEGACY_PROFILE_VERSION {
            let old_prefix = format!("codex_cli_rs/{LEGACY_PROFILE_VERSION}");
            if profile.user_agent == old_prefix
                || profile.user_agent.starts_with(&format!("{old_prefix} "))
            {
                profile.user_agent = profile.user_agent.replacen(
                    &old_prefix,
                    &format!("codex_cli_rs/{CODEX_PROTOCOL_VERSION}"),
                    1,
                );
            }
            profile.codex_version = CODEX_PROTOCOL_VERSION.into();
        }
        profile.user_agent = profile.outbound_user_agent();
        profile
    }
}

impl ClientProfile {
    /// Protocol compatibility metadata must still identify the gateway itself.
    pub fn outbound_user_agent(&self) -> String {
        if self
            .user_agent
            .split_ascii_whitespace()
            .any(|part| part == GATEWAY_USER_AGENT)
        {
            self.user_agent.clone()
        } else {
            format!("{} {GATEWAY_USER_AGENT}", self.user_agent)
        }
    }
}

impl Default for ClientProfile {
    fn default() -> Self {
        let os = os_info::get();
        Self {
            installation_id: Uuid::new_v4(),
            codex_version: CODEX_PROTOCOL_VERSION.into(),
            user_agent: format!(
                "codex_cli_rs/{CODEX_PROTOCOL_VERSION} ({} {}; {}) unknown {GATEWAY_USER_AGENT}",
                os.os_type(),
                os.version(),
                os.architecture().unwrap_or("unknown")
            ),
            tls_backend: "native".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: Uuid,
    #[serde(default = "crate::groups::default_group_ids")]
    pub group_ids: Vec<Uuid>,
    pub name: String,
    pub provider: String,
    pub access_kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub codex_only: bool,
    /// Responses always use WS when enabled; no HTTP fallback.
    #[serde(default)]
    pub responses_websocket_enabled: bool,
    #[serde(default)]
    pub use_extra_credits: bool,
    pub disable_reason: Option<DisableReason>,
    pub max_inflight: u32,
    pub upstream_account_id: String,
    pub upstream_base_url: String,
    pub models: Vec<String>,
    #[serde(default)]
    pub models_restricted: bool,
    #[serde(default)]
    pub model_catalog: Option<crate::providers::AccountModelCatalog>,
    pub profile: ClientProfile,
    pub version: i64,
    pub credential_version: i64,
    pub credential_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Account {
    pub fn accepts(&self, source: crate::clients::ClientSource) -> bool {
        !self.codex_only || source == crate::clients::ClientSource::Codex
    }
    pub fn supports(&self, model: &ModelRef) -> bool {
        self.provider == model.provider
            && self.access_kind == model.access_kind
            && ((!self.models_restricted && self.models.is_empty())
                || self.models.contains(&model.model))
            && (crate::providers::is_codex_image_model(model)
                || self
                    .model_catalog
                    .as_ref()
                    .filter(|c| c.synced_at.is_some())
                    .is_none_or(|c| c.models.iter().any(|m| m.id == model.model)))
    }
    pub fn validate(&self, allow_http: bool) -> Result<()> {
        if self.group_ids.len() > 64
            || self
                .group_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != self.group_ids.len()
        {
            return Err(Error::invalid("Choose at most 64 distinct account groups"));
        }
        if self.models.len() > 512
            || self
                .models
                .iter()
                .any(|m| m.trim().is_empty() || m.len() > 160)
        {
            return Err(Error::invalid("Invalid account model selection"));
        }
        if self.name.trim().is_empty() || self.name.len() > 128 {
            return Err(Error::invalid("Account name must contain 1 to 128 bytes"));
        }
        if self.max_inflight == 0 || self.max_inflight > 1000 {
            return Err(Error::invalid(
                "Account concurrency must be between 1 and 1000",
            ));
        }
        if self.upstream_account_id.trim().is_empty() || self.upstream_account_id.len() > 256 {
            return Err(Error::invalid("An upstream account ID is required"));
        }
        if self.provider != "openai" || self.access_kind != "codex_oauth" {
            return Err(Error::invalid(
                "Only the Codex OAuth provider is currently supported",
            ));
        }
        let url = url::Url::parse(&self.upstream_base_url)
            .map_err(|_| Error::invalid("Invalid upstream URL"))?;
        if url.host_str().is_none()
            || url.username() != ""
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https" || allow_http && url.scheme() == "http")
        {
            return Err(Error::invalid(
                "Upstream URL requires HTTPS and must not include credentials, query or fragment",
            ));
        }
        if !["native", "rustls"].contains(&self.profile.tls_backend.as_str()) {
            return Err(Error::invalid("Unsupported TLS backend"));
        }
        if self.profile.codex_version != CODEX_PROTOCOL_VERSION {
            return Err(Error::invalid(format!(
                "The supported Codex protocol baseline is {CODEX_PROTOCOL_VERSION}"
            )));
        }
        http::HeaderValue::from_str(&self.profile.user_agent)
            .map_err(|_| Error::invalid("Invalid User-Agent"))?;
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub id_token: String,
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credentials([redacted])")
    }
}

impl Credentials {
    pub fn validate(&self) -> Result<()> {
        if self.access_token.is_empty()
            || self.access_token.len() > 32768
            || self.refresh_token.len() > 32768
            || self.id_token.len() > 32768
        {
            return Err(Error::invalid("Invalid credential length"));
        }
        http::HeaderValue::from_str(&format!("Bearer {}", self.access_token))
            .map_err(|_| Error::invalid("Invalid access token"))?;
        Ok(())
    }
}

/// Last successful read of the upstream billing metadata. No credentials are stored here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionSnapshot {
    pub upstream_account_id: String,
    pub plan_type: String,
    pub active_until: Option<DateTime<Utc>>,
    pub will_renew: Option<bool>,
    pub last_checked_at: DateTime<Utc>,
    pub source: String,
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_profiles_upgrade_without_rotating_identity_and_roundtrip_stably() {
        let installation = Uuid::new_v4();
        let profile: ClientProfile = serde_json::from_value(json!({
            "installation_id":installation,"codex_version":"0.153.4",
            "user_agent":"codex_cli_rs/0.153.4 (Linux 6.1; x86_64) unknown",
            "tls_backend":"rustls"
        }))
        .unwrap();
        assert_eq!(profile.installation_id, installation);
        assert_eq!(profile.tls_backend, "rustls");
        assert_eq!(profile.codex_version, CODEX_PROTOCOL_VERSION);
        assert!(
            profile
                .user_agent
                .starts_with("codex_cli_rs/0.175.0 (Linux 6.1; x86_64) unknown")
        );
        assert!(profile.user_agent.ends_with(GATEWAY_USER_AGENT));
        let reloaded: ClientProfile =
            serde_json::from_value(serde_json::to_value(&profile).unwrap()).unwrap();
        assert_eq!(reloaded.user_agent, profile.user_agent);
        assert_eq!(reloaded.installation_id, installation);
    }

    #[test]
    fn custom_agents_remain_identifiable_and_other_versions_are_not_rewritten() {
        for version in ["0.153.4", "0.176.0"] {
            let profile: ClientProfile = serde_json::from_value(json!({
                "installation_id":Uuid::new_v4(),"codex_version":version,
                "user_agent":"my-client/1.2","tls_backend":"native"
            }))
            .unwrap();
            assert_eq!(
                profile.user_agent,
                format!("my-client/1.2 {GATEWAY_USER_AGENT}")
            );
            assert_eq!(
                profile.codex_version,
                if version == "0.153.4" {
                    CODEX_PROTOCOL_VERSION
                } else {
                    version
                }
            );
        }
        let profile = ClientProfile {
            user_agent: "custom/3".into(),
            ..ClientProfile::default()
        };
        assert_eq!(
            profile.outbound_user_agent(),
            format!("custom/3 {GATEWAY_USER_AGENT}")
        );
    }
}
