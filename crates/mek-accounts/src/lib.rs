//! People's accounts on mek (owner, 2026-12-18; docs/accounts.md): sign-up and sign-in with an email
//! address and a password, as GitHub and Cloudflare offer, beside sign-in with GitHub.
//!
//! - [`password`]: the rule a new password meets, and Argon2id hashes in the PHC string format.
//! - [`address`]: an email address, checked and folded to the form accounts are found by.
//! - [`token`]: a session's secret, and the digest that is all a store keeps of it.
//! - [`limit`]: token buckets per key (a network, an address), bounded in memory.
//! - [`store`]: where accounts and sessions are kept: in memory, or Postgres (feature `postgres`).
//! - [`service`]: sign-up, sign-in, the signed-in account and sign-out, over a store and a clock.
//!
//! Nothing here sends mail yet: an account starts unverified, and `mek serve` serves these only with
//! `MEK_ACCOUNTS=on` until verification by email exists (docs/accounts.md, step 2).

pub mod address;
pub mod limit;
pub mod password;
pub mod recovery;
pub mod seal;
pub mod service;
pub mod store;
pub mod token;
pub mod totp;
pub mod two_factor;

pub use address::Email;
pub use service::{Accounts, Policy, Refused, SignIn, SignedIn};
pub use store::{Account, MemStore, Session, Store, StoreError};
pub use token::Token;
