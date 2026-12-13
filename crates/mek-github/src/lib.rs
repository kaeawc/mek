//! mek's GitHub App. A webhook says that a pull request changed; mek looks at it and posts one check,
//! about its `Cargo.lock` (docs/design.md, step 1).
//!
//! - [`Receiver`] takes a delivery. It checks the signature before it parses anything, ignores all but
//!   pull requests of the allowed repositories, and queues the rest.
//! - [`Worker`] takes them from the queue, one at a time.
//! - `lock.rs` decides, with lock-rules, within limits of size and time, on what Cargo could have written.
//!
//! **A delivery is only a hint.** The worker uses its repository, number and installation, and asks
//! GitHub for everything else as it is now. So a delivery that comes twice, late or out of order can't
//! bring an old answer back, and a check that is already there isn't posted again.
//!
//! **Credentials stay here.** The webhook secret, the App's key, the tokens made with it and the headers
//! that carry them have no readable `Debug`, and no error quotes what GitHub answered.
#![deny(clippy::arithmetic_side_effects)]

mod api;
mod credentials;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod lock;
mod queue;
mod settings;
mod webhook;
mod worker;

pub use api::{Error, Http, http_client};
pub use lock::Conclusion;
pub use settings::{Repository, Settings, SettingsError};
pub use webhook::{Answer, MAX_DELIVERY, Receiver, Signature};
pub use worker::{Worker, start};

/// What mek may do in a repository, as GitHub names it. Each token is asked for with exactly these.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("checks", "write"),
    ("contents", "read"),
    // To be told about pull requests, and to read whether one is open and where it is.
    ("pull_requests", "read"),
];

/// The events the App subscribes to.
pub const EVENTS: &[&str] = &["pull_request"];
