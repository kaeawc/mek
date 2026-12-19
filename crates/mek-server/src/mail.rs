//! Mail to people through Cloudflare Email (owner, 2026-12-18; docs/accounts.md): the REST call
//! `POST /client/v4/accounts/{account}/email/sending/send` with an API token.
//!
//! The token is a secret: it goes only in the `Authorization` header and is never logged. A failure is
//! logged with the status and Cloudflare's error codes, never the mail or the address.
#![deny(clippy::arithmetic_side_effects)]

use bytes::Bytes;
use http::{HeaderValue, Method, header};
use mek_accounts::{Mail, Mailer};
use mek_core::cache::BoxFut;
use std::time::Duration;

/// Cloudflare's API.
const API: &str = "https://api.cloudflare.com/client/v4";

/// The longest answer read: an envelope with a few errors.
const MAX_ANSWER: usize = 64 * 1024;

/// What sending through Cloudflare Email takes, from `mek serve`'s environment.
#[derive(Clone)]
pub struct Settings {
    account: String,
    token: String,
    from: String,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").field("account", &self.account).field("token", &"<redacted>").field("from", &self.from).finish()
    }
}

/// The variables, in the order they are named when one is missing.
pub const VARS: [&str; 3] = ["MEK_MAIL_ACCOUNT_ID", "MEK_MAIL_TOKEN", "MEK_MAIL_FROM"];

impl Settings {
    /// All three variables, or none: `Ok(None)` when none is set, and the first missing or malformed
    /// one's name otherwise.
    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Result<Option<Settings>, &'static str> {
        let read = |name| var(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let [account, token, from] = VARS.map(read);
        if account.is_none() && token.is_none() && from.is_none() {
            return Ok(None);
        }
        let account = account.filter(|a| a.chars().all(|c| c.is_ascii_hexdigit())).ok_or(VARS[0])?;
        let token = token.filter(|t| HeaderValue::try_from(format!("Bearer {t}")).is_ok()).ok_or(VARS[1])?;
        let from = from.filter(|f| mek_accounts::Email::parse(f).is_ok()).ok_or(VARS[2])?;
        Ok(Some(Settings { account, token, from }))
    }
}

/// Sends through Cloudflare Email.
pub struct Cloudflare {
    client: mek_client::HttpClient,
    url: String,
    auth: HeaderValue,
    from: String,
}

impl Cloudflare {
    pub fn new(settings: &Settings) -> Result<Cloudflare, mek_client::Error> {
        Self::at(API, settings)
    }

    /// At another address than Cloudflare's: a test's server.
    pub fn at(api: &str, settings: &Settings) -> Result<Cloudflare, mek_client::Error> {
        let client = mek_client::HttpClient::new(mek_client::ClientOptions {
            timeout: Duration::from_secs(10),
            max_body: Some(MAX_ANSWER),
            ..mek_client::ClientOptions::default()
        })?;
        let mut auth = HeaderValue::try_from(format!("Bearer {}", settings.token))
            .map_err(|e| mek_client::Error::Url(String::new(), e.to_string()))?;
        auth.set_sensitive(true);
        Ok(Cloudflare {
            client,
            url: format!("{}/accounts/{}/email/sending/send", api.trim_end_matches('/'), settings.account),
            auth,
            from: settings.from.clone(),
        })
    }
}

/// Cloudflare's answer: whether it was sent, and the codes of what went wrong.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Envelope {
    success: bool,
    errors: Vec<Problem>,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Problem {
    code: serde_json::Value,
}

