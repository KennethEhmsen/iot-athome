//! Reading NATS `.creds` files (see [`crate::jwt::format_creds_file`] for
//! the layout).

use std::io;
use std::path::Path;

/// A parsed `.creds` file.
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
    use crate::jwt::format_creds_file;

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
