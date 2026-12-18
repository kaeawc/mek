//! Where accounts and their sessions are kept: [`MemStore`], or Postgres with feature `postgres`
//! ([`PgStore`], migration `000014_accounts`). [`conformance`] is the contract both keep.
#![deny(clippy::arithmetic_side_effects)]

use crate::address::Email;
use crate::password::Hash;
use crate::token::Digest;
use mek_core::cache::BoxFut;
use mek_core::clock::lock;
use std::collections::HashMap;
use std::sync::Mutex;

#[cfg(feature = "postgres")]
mod pg;
#[cfg(feature = "postgres")]
pub use pg::PgStore;

/// A person's account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub email: Email,
    pub password: Hash,
    pub created_ms: u64,
    /// When the address was shown to receive mail. `None` until then.
    pub verified_ms: Option<u64>,
}

/// A signed-in browser or device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The token's digest; never the token.
    pub digest: Digest,
    pub account: String,
    pub created_ms: u64,
    /// When it was last used, to the minute (docs/accounts.md).
    pub seen_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// Another account has the address.
    #[error("the address has an account")]
    Taken,
    #[error("accounts store: {0}")]
    Store(String),
}

/// Where accounts and sessions are kept. A session goes with its account.
pub trait Store: Send + Sync {
    /// Keeps a new account; [`StoreError::Taken`] if its address has one.
    fn create<'a>(&'a self, account: &'a Account) -> BoxFut<'a, Result<(), StoreError>>;

    fn by_email<'a>(&'a self, email: &'a Email) -> BoxFut<'a, Result<Option<Account>, StoreError>>;

    fn by_id<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<Account>, StoreError>>;

    /// Replaces an account's password hash (a new password, or a stronger hash of the same).
    fn set_password<'a>(&'a self, id: &'a str, hash: &'a Hash) -> BoxFut<'a, Result<(), StoreError>>;

    fn start<'a>(&'a self, session: &'a Session) -> BoxFut<'a, Result<(), StoreError>>;

    fn session<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<Option<Session>, StoreError>>;

    /// Notes that a session was used at `at_ms`.
    fn seen<'a>(&'a self, digest: &'a Digest, at_ms: u64) -> BoxFut<'a, Result<(), StoreError>>;

    /// Ends one session. Ending one that isn't there is no error.
    fn end<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<(), StoreError>>;

    /// Ends every session of an account but `keep`, as after a new password. Answers how many ended.
    fn end_all<'a>(&'a self, account: &'a str, keep: Option<&'a Digest>) -> BoxFut<'a, Result<u64, StoreError>>;
}

/// Accounts in memory, for tests and a server without a database: lost on a restart.
#[derive(Default)]
pub struct MemStore {
    inner: Mutex<Mem>,
}

#[derive(Default)]
struct Mem {
    accounts: HashMap<String, Account>,
    sessions: HashMap<Digest, Session>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Store for MemStore {
    fn create<'a>(&'a self, account: &'a Account) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let mut m = lock(&self.inner);
            if m.accounts.values().any(|a| a.email == account.email) || m.accounts.contains_key(&account.id) {
                return Err(StoreError::Taken);
            }
            m.accounts.insert(account.id.clone(), account.clone());
            Ok(())
        })
    }

    fn by_email<'a>(&'a self, email: &'a Email) -> BoxFut<'a, Result<Option<Account>, StoreError>> {
        Box::pin(async move { Ok(lock(&self.inner).accounts.values().find(|a| &a.email == email).cloned()) })
    }

    fn by_id<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<Account>, StoreError>> {
        Box::pin(async move { Ok(lock(&self.inner).accounts.get(id).cloned()) })
    }

    fn set_password<'a>(&'a self, id: &'a str, hash: &'a Hash) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            if let Some(a) = lock(&self.inner).accounts.get_mut(id) {
                a.password = hash.clone();
            }
            Ok(())
        })
    }

    fn start<'a>(&'a self, session: &'a Session) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let mut m = lock(&self.inner);
            if !m.accounts.contains_key(&session.account) {
                return Err(StoreError::Store(format!("no account {}", session.account)));
            }
            m.sessions.insert(session.digest.clone(), session.clone());
            Ok(())
        })
    }

    fn session<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<Option<Session>, StoreError>> {
        Box::pin(async move { Ok(lock(&self.inner).sessions.get(digest).cloned()) })
    }

    fn seen<'a>(&'a self, digest: &'a Digest, at_ms: u64) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            if let Some(s) = lock(&self.inner).sessions.get_mut(digest) {
                s.seen_ms = s.seen_ms.max(at_ms);
            }
            Ok(())
        })
    }

    fn end<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            lock(&self.inner).sessions.remove(digest);
            Ok(())
        })
    }

    fn end_all<'a>(&'a self, account: &'a str, keep: Option<&'a Digest>) -> BoxFut<'a, Result<u64, StoreError>> {
        Box::pin(async move {
            let mut m = lock(&self.inner);
            let before = m.sessions.len();
            m.sessions.retain(|d, s| s.account != account || Some(d) == keep);
            Ok(u64::try_from(before.saturating_sub(m.sessions.len())).unwrap_or(u64::MAX))
        })
    }
}

