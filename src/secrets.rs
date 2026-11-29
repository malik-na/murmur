//! Credentials (cloud API keys, the ChatGPT sign-in) in `<data dir>/credentials.json`, readable
//! only by the user (mode 0600). Values are never logged.
//!
//! Not the Keychain: Murmur is self-signed, and without an Apple-issued Team ID macOS keys each
//! Keychain item's partition list to the exact binary hash, so every rebuild asked for the login
//! password. Values still in the Keychain from older builds move here on first read.

use anyhow::{Context, Result};
use security_framework::passwords::{delete_generic_password, get_generic_password};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Keychain service older builds stored credentials under.
const LEGACY_SERVICE: &str = "dev.naeem.murmur";

struct Store {
    path: PathBuf,
    values: BTreeMap<String, String>,
    /// Accounts already looked up in the Keychain this process, so a miss isn't retried.
    legacy_checked: HashSet<String>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = STORE.lock().unwrap();
    let store = guard.get_or_insert_with(|| Store::open(crate::types::data_dir().join("credentials.json")));
    f(store)
}

impl Store {
    fn open(path: PathBuf) -> Store {
        let values = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("credentials file unreadable ({e}); starting empty");
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Store { path, values, legacy_checked: HashSet::new() }
    }

    fn get(&mut self, account: &str, legacy: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        if let Some(v) = self.values.get(account) {
            return Some(v.clone());
        }
        if !self.legacy_checked.insert(account.to_string()) {
            return None;
        }
        let v = legacy(account)?;
        self.values.insert(account.to_string(), v.clone());
        match self.save() {
            Ok(()) => log::info!("moved {account} from the Keychain to the credentials file"),
            Err(e) => log::warn!("could not save migrated {account}: {e:#}"),
        }
        Some(v)
    }

    fn set(&mut self, account: &str, value: &str) -> Result<()> {
        self.values.insert(account.to_string(), value.to_string());
        self.save()
    }

    fn delete(&mut self, account: &str) -> Result<()> {
        self.legacy_checked.insert(account.to_string());
        if self.values.remove(account).is_some() {
            self.save()?;
        }
        Ok(())
    }

    /// Writes a 0600 temp file next to the target and renames it over, so a crash never leaves a
    /// half-written or world-readable file.
    fn save(&self) -> Result<()> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = self.path.with_extension("json.tmp");
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(&serde_json::to_vec_pretty(&self.values)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &self.path).context("saving credentials")
    }
}

pub fn get(account: &str) -> Option<String> {
    let mut migrated = false;
    let v = with_store(|s| {
        s.get(account, |a| {
            let bytes = get_generic_password(LEGACY_SERVICE, a).ok()?;
            migrated = true;
            String::from_utf8(bytes).ok().filter(|v| !v.trim().is_empty())
        })
    });
    if migrated {
        let _ = delete_generic_password(LEGACY_SERVICE, account);
    }
    v
}

pub fn set(account: &str, value: &str) -> Result<()> {
    with_store(|s| s.set(account, value)).context("could not save credentials")
}

/// Removes `account`; a missing entry is not an error.
pub fn delete(account: &str) -> Result<()> {
    // Also drop any copy an older build left in the Keychain, so it can't be migrated back.
    let _ = delete_generic_password(LEGACY_SERVICE, account);
    with_store(|s| s.delete(account)).context("could not remove credentials")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("murmur-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::open(dir.join("credentials.json"))
    }

    #[test]
    fn round_trip_and_private_permissions() {
        let mut s = temp_store("rt");
        s.set("a", "one").unwrap();
        let mode = std::fs::metadata(&s.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let mut reopened = Store::open(s.path.clone());
        assert_eq!(reopened.get("a", |_| None).as_deref(), Some("one"));
        reopened.values.remove("a");
        assert_eq!(reopened.get("a", |_| None), None);
    }

    #[test]
    fn legacy_value_migrates_once() {
        let mut s = temp_store("mig");
        let mut calls = 0;
        assert_eq!(s.get("k", |_| { calls += 1; Some("old".into()) }).as_deref(), Some("old"));
        assert_eq!(Store::open(s.path.clone()).values.get("k").map(String::as_str), Some("old"));
        assert_eq!(s.get("k", |_| { calls += 1; None }).as_deref(), Some("old"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn legacy_miss_is_not_retried() {
        let mut s = temp_store("miss");
        let mut calls = 0;
        assert_eq!(s.get("k", |_| { calls += 1; None }), None);
        assert_eq!(s.get("k", |_| { calls += 1; None }), None);
        assert_eq!(calls, 1);
    }
}
