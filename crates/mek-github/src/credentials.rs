//! What must never be printed: no type here shows its content in `Debug`, and none has a `Display`.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use mek_tls::pki::PrivateKeyDer;
use mek_tls::pki::pem::PemObject as _;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use std::fmt;
use std::time::Duration;

/// A token or the webhook secret.
pub(crate) struct Secret(pub(crate) String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The App's private key. It only signs.
pub(crate) struct AppKey(RsaKeyPair);

impl fmt::Debug for AppKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppKey(..)")
    }
}

impl AppKey {
    /// Reads the key as GitHub gives it, an RSA key in PEM (PKCS#1), or the same in base64, which fits
    /// on one line.
    pub(crate) fn parse(text: &str) -> Option<AppKey> {
        let text = text.trim();
        let pem = if text.starts_with("-----BEGIN") { text.as_bytes().to_vec() } else { STANDARD.decode(text).ok()? };
        let PrivateKeyDer::Pkcs1(der) = PrivateKeyDer::from_pem_slice(&pem).ok()? else { return None };
        RsaKeyPair::from_der(der.secret_pkcs1_der()).ok().map(AppKey)
    }

    /// The token (JWT) with which mek says it is the App. GitHub allows one to last ten minutes; this
    /// one starts a minute ago, for clocks that differ.
    pub(crate) fn token(&self, app_id: u64, now: Duration) -> Option<Secret> {
        let now = now.as_secs();
        let claims = serde_json::json!({
            "iat": now.saturating_sub(60),
            "exp": now.saturating_add(540),
            "iss": app_id.to_string(),
        });
        let mut token = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        token.push('.');
        token.push_str(&URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; self.0.public().modulus_len()];
        self.0.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), token.as_bytes(), &mut signature).ok()?;
        token.push('.');
        token.push_str(&URL_SAFE_NO_PAD.encode(signature));
        Some(Secret(token))
    }

    /// The public half, for a fake GitHub to check a token with.
    #[cfg(any(test, feature = "fake"))]
    pub(crate) fn public(&self) -> Vec<u8> {
        self.0.public().as_ref().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_read_from_pem_and_from_its_base64() {
        let pem = mek_testkit::rsa_key();
        let direct = AppKey::parse(&pem).expect("PEM");
        let encoded = AppKey::parse(&STANDARD.encode(&pem)).expect("base64 of PEM");
        assert_eq!(direct.public(), encoded.public());
        assert_eq!(format!("{direct:?} {:?}", Secret(pem.clone())), "AppKey(..) Secret(..)");
        for bad in ["", "x", "-----BEGIN RSA PRIVATE KEY-----", &pem[..pem.len() / 2], &STANDARD.encode("hello")] {
            assert!(AppKey::parse(bad).is_none(), "{bad:?}");
        }
    }
}
