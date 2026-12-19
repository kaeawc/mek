//! mek's account pages (docs/accounts.md, step 6): sign-up, sign-in, two-factor, the mailed links'
//! pages and the security settings, under `/account/`. One HTML page draws them all from its path, with
//! a script and a style sheet of its own, over `/api/account`.
//!
//! They are mek's own pages, not the app's: they work before anyone is signed in, need the browser's
//! passkeys (`navigator.credentials`), and are outside Cloudflare Access's `/app/`, so a person who isn't
//! the owner can reach them. Like the API, they are there only with `MEK_ACCOUNTS=on`.
//!
//! The policy lets the page run only its own script and style, talk only to its own origin, and be framed
//! by nobody. The page sends no `Referer`, so a mailed link's token, after `#`, never reaches a log.

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};

const PAGE: &str = include_str!("account_pages/page.html");
const SCRIPT: &str = include_str!("account_pages/account.js");
const STYLE: &str = include_str!("account_pages/account.css");

/// The pages' Content Security Policy.
pub const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
     img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn answer(kind: &'static str, cache: &'static str, body: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static(kind)),
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY)),
        (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
    ];
    (headers, body).into_response()
}

/// `GET /account/` and every page under it: the one page, which draws the one its path names.
pub(crate) async fn page() -> Response {
    answer("text/html; charset=utf-8", "no-store", PAGE)
}

/// `GET /account/account.js`.
pub(crate) async fn script() -> Response {
    answer("text/javascript; charset=utf-8", "no-cache", SCRIPT)
}

/// `GET /account/account.css`.
pub(crate) async fn style() -> Response {
    answer("text/css; charset=utf-8", "no-cache", STYLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_loads_only_its_own_script_and_style() {
        assert!(PAGE.contains(r#"<script src="/account/account.js" defer></script>"#));
        assert!(PAGE.contains(r#"<link rel="stylesheet" href="/account/account.css">"#));
        assert_eq!(PAGE.matches("<script").count(), 1, "no inline script: the policy would refuse it");
        assert!(!PAGE.contains("style="), "no inline style");
        assert!(!SCRIPT.contains("innerHTML"), "text from the server goes in as text");
        assert!(!SCRIPT.contains("eval("));
    }

    #[test]
    fn the_script_calls_only_routes_that_exist() {
        let api = include_str!("api.rs");
        for call in SCRIPT.split("\"/api/account").skip(1) {
            let path = format!("/api/account{}", call.split('"').next().unwrap_or_default());
            assert!(api.contains(&format!(".route(\"{path}\"")), "{path} is not a route");
        }
    }
}
