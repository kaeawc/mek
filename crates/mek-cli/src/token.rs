//! The token of one host: from the environment, else from `gh`. mek has no flag for one; the only one
//! it stores is its own server's, that `mek auth login` got ([`hosts`](crate::hosts)). [`Token`] is made
//! for a host of GitHub's and only `github.rs` can read it; [`MekToken`] is mek's, for mek's own server
//! only. Neither type is ever the other, so neither token reaches the other's host.

use crate::error::Error;
use crate::host::{Host, Kind, Surroundings};
use std::fmt;

/// The variables `gh` reads a token from.
pub(crate) const VARIABLES: &[&str] = &["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];

/// A token. It has no `Display`, and its `Debug` doesn't show it.
pub struct Token(pub(crate) String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// mek's token, `MEK_TOKEN`. Like [`Token`], it has no `Display`, and its `Debug` doesn't show it.
#[derive(Clone)]
pub struct MekToken(pub(crate) String);

impl fmt::Debug for MekToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MekToken(..)")
    }
}

impl MekToken {
    /// A token mek's server gave, such as the one `mek auth login` keeps.
    pub fn new(token: String) -> MekToken {
        MekToken(token)
    }

    /// The token itself, for the `Authorization` header of a request to mek's server and nowhere else.
    pub fn reveal(&self) -> &str {
        &self.0
    }

    /// `MEK_TOKEN`, if it is set. Never a GitHub variable, and never `gh`'s.
    pub(crate) fn find(around: &dyn Surroundings) -> Option<MekToken> {
        around.var("MEK_TOKEN").map(MekToken)
    }
}

impl Token {
    /// The token for `host`.
    ///
    /// A variable doesn't say which host its token is for, and the host can come from the remote of a
    /// checkout that someone else prepared. So mek is stricter than `gh`: `GH_TOKEN` is for github.com,
    /// or for the `SUBDOMAIN.ghe.com` that `GH_HOST` names; `GH_ENTERPRISE_TOKEN` is only for the server
    /// that `GH_HOST` names.
    pub fn find(host: &Host, around: &dyn Surroundings) -> Result<Token, Error> {
        let named = around.var("GH_HOST").and_then(|name| Host::parse(&name));
        let (names, belongs): (&[&str], bool) = match host.kind {
            Kind::GitHub => (&VARIABLES[..2], named.as_ref().is_none_or(|n| n.kind != Kind::Residency)),
            Kind::Residency => (&VARIABLES[..2], named.as_ref() == Some(host)),
            Kind::Enterprise => (&VARIABLES[2..], named.as_ref() == Some(host)),
            Kind::Mek => {
                let hint = "mek's server takes MEK_TOKEN, never a GitHub token".into();
                return Err(Error::SignIn { host: host.to_string(), hint });
            }
        };
        let set = names.iter().find_map(|name| Some((*name, around.var(name)?)));
        let found = match &set {
            Some((_, token)) if belongs => Some(token.clone()),
            _ => around.gh_token(&host.to_string()),
        };
        found.map(Token).ok_or_else(|| {
            let mut hint = format!("run `gh auth login --hostname {host}`, or set {}", names[0]);
            if host.kind != Kind::GitHub {
                hint.push_str(&format!(" and GH_HOST={host}"));
            }
            if let Some((name, _)) = set {
                hint.push_str(&format!(" ({name} is set, but not used: GH_HOST doesn't say that it belongs to {host})"));
            }
            Error::SignIn { host: host.to_string(), hint }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Around;

    fn token(host: &str, around: &Around) -> Result<String, String> {
        Token::find(&Host::parse(host).expect(host), around).map(|t| t.0).map_err(|e| e.to_string())
    }

    #[test]
    fn the_environment_comes_before_gh() {
        let around = Around::default().var("GITHUB_TOKEN", "second").gh("github.com", "stored");
        assert_eq!(token("github.com", &around), Ok("second".into()));
        assert_eq!(token("github.com", &around.var("GH_TOKEN", "first")), Ok("first".into()));
        assert_eq!(token("github.com", &Around::default().gh("github.com", "stored")), Ok("stored".into()));
    }

    /// The remote of a checkout chooses the host. It must not choose who gets the token.
    #[test]
    fn a_variable_goes_to_the_host_it_belongs_to_and_to_no_other() {
        let all = Around::default().var("GH_TOKEN", "dotcom").var("GH_ENTERPRISE_TOKEN", "server");
        assert_eq!(token("github.com", &all), Ok("dotcom".into()));
        for host in ["evil.example", "evil.ghe.com", "github.com.evil.example"] {
            let error = token(host, &all).expect_err(host);
            assert!(error.contains("is set, but not used") && !error.contains("dotcom") && !error.contains("server"), "{error}");
        }
        assert_eq!(token("evil.example", &all.clone().gh("evil.example", "its own")), Ok("its own".into()));

        let server = all.clone().var("GH_HOST", "git.example.com");
        assert_eq!(token("git.example.com", &server), Ok("server".into()));
        assert_eq!(token("github.com", &server), Ok("dotcom".into()));
        assert!(token("git.example.com:8443", &server).is_err(), "another port is another server");

        let residency = all.var("GH_HOST", "acme.ghe.com");
        assert_eq!(token("acme.ghe.com", &residency), Ok("dotcom".into()));
        assert!(token("github.com", &residency).is_err(), "then GH_TOKEN is acme's");
    }

    #[test]
    fn without_a_token_the_error_says_what_to_do() {
        assert_eq!(
            token("github.com", &Around::default()),
            Err("not signed in to github.com: run `gh auth login --hostname github.com`, or set GH_TOKEN".into())
        );
        assert_eq!(
            token("git.example.com", &Around::default()),
            Err("not signed in to git.example.com: run `gh auth login --hostname git.example.com`, or set GH_ENTERPRISE_TOKEN and GH_HOST=git.example.com".into())
        );
        assert_eq!(format!("{:?}", Token("secret".into())), "Token(..)");
    }
}