/// The store's contract, for the memory store here and Postgres in the e2e tests.
#[cfg(any(test, feature = "conformance"))]
pub mod conformance {
    use super::{Account, Session, Store, StoreError};
    use crate::address::Email;
    use crate::password::Hash;
    use crate::token::Digest;

    const HASH: &str = "$argon2id$v=19$m=64,t=1,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";
    const OTHER: &str = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$CTFhFdXPJO1aFaMaO6Mm5c8y7cJHAph8ArZWb2GRPPc";

    fn account(id: &str, email: &str) -> Account {
        Account {
            id: id.into(),
            email: Email::parse(email).expect("an address"),
            password: Hash::parse(HASH).expect("a hash"),
            created_ms: 1_000,
            verified_ms: None,
        }
    }

    /// `digest` is one letter, made 64 long as a real one is.
    fn session(digest: &str, account: &str) -> Session {
        Session { digest: Digest::stored(digest.repeat(64)), account: account.into(), created_ms: 2_000, seen_ms: 2_000 }
    }

    pub async fn run(store: &dyn Store) {
        an_address_has_one_account(store).await;
        a_password_is_replaced(store).await;
        sessions_start_are_seen_and_end(store).await;
    }

    /// An account is found by its address and its id; a second one with the same address is refused.
    pub async fn an_address_has_one_account(store: &dyn Store) {
        let ada = account("c1a1", "ada@example.com");
        store.create(&ada).await.expect("create");
        assert_eq!(store.by_email(&ada.email).await.expect("by email"), Some(ada.clone()));
        assert_eq!(store.by_id("c1a1").await.expect("by id"), Some(ada.clone()));
        assert_eq!(store.create(&account("c1a2", "ada@example.com")).await, Err(StoreError::Taken));
        assert!(store.by_id("c1a2").await.expect("by id").is_none());
        assert!(store.by_email(&Email::parse("bob@example.com").expect("an address")).await.expect("by email").is_none());
        let mut verified = account("c1a3", "grace@example.com");
        verified.verified_ms = Some(5_000);
        store.create(&verified).await.expect("create");
        assert_eq!(store.by_id("c1a3").await.expect("by id"), Some(verified));
    }

    pub async fn a_password_is_replaced(store: &dyn Store) {
        store.create(&account("c2a1", "alan@example.com")).await.expect("create");
        let other = Hash::parse(OTHER).expect("a hash");
        store.set_password("c2a1", &other).await.expect("set");
        assert_eq!(store.by_id("c2a1").await.expect("by id").map(|a| a.password), Some(other));
    }

    /// A session is found by its digest, notes when it was used, ends alone or with all its account's
    /// but one, and never touches another account's.
    pub async fn sessions_start_are_seen_and_end(store: &dyn Store) {
        store.create(&account("c3a1", "edsger@example.com")).await.expect("create");
        store.create(&account("c3a2", "barbara@example.com")).await.expect("create");
        let (a, b, c, other) = (session("a", "c3a1"), session("b", "c3a1"), session("c", "c3a1"), session("d", "c3a2"));
        for s in [&a, &b, &c, &other] {
            store.start(s).await.expect("start");
        }
        assert_eq!(store.session(&a.digest).await.expect("session"), Some(a.clone()));
        store.seen(&a.digest, 9_000).await.expect("seen");
        assert_eq!(store.session(&a.digest).await.expect("session").map(|s| s.seen_ms), Some(9_000));
        store.end(&b.digest).await.expect("end");
        store.end(&b.digest).await.expect("ending twice is no error");
        assert!(store.session(&b.digest).await.expect("session").is_none());
        assert_eq!(store.end_all("c3a1", Some(&a.digest)).await.expect("end all"), 1, "c ended, a kept");
        assert!(store.session(&a.digest).await.expect("session").is_some());
        assert!(store.session(&c.digest).await.expect("session").is_none());
        assert!(store.session(&other.digest).await.expect("session").is_some(), "another account's stays");
        assert_eq!(store.end_all("c3a1", None).await.expect("end all"), 1);
        assert!(store.session(&a.digest).await.expect("session").is_none());
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn the_memory_store_keeps_its_contract() {
        super::conformance::run(&super::MemStore::new()).await;
    }
}
