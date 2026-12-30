//! Secret storage for provider API keys and the database passphrase
//! (MISSION-063, hardened MISSION-098/112/168).
//!
//! `SecretStore` is the port; the production implementation is
//! `FileSecretStore`, which persists a JSON map inside the app's data directory
//! (`api_keys.json`). On Windows every value is sealed with DPAPI, so the file
//! is useless to another Windows account or on another PC. On macOS/Linux a
//! value is kept in the OS secret service (Keychain via `security`, Secret
//! Service via `secret-tool`) when one is reachable and the file only holds an
//! `osvault:` marker; when no OS service is available the value falls back to
//! plaintext in the owner-only file. Writes are atomic (temp + rename) and a
//! file that could not be read is never overwritten. `InMemoryKeyring` backs
//! tests.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// The port for reading/writing provider API keys.
pub trait SecretStore: Send + Sync {
    /// The stored secret for `user`, `None` only when genuinely absent.
    /// Transport/OS errors are surfaced so they are never mistaken for
    /// "no key saved" (that mistake made saved keys vanish on load).
    fn get(&self, user: &str) -> Result<Option<String>, String>;
    /// Persist (or overwrite) `secret` for `user`.
    fn set(&self, user: &str, secret: &str) -> Result<(), String>;
    /// Remove the entry for `user`; deleting a missing entry is a no-op.
    fn delete(&self, user: &str) -> Result<(), String>;
}

/// Marks a value sealed for the current Windows account; anything else in the
/// file is either plaintext (older version or a platform without an OS
/// service) or a `VAULTED` marker.
const SEALED: &str = "dpapi:";
/// Marks a value living in the OS secret service (macOS Keychain / Linux
/// Secret Service); the file holds only this marker, never the secret.
const VAULTED: &str = "osvault:";

fn account_for(path: &std::path::Path, user: &str) -> String {
    // The on-disk path scopes OS-vault entries to this installation, so two
    // separate stores (e.g. tests) never read each other's entries.
    format!("{}:{user}", path.display())
}

/// macOS Keychain (`security`) and Linux Secret Service (`secret-tool`).
/// `cfg!` chooses the command at runtime so the module compiles (and is
/// type-checked) on every host; it is only called on non-Windows platforms.
#[cfg_attr(windows, allow(dead_code))]
mod vault {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const SERVICE: &str = "com.mylore.app.secrets";

    pub fn store(account: &str, secret: &str) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            let status = Command::new("security")
                .args([
                    "add-generic-password",
                    "-U",
                    "-s",
                    SERVICE,
                    "-a",
                    account,
                    "-w",
                    secret,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("macOS Keychain unavailable: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("macOS Keychain rejected the item ({status})"))
            }
        } else {
            let mut child = Command::new("secret-tool")
                .args([
                    "store",
                    "--label",
                    "MyLore secret",
                    "service",
                    SERVICE,
                    "account",
                    account,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Linux Secret Service unavailable: {e}"))?;
            child
                .stdin
                .take()
                .ok_or_else(|| "secret-tool stdin closed".to_string())?
                .write_all(secret.as_bytes())
                .map_err(|e| e.to_string())?;
            let status = child.wait().map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("Linux Secret Service rejected the item ({status})"))
            }
        }
    }

    pub fn lookup(account: &str) -> Result<String, String> {
        let output = if cfg!(target_os = "macos") {
            Command::new("security")
                .args(["find-generic-password", "-s", SERVICE, "-a", account, "-w"])
                .output()
                .map_err(|e| format!("macOS Keychain unavailable: {e}"))?
        } else {
            Command::new("secret-tool")
                .args(["lookup", "service", SERVICE, "account", account])
                .output()
                .map_err(|e| format!("Linux Secret Service unavailable: {e}"))?
        };
        if !output.status.success() {
            return Err("the saved secret is not in the OS keychain".to_string());
        }
        let text = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
        Ok(text.trim_end_matches(['\r', '\n']).to_string())
    }

