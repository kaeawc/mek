//! Whether a change trusts answers from the owner's own machine: the `trust` setting (mek-settings,
//! docs/settings.md), read for each pull request run (mek#46).

use mek_core::cache::BoxFut;
use mek_settings::store::{Scope, Store};
use mek_settings::{Change, Layer, Settings};
use std::sync::Arc;

/// Reads the `trust` setting.
pub trait Trust: Send + Sync {
    /// Whether answers from the owner's machine count for a change of `repository` (`owner/name`). The CR's
    /// own trailer is not read yet: the stored layers and the server's default decide.
    fn local<'a>(&'a self, repository: &'a str) -> BoxFut<'a, Result<bool, String>>;
}

/// [`Trust`] from the settings store, over mek's built-in defaults.
pub struct SettingsTrust {
    store: Arc<dyn Store>,
    server: Layer,
}

impl SettingsTrust {
    pub fn new(store: Arc<dyn Store>) -> Self {
        SettingsTrust { store, server: Settings::builtin_server() }
    }
}

impl Trust for SettingsTrust {
    fn local<'a>(&'a self, repository: &'a str) -> BoxFut<'a, Result<bool, String>> {
        Box::pin(async move {
            let scope = Scope::parse(repository).map_err(|e| e.to_string())?;
            let stored = self.store.stored(&scope).await.map_err(|e| e.to_string())?;
            let settings = Settings::read(self.server.clone(), stored, Change { message: "", fork: false }).map_err(|e| e.to_string())?;
            Ok(settings.trust_local().0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mek_settings::Key;
    use mek_settings::store::{Actor, MemStore, Write};

    async fn set(store: &MemStore, scope: Scope, value: &str) {
        let write = Write::set(scope, Key::Trust, value, Actor::new("owner").expect("an actor"), 1).expect("a write");
        store.write(&write).await.expect("stored");
    }

    #[tokio::test]
    async fn trust_is_remote_until_a_repository_or_its_owner_says_local() {
        let store = Arc::new(MemStore::new());
        let trust = SettingsTrust::new(store.clone());
        assert_eq!(trust.local("acme/widgets").await, Ok(false), "the server's default");
        set(&store, Scope::tenant("acme").expect("a tenant"), "local").await;
        assert_eq!(trust.local("Acme/Widgets").await, Ok(true), "the tenant's, in any case");
        set(&store, Scope::repository("acme", "widgets").expect("a repository"), "remote").await;
        assert_eq!(trust.local("acme/widgets").await, Ok(false), "the repository's wins");
        assert!(trust.local("not a repository/").await.is_err());
    }
}
