use std::sync::Arc;

use auth::models::MinecraftAccessToken;
use bridge::{account::Account, message::MessageToFrontend};
use indexmap::IndexMap;
use schema::{minecraft_profile::MinecraftProfileResponse, unique_bytes::UniqueBytes};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub struct MinecraftLoginInfo {
    pub uuid: Uuid,
    pub username: Arc<str>,
    pub access_token: Option<MinecraftAccessToken>,
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct BackendAccountInfo {
    pub accounts: IndexMap<Uuid, BackendAccount>,
    pub selected_account: Option<Uuid>,
}

impl BackendAccountInfo {
    /// Offline accounts are only available to people who own Minecraft, so at least one
    /// Microsoft account has to have signed in with a Minecraft profile.
    pub fn owns_minecraft(&self) -> bool {
        self.accounts.values().any(BackendAccount::is_verified)
    }

    /// Returns false if the offline account isn't allowed or would replace a Microsoft account.
    pub fn add_offline_account(&mut self, uuid: Uuid, username: Arc<str>) -> bool {
        if !self.owns_minecraft() || self.accounts.get(&uuid).is_some_and(|account| !account.offline) {
            return false;
        }
        self.accounts.insert(uuid, BackendAccount { username, offline: true, verified: false, head: None });
        self.selected_account = Some(uuid);
        true
    }

    pub fn create_update_message(&self) -> MessageToFrontend {
        let mut accounts = Vec::with_capacity(self.accounts.len());
        for uuid in self.accounts.keys().copied() {
            let Some(account) = self.accounts.get(&uuid) else {
                continue;
            };
            accounts.push(Account {
                uuid,
                username: account.username.clone(),
                offline: account.offline,
                head: account.head.clone(),
            });
        }
        MessageToFrontend::AccountsUpdated {
            accounts: accounts.into(),
            selected_account: self.selected_account,
            owns_minecraft: self.owns_minecraft(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BackendAccount {
    pub username: Arc<str>,
    #[serde(default)]
    pub offline: bool,
    /// Set once Minecraft services returned a profile for this account, which needs an owned copy.
    #[serde(default)]
    pub verified: bool,
    pub head: Option<UniqueBytes>,
}

impl BackendAccount {
    pub fn new_from_profile(profile: &MinecraftProfileResponse) -> Self {
        Self {
            username: profile.name.clone(),
            offline: false,
            verified: true,
            head: None,
        }
    }

    /// Accounts saved before `verified` existed only have a head if their profile was fetched.
    pub fn is_verified(&self) -> bool {
        !self.offline && (self.verified || self.head.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(json: &str) -> BackendAccountInfo {
        serde_json::from_str(json).unwrap()
    }

    fn with_account(fields: &str) -> BackendAccountInfo {
        info(&format!(r#"{{"accounts":{{"{}":{{"username":"Alex",{fields}}}}},"selected_account":null}}"#, Uuid::from_u128(1)))
    }

    #[test]
    fn offline_account_needs_a_verified_microsoft_account() {
        let mut empty = BackendAccountInfo::default();
        assert!(!empty.add_offline_account(Uuid::from_u128(2), "Steve".into()));
        assert!(empty.accounts.is_empty() && empty.selected_account.is_none());

        // Imported from another launcher, but never signed in here
        assert!(!with_account(r#""offline":false,"head":null"#).add_offline_account(Uuid::from_u128(2), "Steve".into()));
        // Another offline account proves nothing
        assert!(!with_account(r#""offline":true,"head":null"#).owns_minecraft());

        let mut verified = with_account(r#""offline":false,"verified":true,"head":null"#);
        assert!(verified.add_offline_account(Uuid::from_u128(2), "Steve".into()));
        assert_eq!(verified.selected_account, Some(Uuid::from_u128(2)));

        // Removing the Microsoft account locks the remaining offline account again
        verified.accounts.shift_remove(&Uuid::from_u128(1));
        assert!(!verified.owns_minecraft());
    }

    #[test]
    fn offline_account_cannot_replace_a_microsoft_account() {
        let mut verified = with_account(r#""offline":false,"verified":true,"head":null"#);
        assert!(!verified.add_offline_account(Uuid::from_u128(1), "Steve".into()));
        assert!(verified.owns_minecraft());
    }

    #[test]
    fn accounts_from_older_versions_stay_verified() {
        let mut account = with_account(r#""offline":false,"head":null"#);
        assert!(!account.owns_minecraft());
        account.accounts[0].head = Some(UniqueBytes::from(vec![1u8]));
        assert!(account.owns_minecraft());
    }
}
