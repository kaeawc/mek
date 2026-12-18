//! Postgres [`Store`], over `mek-db`'s pool (migration `000014_accounts`). The address's uniqueness is
//! the table's: two sign-ups racing for one address make one account.

use super::{Account, Session, Store, StoreError};
use crate::address::Email;
use crate::password::Hash;
use crate::token::Digest;
use mek_core::cache::BoxFut;
use mek_db::pg::Pool;
use mek_db::pg::tokio_postgres::Row;

pub struct PgStore {
    pool: Pool,
}

fn store(e: impl std::fmt::Display) -> StoreError {
    StoreError::Store(e.to_string())
}

fn ms(v: u64) -> Result<i64, StoreError> {
    i64::try_from(v).map_err(store)
}

fn back(v: i64) -> Result<u64, StoreError> {
    u64::try_from(v).map_err(store)
}

impl PgStore {
    pub fn new(pool: Pool) -> Self {
        PgStore { pool }
    }
}

const ACCOUNT: &str = "SELECT id, email, password, created_ms, verified_ms FROM mek_account";

fn account(row: &Row) -> Result<Account, StoreError> {
    let email: String = row.get("email");
    let password: String = row.get("password");
    Ok(Account {
        id: row.get("id"),
        email: Email::parse(&email).map_err(|_| store("a kept address doesn't read"))?,
        password: Hash::parse(&password).map_err(|_| store("a kept password hash doesn't read"))?,
        created_ms: back(row.get("created_ms"))?,
        verified_ms: row.get::<_, Option<i64>>("verified_ms").map(back).transpose()?,
    })
}

fn session(row: &Row) -> Result<Session, StoreError> {
    Ok(Session {
        digest: Digest::stored(row.get("digest")),
        account: row.get("account"),
        created_ms: back(row.get("created_ms"))?,
        seen_ms: back(row.get("seen_ms"))?,
    })
}

impl Store for PgStore {
    fn create<'a>(&'a self, a: &'a Account) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let verified = a.verified_ms.map(ms).transpose()?;
            let client = self.pool.get().await.map_err(store)?;
            let made = client
                .execute(
                    "INSERT INTO mek_account (id, email, password, created_ms, verified_ms) VALUES ($1, $2, $3, $4, $5) \
                     ON CONFLICT DO NOTHING",
                    &[&a.id, &a.email.as_str(), &a.password.as_str(), &ms(a.created_ms)?, &verified],
                )
                .await
                .map_err(store)?;
            if made == 0 { Err(StoreError::Taken) } else { Ok(()) }
        })
    }

    fn by_email<'a>(&'a self, email: &'a Email) -> BoxFut<'a, Result<Option<Account>, StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            let row = client.query_opt(&format!("{ACCOUNT} WHERE email = $1"), &[&email.as_str()]).await.map_err(store)?;
            row.as_ref().map(account).transpose()
        })
    }

    fn by_id<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<Account>, StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            let row = client.query_opt(&format!("{ACCOUNT} WHERE id = $1"), &[&id]).await.map_err(store)?;
            row.as_ref().map(account).transpose()
        })
    }

    fn set_password<'a>(&'a self, id: &'a str, hash: &'a Hash) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            client.execute("UPDATE mek_account SET password = $2 WHERE id = $1", &[&id, &hash.as_str()]).await.map_err(store)?;
            Ok(())
        })
    }

    fn start<'a>(&'a self, s: &'a Session) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            client
                .execute(
                    "INSERT INTO mek_account_session (digest, account, created_ms, seen_ms) VALUES ($1, $2, $3, $4)",
                    &[&s.digest.as_str(), &s.account, &ms(s.created_ms)?, &ms(s.seen_ms)?],
                )
                .await
                .map_err(store)?;
            Ok(())
        })
    }

    fn session<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<Option<Session>, StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            let row = client
                .query_opt("SELECT digest, account, created_ms, seen_ms FROM mek_account_session WHERE digest = $1", &[&digest.as_str()])
                .await
                .map_err(store)?;
            row.as_ref().map(session).transpose()
        })
    }

    fn seen<'a>(&'a self, digest: &'a Digest, at_ms: u64) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            client
                .execute(
                    "UPDATE mek_account_session SET seen_ms = GREATEST(seen_ms, $2) WHERE digest = $1",
                    &[&digest.as_str(), &ms(at_ms)?],
                )
                .await
                .map_err(store)?;
            Ok(())
        })
    }

    fn end<'a>(&'a self, digest: &'a Digest) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            client.execute("DELETE FROM mek_account_session WHERE digest = $1", &[&digest.as_str()]).await.map_err(store)?;
            Ok(())
        })
    }

    fn end_all<'a>(&'a self, account: &'a str, keep: Option<&'a Digest>) -> BoxFut<'a, Result<u64, StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            let keep = keep.map(Digest::as_str);
            client
                .execute("DELETE FROM mek_account_session WHERE account = $1 AND ($2::text IS NULL OR digest <> $2)", &[&account, &keep])
                .await
                .map_err(store)
        })
    }
}