    pub fn clear(account: &str) {
        if cfg!(target_os = "macos") {
            let _ = Command::new("security")
                .args(["delete-generic-password", "-s", SERVICE, "-a", account])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        } else {
            let _ = Command::new("secret-tool")
                .args(["clear", "service", SERVICE, "account", account])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[cfg(windows)]
mod seal {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn call(input: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        let source = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input.len()).map_err(|e| e.to_string())?,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let none = std::ptr::null();
        // SAFETY: both blobs outlive the call, and `out` is only read (then
        // freed) after the API reported that it filled it.
        unsafe {
            let ok = if protect {
                CryptProtectData(
                    &source,
                    std::ptr::null(),
                    none,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &source,
                    std::ptr::null_mut(),
                    none,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            Ok(bytes)
        }
    }

    fn protect(secret: &str) -> Result<String, String> {
        Ok(STANDARD.encode(call(secret.as_bytes(), true)?))
    }

    fn reveal(sealed: &str) -> Result<String, String> {
        let bytes = STANDARD.decode(sealed).map_err(|e| e.to_string())?;
        String::from_utf8(call(&bytes, false)?).map_err(|e| e.to_string())
    }

    /// Seal `secret` for the current Windows account (DPAPI).
    pub fn seal_value(_account: &str, secret: &str) -> Result<String, String> {
        Ok(format!("{}{}", super::SEALED, protect(secret)?))
    }

    /// Open a stored value: DPAPI-sealed or legacy plaintext.
    pub fn open_value(_account: &str, stored: &str) -> Result<String, String> {
        match stored.strip_prefix(super::SEALED) {
            Some(sealed) => reveal(sealed),
            None => Ok(stored.to_string()),
        }
    }

    pub fn forget(_account: &str, _stored: &str) {}
}

#[cfg(not(windows))]
mod seal {
    use super::{vault, SEALED, VAULTED};

    /// Store in the OS secret service when reachable; otherwise fall back to
    /// plaintext in the file so the app keeps working without a service.
    pub fn seal_value(account: &str, secret: &str) -> Result<String, String> {
        match vault::store(account, secret) {
            Ok(()) => Ok(VAULTED.to_string()),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "OS secret service unavailable; saving the key in the file only"
                );
                Ok(secret.to_string())
            }
        }
    }

    pub fn open_value(account: &str, stored: &str) -> Result<String, String> {
        if stored == VAULTED {
            vault::lookup(account)
        } else if stored.starts_with(SEALED) {
            Err("this key was saved on a Windows PC; enter it again".to_string())
        } else {
            Ok(stored.to_string())
        }
    }

    pub fn forget(account: &str, stored: &str) {
        if stored == VAULTED {
            vault::clear(account);
        }
    }
}

/// Production store backed by a JSON file inside the app's data directory.
pub struct FileSecretStore {
    /// Values exactly as stored on disk (sealed on Windows).
    inner: Mutex<HashMap<String, String>>,
    path: PathBuf,
    /// Set when the existing file could not be read: writing would replace
    /// keys we never saw, so writes are refused instead.
    unreadable: Option<String>,
}

impl FileSecretStore {
    pub fn load(path: PathBuf) -> Self {
        let mut unreadable = None;
        let mut inner: HashMap<String, String> = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|error| {
                // Damaged file: keep it for a manual rescue and start empty.
                let aside = path.with_extension("corrupt.json");
                tracing::error!(%error, kept = %aside.display(), "saved keys file is damaged");
                if let Err(error) = std::fs::rename(&path, &aside) {
                    unreadable = Some(error.to_string());
                }
                HashMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(error) => {
                tracing::error!(%error, "saved keys file cannot be read");
                unreadable = Some(error.to_string());
                HashMap::new()
            }
        };

        // Protect what an older version left in plaintext (DPAPI on Windows;
        // OS secret service on macOS/Linux when reachable — otherwise the value
        // stays in the file as the fallback).
        let mut migrated = false;
        for (user, value) in inner.iter_mut() {
            if value.starts_with(SEALED) || value.starts_with(VAULTED) {
                continue;
            }
            let account = account_for(&path, user);
            match seal::seal_value(&account, value.as_str()) {
                Ok(stored) => {
                    if stored != *value {
                        *value = stored;
                        migrated = true;
                    }
                }
                Err(error) => tracing::warn!(%error, "could not protect a saved key"),
            }
        }
        let store = Self {
            inner: Mutex::new(inner.clone()),
            path,
            unreadable,
        };
        if migrated {
            if let Err(error) = store.flush(&inner) {
                tracing::warn!(%error, "could not rewrite the saved keys file");
            }
        }
        store
    }

    fn ensure_writable(&self) -> Result<(), String> {
        match &self.unreadable {
            Some(reason) => Err(format!("the saved keys file cannot be read: {reason}")),
            None => Ok(()),
        }
    }

    fn flush(&self, map: &HashMap<String, String>) -> Result<(), String> {
        self.ensure_writable()?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        // Write beside, then swap: a crash mid-write must not lose every key.
        let partial = self.path.with_extension("json.partial");
        std::fs::write(&partial, json).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        std::fs::rename(&partial, &self.path).map_err(|e| e.to_string())
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, user: &str) -> Result<Option<String>, String> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        match inner.get(user) {
            None => Ok(None),
            Some(value) => {
                let account = account_for(&self.path, user);
                seal::open_value(&account, value).map(Some)
            }
        }
    }

    fn set(&self, user: &str, secret: &str) -> Result<(), String> {
        self.ensure_writable()?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        let account = account_for(&self.path, user);
        let stored = seal::seal_value(&account, secret)?;
        inner.insert(user.into(), stored);
        self.flush(&inner)
    }

    fn delete(&self, user: &str) -> Result<(), String> {
        self.ensure_writable()?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "secret store lock poisoned".to_string())?;
        if let Some(old) = inner.remove(user) {
            let account = account_for(&self.path, user);
            seal::forget(&account, &old);
        }
        self.flush(&inner)
    }
}

