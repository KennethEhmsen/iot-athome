//! Plugin manifest parser.
//!
//! Reads the YAML form (or equivalent JSON) described by
//! `schemas/plugin-manifest.schema.json` into strongly-typed Rust. The host
//! consults this at install time to decide whether to accept the plugin
//! (signing + capability approvals), and at load time to construct the
//! [`CapabilityMap`] the host-call enforcer checks against.
//!
//! We parse only the fields the host actively uses today. Marketplace
//! metadata (authors, license, homepage, SBOM) stays in the raw YAML until
//! someone needs to act on it.

use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

use crate::capabilities::CapabilityMap;

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("unsupported schema_version {0} (host supports 1)")]
    UnsupportedSchema(u32),
    #[error("unsupported runtime `{0}` (host supports: wasm-component)")]
    UnsupportedRuntime(String),
    #[error("schedule.interval_seconds is {0}, must be at least {MIN_INTERVAL_SECONDS}")]
    IntervalTooShort(u64),
}

/// Shortest allowed `schedule.interval_seconds`, so a typo can't make a
/// plugin hammer someone else's API.
pub const MIN_INTERVAL_SECONDS: u64 = 10;

/// Strongly-typed subset of the plugin manifest.
#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub runtime: String,
    pub entrypoint: String,
    #[serde(default)]
    pub capabilities: CapabilityMap,
    #[serde(default)]
    pub resources: Resources,
    /// Ask the host to wake the plugin at a fixed interval.
    #[serde(default)]
    pub schedule: Option<Schedule>,
    /// Signature claim metadata. Multiple entries are allowed (e.g. one
    /// cosign-keyless + one signed-by-key claim). The plugin host doesn't
    /// trust the manifest's claims by themselves — they're informational
    /// for `iotctl plugin list` and the panel; trust comes from
    /// out-of-band cosign-style verification at install time.
    #[serde(default)]
    pub signatures: Vec<SignatureClaim>,
}

/// Timer request. The host calls `on-message` with the subject
/// [`crate::runtime::TIMER_SUBJECT`] right after `init` and then every
/// `interval_seconds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Schedule {
    pub interval_seconds: u64,
}

/// One element of `manifest.signatures[]`. Mirrors `cosign sign-blob` +
/// Rekor / Fulcio output: a mechanism, an OIDC identity (for keyless),
/// and a Rekor entry id.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SignatureClaim {
    /// `cosign-keyless`, `cosign-key`, `minisign`, …
    #[serde(default)]
    pub mechanism: String,
    /// OIDC subject for keyless mode (e.g. `developer@example.com`),
    /// the key fingerprint for signed-by-key, etc.
    #[serde(default)]
    pub identity: String,
    /// OIDC issuer for keyless mode (`https://github.com/login/oauth`,
    /// `https://accounts.google.com`, …).
    #[serde(default)]
    pub issuer: String,
    /// Rekor transparency-log entry UUID.
    #[serde(default)]
    pub rekor_entry: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Resources {
    #[serde(default = "default_mem_mb_max")]
    pub memory_mb_max: u64,
    #[serde(default = "default_cpu_pct_max")]
    pub cpu_pct_max: u32,
    #[serde(default)]
    pub fuel_max: u64,
}

const fn default_mem_mb_max() -> u64 {
    128
}
const fn default_cpu_pct_max() -> u32 {
    25
}

impl Manifest {
    /// Parse a manifest from a file on disk and enforce host-supported
    /// schema_version + runtime.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ManifestError> {
        let bytes = std::fs::read(path.as_ref())?;
        enforce(serde_yaml::from_slice(&bytes)?)
    }
}

/// The validation rules of [`Manifest::load`], on an already-parsed instance.
fn enforce(m: Manifest) -> Result<Manifest, ManifestError> {
    if m.schema_version != 1 {
        return Err(ManifestError::UnsupportedSchema(m.schema_version));
    }
    if m.runtime != "wasm-component" {
        return Err(ManifestError::UnsupportedRuntime(m.runtime));
    }
    if let Some(s) = m.schedule {
        if s.interval_seconds < MIN_INTERVAL_SECONDS {
            return Err(ManifestError::IntervalTooShort(s.interval_seconds));
        }
    }
    Ok(m)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    const DEMO_ECHO: &str = r#"
schema_version: 1
id: demo-echo
name: Demo Echo
version: 0.1.0
description: Round-trips every message.
runtime: wasm-component
entrypoint: plugin.wasm
capabilities:
  bus:
    publish:
      - "device.demo-echo.>"
    subscribe:
      - "cmd.demo-echo.>"
resources:
  memory_mb_max: 32
  cpu_pct_max: 5
"#;

    #[test]
    fn parses_known_shape() {
        let m: Manifest = serde_yaml::from_str(DEMO_ECHO).expect("parse");
        assert_eq!(m.id, "demo-echo");
        assert_eq!(m.entrypoint, "plugin.wasm");
        assert_eq!(m.capabilities.bus.publish, vec!["device.demo-echo.>"]);
        assert_eq!(m.resources.memory_mb_max, 32);
    }

    #[test]
    fn schedule_is_optional_and_has_a_floor() {
        let m: Manifest = serde_yaml::from_str(DEMO_ECHO).expect("parse");
        assert_eq!(enforce(m).expect("valid").schedule, None);

        let with = |s: u64| {
            let src = format!("{DEMO_ECHO}schedule:\n  interval_seconds: {s}\n");
            enforce(serde_yaml::from_str(&src).expect("parse"))
        };
        assert_eq!(
            with(600).expect("valid").schedule.unwrap().interval_seconds,
            600
        );
        assert!(matches!(with(1), Err(ManifestError::IntervalTooShort(1))));
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let src = DEMO_ECHO.replace("schema_version: 1", "schema_version: 99");
        let m: Manifest = serde_yaml::from_str(&src).expect("parse");
        assert!(matches!(
            super::enforce(m),
            Err(ManifestError::UnsupportedSchema(99))
        ));
    }

    #[test]
    fn rejects_unsupported_runtime() {
        let src = DEMO_ECHO.replace("runtime: wasm-component", "runtime: oci-container");
        let m: Manifest = serde_yaml::from_str(&src).expect("parse");
        assert!(matches!(
            super::enforce(m),
            Err(ManifestError::UnsupportedRuntime(_))
        ));
    }
}
