//! Secret-safe configuration.
//!
//! Rules enforced here:
//! - Secrets are wrapped in [`SecretString`], which redacts itself in
//!   `Debug` and `Display` so a key can never leak through logs,
//!   error messages, or a stray `{:?}`.
//! - Production mode refuses empty, placeholder, or too-short secrets
//!   at startup. Failing closed beats running with a demo key.
//! - Config loads from an injected map so tests never touch real env.

use std::collections::HashMap;
use std::fmt;

/// A secret value that cannot be printed by accident.
/// The only way out is the explicit [`SecretString::expose`] call,
/// which is greppable in review.
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Deliberately named: every call site is a place a reviewer checks.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn looks_like_placeholder(&self) -> bool {
        let v = self.0.to_lowercase();
        v.is_empty()
            || v.contains("changeme")
            || v.contains("placeholder")
            || v.contains("your-")
            || v.contains("your_")
            || v == "xxx"
            || v == "test"
            || v == "demo"
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString([redacted])")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Development,
    Production,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("missing required secret: {0}")]
    MissingSecret(&'static str),
    #[error("secret {0} is empty or a placeholder; refusing to start in production")]
    WeakSecret(&'static str),
    #[error("secret {0} is too short (minimum 16 characters)")]
    ShortSecret(&'static str),
}

/// Provider secrets. Every field is optional in development (local-first
/// zero-budget mode needs none) and required-when-enabled in production:
/// a provider whose key is set must have a strong key.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub env: AppEnv,
    pub plivo_auth_id: Option<SecretString>,
    pub plivo_auth_token: Option<SecretString>,
    pub exotel_api_key: Option<SecretString>,
    pub twilio_auth_token: Option<SecretString>,
    pub sarvam_api_key: Option<SecretString>,
    pub llm_api_key: Option<SecretString>,
    pub hf_token: Option<SecretString>,
}

impl AppConfig {
    pub fn is_production(&self) -> bool {
        self.env == AppEnv::Production
    }

    pub fn from_map(map: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let env = match map.get("APP_ENV").map(|s| s.as_str()) {
            Some("production") => AppEnv::Production,
            _ => AppEnv::Development,
        };
        let get = |k: &str| {
            map.get(k)
                .filter(|v| !v.trim().is_empty())
                .map(|v| SecretString::new(v.clone()))
        };
        let cfg = Self {
            env,
            plivo_auth_id: get("PLIVO_AUTH_ID"),
            plivo_auth_token: get("PLIVO_AUTH_TOKEN"),
            exotel_api_key: get("EXOTEL_API_KEY"),
            twilio_auth_token: get("TWILIO_AUTH_TOKEN"),
            sarvam_api_key: get("SARVAM_API_KEY"),
            llm_api_key: get("LLM_API_KEY"),
            hf_token: get("HF_TOKEN"),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        let map: HashMap<String, String> = std::env::vars().collect();
        Self::from_map(&map)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.env != AppEnv::Production {
            return Ok(());
        }
        let fields: [(&'static str, &Option<SecretString>); 7] = [
            ("PLIVO_AUTH_ID", &self.plivo_auth_id),
            ("PLIVO_AUTH_TOKEN", &self.plivo_auth_token),
            ("EXOTEL_API_KEY", &self.exotel_api_key),
            ("TWILIO_AUTH_TOKEN", &self.twilio_auth_token),
            ("SARVAM_API_KEY", &self.sarvam_api_key),
            ("LLM_API_KEY", &self.llm_api_key),
            ("HF_TOKEN", &self.hf_token),
        ];
        for (name, value) in fields {
            if let Some(secret) = value {
                if secret.looks_like_placeholder() {
                    return Err(ConfigError::WeakSecret(name));
                }
                if secret.expose().len() < 16 {
                    return Err(ConfigError::ShortSecret(name));
                }
            }
        }
        // Plivo is the production telephony path: both halves required.
        if self.plivo_auth_id.is_none() {
            return Err(ConfigError::MissingSecret("PLIVO_AUTH_ID"));
        }
        if self.plivo_auth_token.is_none() {
            return Err(ConfigError::MissingSecret("PLIVO_AUTH_TOKEN"));
        }
        Ok(())
    }

    /// Names of providers with a configured key — safe to log.
    pub fn configured_providers(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.plivo_auth_token.is_some() {
            out.push("plivo");
        }
        if self.exotel_api_key.is_some() {
            out.push("exotel");
        }
        if self.sarvam_api_key.is_some() {
            out.push("sarvam");
        }
        if self.llm_api_key.is_some() {
            out.push("llm");
        }
        if self.hf_token.is_some() {
            out.push("huggingface");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn secrets_never_print_their_value() {
        let s = SecretString::new("super-secret-value-123456");
        assert_eq!(format!("{s:?}"), "SecretString([redacted])");
        assert_eq!(format!("{s}"), "[redacted]");
        assert!(!format!("{s:?} {s}").contains("super-secret"));
        assert_eq!(s.expose(), "super-secret-value-123456");
    }

    #[test]
    fn development_needs_no_secrets() {
        let cfg = AppConfig::from_map(&map(&[])).unwrap();
        assert_eq!(cfg.env, AppEnv::Development);
        assert!(cfg.configured_providers().is_empty());
    }

    #[test]
    fn production_requires_plivo_pair() {
        let err = AppConfig::from_map(&map(&[("APP_ENV", "production")])).unwrap_err();
        assert_eq!(err, ConfigError::MissingSecret("PLIVO_AUTH_ID"));
    }

    #[test]
    fn production_rejects_placeholder_and_short_secrets() {
        let err = AppConfig::from_map(&map(&[
            ("APP_ENV", "production"),
            ("PLIVO_AUTH_ID", "your-plivo-id-here"),
            ("PLIVO_AUTH_TOKEN", "a-very-long-real-looking-token"),
        ]))
        .unwrap_err();
        assert_eq!(err, ConfigError::WeakSecret("PLIVO_AUTH_ID"));

        let err = AppConfig::from_map(&map(&[
            ("APP_ENV", "production"),
            ("PLIVO_AUTH_ID", "MA1234567890ABCDEF"),
            ("PLIVO_AUTH_TOKEN", "short"),
        ]))
        .unwrap_err();
        assert_eq!(err, ConfigError::ShortSecret("PLIVO_AUTH_TOKEN"));
    }

    #[test]
    fn production_accepts_strong_secrets_and_logs_only_names() {
        let cfg = AppConfig::from_map(&map(&[
            ("APP_ENV", "production"),
            ("PLIVO_AUTH_ID", "MA1234567890ABCDEF"),
            ("PLIVO_AUTH_TOKEN", "a-very-long-real-looking-token"),
            ("SARVAM_API_KEY", "sarvam-long-enough-key-value"),
        ]))
        .unwrap();
        assert_eq!(cfg.configured_providers(), vec!["plivo", "sarvam"]);
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("a-very-long"));
        assert!(debug.contains("[redacted]"));
    }
}
