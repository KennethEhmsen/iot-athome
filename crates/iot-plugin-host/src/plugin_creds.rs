//! Each plugin's own NATS login.
//!
//! `iotctl plugin install` leaves `nats.nkey` (the plugin's key),
//! `acl.json` (its subjects) and `nats.creds` (a 90-day JWT for the two) in
//! the install directory. The host opens one connection per plugin with
//! them, and re-issues the JWT well before it runs out. See ADR-0016.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context as _, Result};
use iot_bus::{creds, Bus};
use nkeys::KeyPair;

const CREDS_FILE: &str = "nats.creds";

/// Renew when less than this is left: a third of the lifetime, so a host
/// that is off for a few weeks still starts with valid creds.
const RENEW_WITHIN_SECS: u64 = creds::USER_JWT_TTL_SECS / 3;

const CHECK_EVERY: Duration = Duration::from_hours(1);
const CONNECT_RETRY: Duration = Duration::from_secs(30);

/// Read the account seed that signs plugin JWTs.
///
/// # Errors
/// The file can't be read or isn't an nkey seed.
pub fn load_account(path: &Path) -> Result<KeyPair> {
    let seed = std::fs::read_to_string(path)
        .with_context(|| format!("read NATS account seed {}", path.display()))?;
    KeyPair::from_seed(seed.trim())
        .map_err(|e| anyhow!("parse NATS account seed {}: {e}", path.display()))
}

/// Renew the creds of every plugin that needs it. One plugin's failure is
/// logged and doesn't stop the others.
pub fn renew_all(account: &KeyPair, install_dirs: &[PathBuf]) {
    for dir in install_dirs {
        match renew_if_due(account, dir, creds::unix_now()) {
            Ok(true) => tracing::info!(dir = %dir.display(), "renewed plugin NATS creds"),
            Ok(false) => {}
            Err(e) => tracing::error!(
                dir = %dir.display(),
                error = %format!("{e:#}"),
                "renewing plugin NATS creds failed"
            ),
        }
    }
}

/// Run [`renew_all`] every hour. Running plugins pick up the new file when
/// the broker drops their connection at expiry and the client reconnects.
pub async fn keep_renewed(account: KeyPair, install_dirs: Vec<PathBuf>) {
    loop {
        tokio::time::sleep(CHECK_EVERY).await;
        renew_all(&account, &install_dirs);
    }
}

/// Re-issue `nats.creds` in `install_dir` if it is missing, unreadable,
/// signed by another account (the trust root was replaced), or about to
/// expire. Returns whether it did. The plugin keeps its key and subjects.
fn renew_if_due(account: &KeyPair, install_dir: &Path, now: u64) -> Result<bool> {
    let path = install_dir.join(CREDS_FILE);
    let current = creds::Creds::load(&path).ok().and_then(|c| c.claims());
    if current.is_some_and(|c| {
        c.iss == account.public_key() && c.exp > now.saturating_add(RENEW_WITHIN_SECS)
    }) {
        return Ok(false);
    }

    let seed = std::fs::read_to_string(install_dir.join("nats.nkey")).context("read nats.nkey")?;
    let user = KeyPair::from_seed(seed.trim()).map_err(|e| anyhow!("parse nats.nkey: {e}"))?;
    let acl = creds::read_acl(&install_dir.join("acl.json"))?;
    let blob = creds::mint(account, &user, &dir_name(install_dir), &acl)
        .map_err(|e| anyhow!("mint: {e}"))?;
    creds::write(&path, &blob)?;
    Ok(true)
}

/// Open the plugin's own connection. `None` when it has no `nats.creds`,
/// in which case it shares the host's.
///
/// Waits until the broker accepts the creds: starting a plugin that can't
/// reach the bus would only make it look healthy.
pub async fn connect(host_bus: &iot_bus::Config, install_dir: &Path) -> Option<Bus> {
    let path = install_dir.join(CREDS_FILE);
    let plugin = dir_name(install_dir);
    if !path.is_file() {
        tracing::warn!(plugin = %plugin, "no nats.creds — sharing the host's bus connection");
        return None;
    }
    let cfg = iot_bus::Config {
        publisher: plugin.clone(),
        creds_path: Some(path),
        ..host_bus.clone()
    };
    loop {
        match Bus::connect(cfg.clone()).await {
            Ok(bus) => return Some(bus),
            Err(e) => tracing::error!(
                plugin = %plugin,
                error = %e,
                retry_secs = CONNECT_RETRY.as_secs(),
                "plugin bus connect failed; if its creds expired, set IOT_NATS_ACCOUNT_SEED or reinstall it"
            ),
        }
        tokio::time::sleep(CONNECT_RETRY).await;
    }
}

/// The install directory is named after the plugin id.
fn dir_name(install_dir: &Path) -> String {
    install_dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn claims(dir: &Path) -> iot_bus::jwt::UserClaims {
        creds::Creds::load(&dir.join(CREDS_FILE))
            .unwrap()
            .claims()
            .unwrap()
    }

    #[test]
    fn renews_only_when_due() {
        let td = tempfile::tempdir().unwrap();
        let dir = td.path().join("demo-echo");
        std::fs::create_dir(&dir).unwrap();
        let account = KeyPair::new_account();
        let user = KeyPair::new_user();
        std::fs::write(dir.join("nats.nkey"), user.seed().unwrap()).unwrap();
        std::fs::write(
            dir.join("acl.json"),
            r#"{"allow_pub": ["device.demo-echo.>"], "allow_sub": []}"#,
        )
        .unwrap();
        let now = creds::unix_now();

        // Missing: issued for the installed key, name and subjects.
        assert!(renew_if_due(&account, &dir, now).unwrap());
        let first = claims(&dir);
        assert_eq!(first.name, "demo-echo");
        assert_eq!(first.sub, user.public_key());
        assert_eq!(first.nats.publish.allow, ["device.demo-echo.>"]);

        // Fresh: left alone. Inside the last third, or expired: renewed.
        assert!(!renew_if_due(&account, &dir, now).unwrap());
        assert!(!renew_if_due(&account, &dir, first.exp - RENEW_WITHIN_SECS - 1).unwrap());
        assert_eq!(claims(&dir).jti, first.jti);
        assert!(renew_if_due(&account, &dir, first.exp - RENEW_WITHIN_SECS).unwrap());
        assert_ne!(claims(&dir).jti, first.jti);
        assert!(renew_if_due(&account, &dir, first.exp + 1).unwrap());

        // Trust root replaced: re-issued under the new account.
        let replaced = KeyPair::new_account();
        assert!(renew_if_due(&replaced, &dir, now).unwrap());
        assert_eq!(claims(&dir).iss, replaced.public_key());

        // Garbage on disk doesn't wedge the plugin.
        std::fs::write(dir.join(CREDS_FILE), "junk").unwrap();
        assert!(renew_if_due(&replaced, &dir, now).unwrap());
    }
}