impl Mailer for Cloudflare {
    fn send(&self, mail: Mail) -> BoxFut<'static, Result<(), String>> {
        let body = serde_json::json!({
            "to": mail.to.as_str(),
            "from": self.from,
            "subject": mail.subject,
            "text": mail.text,
            "html": mail.html,
        });
        let (client, url, auth) = (self.client.clone(), self.url.clone(), self.auth.clone());
        Box::pin(async move {
            let json = Bytes::from(serde_json::to_vec(&body).map_err(|e| e.to_string())?);
            let headers = [(header::CONTENT_TYPE, HeaderValue::from_static("application/json")), (header::AUTHORIZATION, auth)];
            let answer = client.send(Method::POST, &url, &headers, Some(json)).await.map_err(|e| format!("Cloudflare Email: {e}"))?;
            let envelope: Envelope = serde_json::from_slice(&answer.body).unwrap_or_default();
            if answer.status.is_success() && envelope.success {
                return Ok(());
            }
            let codes: Vec<String> = envelope.errors.iter().map(|p| p.code.to_string()).collect();
            Err(format!("Cloudflare Email answered {} with error codes [{}]", answer.status.as_u16(), codes.join(", ")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use std::sync::{Arc, Mutex};

    fn env<'a>(pairs: &'a [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned())
    }

    const ALL: [(&str, &str); 3] =
        [("MEK_MAIL_ACCOUNT_ID", "0123abcd"), ("MEK_MAIL_TOKEN", "tok-secret"), ("MEK_MAIL_FROM", "mek@mek.example")];

    #[test]
    fn settings_are_all_three_or_none() {
        assert!(Settings::from_env(env(&[])).expect("none").is_none());
        let s = Settings::from_env(env(&ALL)).expect("all").expect("some");
        assert!(!format!("{s:?}").contains("tok-secret"), "{s:?}");
        assert_eq!(Settings::from_env(env(&ALL[1..])).err(), Some("MEK_MAIL_ACCOUNT_ID"));
        assert_eq!(Settings::from_env(env(&[ALL[0], ALL[2]])).err(), Some("MEK_MAIL_TOKEN"));
        assert_eq!(Settings::from_env(env(&[ALL[0], ALL[1], ("MEK_MAIL_FROM", "not an address")])).err(), Some("MEK_MAIL_FROM"));
        assert_eq!(Settings::from_env(env(&[("MEK_MAIL_ACCOUNT_ID", "../x"), ALL[1], ALL[2]])).err(), Some("MEK_MAIL_ACCOUNT_ID"));
    }

    type Seen = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

    /// A stand-in for Cloudflare's API that answers `status` and `answer`, and keeps what it was sent.
    async fn cloudflare(status: StatusCode, answer: &'static str) -> (String, Seen, tokio::task::JoinHandle<()>) {
        let seen: Seen = Arc::default();
        let app = axum::Router::new()
            .route(
                "/client/v4/accounts/{account}/email/sending/send",
                post(
                    move |State(seen): State<Seen>,
                          axum::extract::Path(account): axum::extract::Path<String>,
                          headers: HeaderMap,
                          body: String| async move {
                        let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
                        let json = serde_json::from_str(&body).unwrap_or_default();
                        seen.lock().expect("lock").push((account, auth, json));
                        (status, answer)
                    },
                ),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        (format!("http://{addr}/client/v4"), seen, server)
    }

    fn mail() -> Mail {
        mek_accounts::mail::Letters::new("https://mek.example")
            .two_factor_off(&mek_accounts::Email::parse("ada@example.com").expect("an address"))
    }

    #[tokio::test]
    async fn a_mail_is_posted_with_the_token_and_the_sender() {
        let (api, seen, server) = cloudflare(StatusCode::OK, r#"{"success": true, "errors": [], "result": {}}"#).await;
        let settings = Settings::from_env(env(&ALL)).expect("all").expect("some");
        Cloudflare::at(&api, &settings).expect("client").send(mail()).await.expect("sent");
        let seen = seen.lock().expect("lock").clone();
        assert_eq!(seen.len(), 1);
        let (account, auth, body) = &seen[0];
        assert_eq!(account, "0123abcd");
        assert_eq!(auth, "Bearer tok-secret");
        assert_eq!(body["to"], "ada@example.com");
        assert_eq!(body["from"], "mek@mek.example");
        assert_eq!(body["subject"], "Two-factor is off for your mek account");
        assert!(body["html"].as_str().is_some_and(|h| h.starts_with("<p>")), "{body}");
        server.abort();
    }

    #[tokio::test]
    async fn a_refusal_names_the_status_and_codes_but_not_the_mail() {
        let (api, _, server) = cloudflare(
            StatusCode::FORBIDDEN,
            r#"{"success": false, "errors": [{"code": 10000, "message": "ada@example.com sender_not_configured"}]}"#,
        )
        .await;
        let settings = Settings::from_env(env(&ALL)).expect("all").expect("some");
        let error = Cloudflare::at(&api, &settings).expect("client").send(mail()).await.expect_err("refused");
        assert_eq!(error, "Cloudflare Email answered 403 with error codes [10000]");
        server.abort();
    }
}
