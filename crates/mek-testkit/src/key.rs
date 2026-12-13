//! A private key no one else has and no file holds.

use std::process::{Command, Stdio};

/// A new RSA key, made for this test alone, in the PEM form GitHub gives an App's key in (PKCS#1).
/// `openssl` makes it: ring only uses such keys.
///
/// # Panics
/// If `openssl` isn't installed or makes no key.
#[must_use]
#[expect(clippy::disallowed_methods, reason = "ring can't make an RSA key, and a crate that can would only be for tests")]
pub fn rsa_key() -> String {
    // OpenSSL 3 makes PKCS#8 without `-traditional`, which LibreSSL doesn't know and doesn't need.
    for args in [&["genrsa", "-traditional", "2048"][..], &["genrsa", "2048"]] {
        let out = Command::new("openssl").args(args).stdin(Stdio::null()).output().expect("run openssl");
        let pem = String::from_utf8(out.stdout).expect("PEM is text");
        if out.status.success() && pem.contains("BEGIN RSA PRIVATE KEY") {
            return pem;
        }
    }
    panic!("openssl made no RSA key in PKCS#1 form");
}