/// Test store that keeps secrets in memory. Prevents unit tests from touching
/// (or being blocked by) any real storage.
#[cfg(test)]
pub struct InMemoryKeyring {
    inner: Mutex<HashMap<String, String>>,
}

#[cfg(test)]
impl InMemoryKeyring {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }
}

#[cfg(test)]
impl SecretStore for InMemoryKeyring {
    fn get(&self, user: &str) -> Result<Option<String>, String> {
        Ok(self.inner.lock().unwrap().get(user).cloned())
    }

    fn set(&self, user: &str, secret: &str) -> Result<(), String> {
        self.inner
            .lock()
            .unwrap()
            .insert(user.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, user: &str) -> Result<(), String> {
        self.inner.lock().unwrap().remove(user);
        Ok(())
    }
}
#[cfg(test)]
impl Default for InMemoryKeyring {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp_store_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mylore-keyring-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn twin_instances_lose_writes_to_the_other_twin() {
        // MISSION-139 regression: two independent FileSecretStore instances
        // over the same file each hold a stale in-memory map, so a write
        // through one clobbers a write through the other on flush. This test
        // documents the failure the Arc-sharing fix eliminates in production.
        let path = temp_store_file("twins.json");
        let _ = std::fs::remove_file(&path);

        let twin_a = FileSecretStore::load(path.clone());
        let twin_b = FileSecretStore::load(path.clone());
        twin_a.set("tmdb", "key-a").unwrap();
        twin_b.set("db.encryption", "pass-b").unwrap();

        // Both maps were loaded empty; each flushed only its own entry, so the
        // file ends with exactly one of the two keys — a silent secret loss.
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            !(on_disk.contains("tmdb") && on_disk.contains("db.encryption")),
            "two twins must not both survive (documents the lost-write bug)"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn shared_arc_persists_both_writers() {
        // The production shape (MISSION-139): one Arc<dyn SecretStore> shared
        // by the settings service and the db-security commands. A write through
        // either consumer is visible to — and persisted by — the same map.
        let path = temp_store_file("shared.json");
        let _ = std::fs::remove_file(&path);

        let shared: Arc<dyn SecretStore> = Arc::new(FileSecretStore::load(path.clone()));
        let settings_consumer = shared.clone();
        let security_consumer = shared.clone();

        settings_consumer.set("tmdb", "key-a").unwrap();
        security_consumer.set("db.encryption", "pass-b").unwrap();

        assert_eq!(shared.get("tmdb").unwrap().as_deref(), Some("key-a"));
        assert_eq!(
            shared.get("db.encryption").unwrap().as_deref(),
            Some("pass-b")
        );
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(on_disk.contains("tmdb") && on_disk.contains("db.encryption"));

        std::fs::remove_file(&path).ok();
    }

    /// MISSION-165: concurrent writers through one shared store must not lose
    /// keys to a read-modify-write race — every `set` locks, inserts and flushes
    /// under the same guard, so last-writer-wins at the map level still keeps
    /// every distinct key.
    #[test]
    fn concurrent_writers_keep_every_key() {
        let path = temp_store_file("concurrent.json");
        let _ = std::fs::remove_file(&path);
        let store: Arc<dyn SecretStore> = Arc::new(FileSecretStore::load(path.clone()));

        let mut writers = Vec::new();
        for index in 0..16 {
            let store = store.clone();
            writers.push(std::thread::spawn(move || {
                store
                    .set(&format!("provider-{index}"), &format!("key-{index}"))
                    .expect("write");
            }));
        }
        for writer in writers {
            writer.join().expect("writer thread");
        }

        let on_disk = std::fs::read_to_string(&path).expect("read store");
        for index in 0..16 {
            assert!(
                on_disk.contains(&format!("provider-{index}")),
                "key provider-{index} was lost by a concurrent write"
            );
        }

        std::fs::remove_file(&path).ok();
    }

