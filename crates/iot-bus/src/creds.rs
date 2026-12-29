//! NATS `.creds` files: mint, write, read (see
//! [`crate::jwt::format_creds_file`] for the layout).

use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};

use crate::jwt::{format_creds_file, issue_user_jwt, JwtError, UserAcl, UserClaims};

/// User-JWT lifetime, 90 days, so leaked creds stop working on a sane
/// horizon. The plugin host renews plugin creds; `iotctl nats
/// mint-services` renews service creds.
pub const USER_JWT_TTL_SECS: u64 = 90 * 24 * 60 * 60;

/// Seconds since the Unix epoch.
#[must_use]
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Mint a user JWT valid for [`USER_JWT_TTL_SECS`] from now and return the
/// `.creds` file contents.
///
/// # Errors
/// Signing or seed-encoding failure.
pub fn mint(
    account: &nkeys::KeyPair,
    user: &nkeys::KeyPair,
    name: &str,
    acl: &UserAcl,
) -> Result<String, JwtError> {
    let mut id = [0u8; 16];
    OsRng.fill_bytes(&mut id);
    let now = unix_now();
    let exp = now.saturating_add(USER_JWT_TTL_SECS);
    let jwt = issue_user_jwt(
        account,
        &user.public_key(),
        name,
        acl,
        now,
        exp,
        &B64URL.encode(id),
    )?;
    Ok(format_creds_file(&jwt, &user.seed()?))
}

/// Write a creds file readable only by the current user. It is renamed
/// into place, since a running service may read it at any time.
///
/// # Errors
/// Filesystem errors, with the path in the message.
pub fn write(path: &Path, contents: &str) -> io::Result<()> {
    let tmp = path.with_extension("creds.tmp");
    std::fs::write(&tmp, contents)
        .and_then(|()| crate::secfile::restrict_permissions(&tmp))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| io::Error::new(e.kind(), format!("write {}: {e}", path.display())))
}

/// Read the `allow_pub` / `allow_sub` lists from the `acl.json` that
/// `iotctl plugin install` writes.
///
/// # Errors
/// The file can't be read or isn't JSON.
pub fn read_acl(path: &Path) -> io::Result<UserAcl> {
    std::fs::read_to_string(path)
        .and_then(|raw| Ok(serde_json::from_str(&raw)?))
        .map_err(|e| io::Error::new(e.kind(), format!("read {}: {e}", path.display())))
}

/// A parsed `.creds` file.
#[allow(missing_debug_implementations)] // holds a private key
pub struct Creds {
    jwt: String,
    user: nkeys::KeyPair,
}

impl Creds {
    /// Read and parse `path`.
    ///
    /// # Errors
    /// The file can't be read, or lacks a JWT or a valid nkey seed. The
    /// message names the path, never the contents.
    pub fn load(path: &Path) -> io::Result<Self> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| io::Error::new(e.kind(), format!("read {}: {e}", path.display())))?;
        Self::parse(&raw).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a NATS creds file", path.display()),
            )
        })
    }

    fn parse(raw: &str) -> Option<Self> {
        let jwt = block(raw, "-----BEGIN NATS USER JWT-----")?.to_owned();
        let user = nkeys::KeyPair::from_seed(block(raw, "-----BEGIN USER NKEY SEED-----")?).ok()?;
        Some(Self { jwt, user })
    }

    /// The JWT's claims, without checking its signature.
    #[must_use]
    pub fn claims(&self) -> Option<UserClaims> {
        let payload = self.jwt.split('.').nth(1)?;
        serde_json::from_slice(&B64URL.decode(payload).ok()?).ok()
    }

    /// Answer the server's connect challenge.
    ///
    /// # Errors
    /// Signing failure from the nkeys crate.
    pub fn sign_nonce(&self, nonce: &[u8]) -> io::Result<async_nats::Auth> {
        let mut auth = async_nats::Auth::new();
        auth.signature = Some(self.user.sign(nonce).map_err(io::Error::other)?);
        auth.jwt = Some(self.jwt.clone());
        Ok(auth)
    }
}

/// The line after `header`.
fn block<'a>(raw: &'a str, header: &str) -> Option<&'a str> {
    raw.lines()
        .skip_while(|l| l.trim() != header)
        .nth(1)
        .map(str::trim)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn minted_file_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let acl_path = dir.path().join("acl.json");
        std::fs::write(
            &acl_path,
            r#"{"plugin_id": "demo-echo", "user_nkey": "UAAAA",
                "allow_pub": ["device.demo-echo.>"], "allow_sub": ["cmd.demo-echo.>"]}"#,
        )
        .unwrap();
        let account = nkeys::KeyPair::new_account();
        let user = nkeys::KeyPair::new_user();
        let path = dir.path().join("nats.creds");
        let acl = read_acl(&acl_path).unwrap();
        write(&path, &mint(&account, &user, "demo-echo", &acl).unwrap()).unwrap();

        let claims = Creds::load(&path).unwrap().claims().unwrap();
        assert_eq!(claims.iss, account.public_key());
        assert_eq!(claims.sub, user.public_key());
        assert_eq!(claims.exp - claims.iat, USER_JWT_TTL_SECS);
        assert_eq!(claims.nats.publish.allow, ["device.demo-echo.>"]);
        assert_eq!(claims.nats.subscribe.allow, ["cmd.demo-echo.>"]);
    }

    #[test]
    fn parses_what_format_creds_file_writes() {
        let user = nkeys::KeyPair::new_user();
        let raw = format_creds_file("header.payload.sig", &user.seed().unwrap());
        // Windows checkouts and editors may leave CRLF line endings.
        for raw in [raw.clone(), raw.replace('\n', "\r\n")] {
            let creds = Creds::parse(&raw).unwrap();
            let auth = creds.sign_nonce(b"nonce").unwrap();
            assert_eq!(auth.jwt.as_deref(), Some("header.payload.sig"));
            user.verify(b"nonce", &auth.signature.unwrap()).unwrap();
        }
    }

    #[test]
    fn rejects_files_without_both_blocks() {
        assert!(Creds::parse("").is_none());
        assert!(Creds::parse("-----BEGIN NATS USER JWT-----\na.b.c\n").is_none());
        assert!(Creds::parse(&format_creds_file("a.b.c", "not-a-seed")).is_none());
    }
}