    #[cfg(windows)]
    #[test]
    fn plaintext_keys_are_sealed_on_load_and_still_readable() {
        let path = temp_store_file("migrate.json");
        std::fs::write(&path, r#"{"tmdb":"plain-secret"}"#).unwrap();

        let store = FileSecretStore::load(path.clone());
        assert_eq!(store.get("tmdb").unwrap().as_deref(), Some("plain-secret"));
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("plain-secret"));

        let reloaded = FileSecretStore::load(path.clone());
        assert_eq!(
            reloaded.get("tmdb").unwrap().as_deref(),
            Some("plain-secret")
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_damaged_file_is_kept_aside_not_overwritten() {
        let path = temp_store_file("damaged.json");
        std::fs::write(&path, "{ not json").unwrap();

        let store = FileSecretStore::load(path.clone());
        store.set("tmdb", "new").unwrap();

        let aside = path.with_extension("corrupt.json");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ not json");
        std::fs::remove_file(&aside).ok();
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn operations_report_errors_on_a_poisoned_lock() {
        // MISSION-141: a poisoned lock must surface as an error, never panic
        // the request thread. Poison by panicking while holding the guard.
        let store = FileSecretStore::load(temp_store_file("poisoned.json"));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = store.inner.lock().unwrap();
            panic!("simulated panic while holding the secret-store lock");
        }));

        assert!(
            store.set("tmdb", "key").is_err(),
            "set on a poisoned store returns an error"
        );
        assert!(
            store.get("tmdb").is_err(),
            "get on a poisoned store returns an error"
        );
        assert!(
            store.delete("tmdb").is_err(),
            "delete on a poisoned store returns an error"
        );
    }

    /// MISSION-168: values round-trip through whichever protection the host
    /// offers (DPAPI on Windows, the OS vault on macOS/Linux when reachable,
    /// plaintext fallback otherwise).
    #[test]
    fn values_survive_a_reload_through_the_secret_store() {
        let path = temp_store_file("reload.json");
        let _ = std::fs::remove_file(&path);
        let store = FileSecretStore::load(path.clone());
        store
            .set("db.encryption", "correct horse battery staple")
            .unwrap();
        assert_eq!(
            store.get("db.encryption").unwrap().as_deref(),
            Some("correct horse battery staple")
        );

        let reloaded = FileSecretStore::load(path.clone());
        assert_eq!(
            reloaded.get("db.encryption").unwrap().as_deref(),
            Some("correct horse battery staple")
        );
        std::fs::remove_file(&path).ok();
    }

    /// MISSION-168: the flush writes beside the target and renames it into
    /// place, leaving no partial file behind.
    #[test]
    fn flush_leaves_no_partial_file() {
        let path = temp_store_file("atomic.json");
        let _ = std::fs::remove_file(&path);
        let store = FileSecretStore::load(path.clone());
        store.set("tmdb", "key").unwrap();
        assert!(
            !path.with_extension("json.partial").exists(),
            "the temp file is renamed into place"
        );
        assert!(path.exists());
        std::fs::remove_file(&path).ok();
    }

    /// MISSION-168: a path that exists but cannot be read is never overwritten —
    /// writing would silently replace keys we never saw.
    #[test]
    fn a_reading_error_refuses_writes_and_keeps_the_path() {
        let path = temp_store_file("unreadable.json");
        let _ = std::fs::remove_file(&path);
        std::fs::create_dir_all(&path).unwrap();
        let marker = path.join("keep.txt");
        std::fs::write(&marker, "keep").unwrap();

        let store = FileSecretStore::load(path.clone());
        let error = store
            .set("tmdb", "new-secret")
            .expect_err("write must be refused");
        assert!(
            error.contains("cannot be read"),
            "the error explains why: {error}"
        );
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "keep");
        assert!(path.is_dir(), "the unreadable path is untouched");
        std::fs::remove_dir_all(&path).ok();
    }

    #[cfg(windows)]
    #[test]
    fn writing_a_key_seals_the_file_value_and_the_db_passphrase_too() {
        let path = temp_store_file("sealed-write.json");
        let _ = std::fs::remove_file(&path);
        let store = FileSecretStore::load(path.clone());
        store.set("db.encryption", "db-passphrase").unwrap();
        store.set("tmdb", "tmdb-key").unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.contains("db-passphrase"));
        assert!(!on_disk.contains("tmdb-key"));
        assert!(on_disk.contains("dpapi:"));
        assert_eq!(store.get("tmdb").unwrap().as_deref(), Some("tmdb-key"));
        std::fs::remove_file(&path).ok();
    }
}
