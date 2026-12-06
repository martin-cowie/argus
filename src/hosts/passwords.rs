use std::sync::{Arc, Mutex, OnceLock};

use keyring_core::{CredentialStore, Entry};

use super::host::HostId;

/// A password store operation failed.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PasswordError(String);

/// Secure storage for host passwords, keyed by host id.
pub trait PasswordStore: Send + Sync {
    /// Stores or replaces the password for a host.
    fn set_password(&self, password: &str, host: HostId) -> Result<(), PasswordError>;

    /// Retrieves the password for a host, or `None` if none is stored.
    fn password(&self, host: HostId) -> Result<Option<String>, PasswordError>;

    /// Deletes the password for a host, if there is one.
    fn delete_password(&self, host: HostId) -> Result<(), PasswordError>;
}

/// Stores passwords in the system keychain: the login Keychain on macOS, the Secret Service on
/// Linux and the Credential Manager on Windows.
///
/// On macOS the items are generic passwords with the service `Argus SSH` and the host's id as
/// the account, as the Swift version of Argus stored them.
pub struct KeychainPasswordStore {
    store: OnceLock<Result<Arc<CredentialStore>, String>>,
}

impl KeychainPasswordStore {
    const SERVICE: &str = "Argus SSH";

    /// Creates the store; the system keychain is opened when first used.
    pub fn new() -> Self {
        Self {
            store: OnceLock::new(),
        }
    }

    fn entry(&self, host: HostId) -> Result<Entry, PasswordError> {
        let store = self
            .store
            .get_or_init(|| open_system_store().map_err(|error| error.to_string()))
            .as_ref()
            .map_err(|message| PasswordError(format!("The keychain is unavailable: {message}")))?;
        let account = host.hyphenated().to_string().to_uppercase();
        Entry::new_in_store(store, Self::SERVICE, &account).map_err(keychain_error)
    }
}

impl Default for KeychainPasswordStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PasswordStore for KeychainPasswordStore {
    fn set_password(&self, password: &str, host: HostId) -> Result<(), PasswordError> {
        self.entry(host)?
            .set_password(password)
            .map_err(keychain_error)
    }

    fn password(&self, host: HostId) -> Result<Option<String>, PasswordError> {
        match self.entry(host)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn delete_password(&self, host: HostId) -> Result<(), PasswordError> {
        match self.entry(host)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

fn keychain_error(error: keyring_core::Error) -> PasswordError {
    PasswordError(error.to_string())
}

#[cfg(target_os = "macos")]
fn open_system_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "windows")]
fn open_system_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_system_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

/// A `PasswordStore` that keeps passwords in memory, for tests and previews.
#[derive(Default)]
pub struct InMemoryPasswordStore {
    passwords: Mutex<std::collections::HashMap<HostId, String>>,
}

impl PasswordStore for InMemoryPasswordStore {
    fn set_password(&self, password: &str, host: HostId) -> Result<(), PasswordError> {
        self.passwords
            .lock()
            .unwrap()
            .insert(host, password.to_owned());
        Ok(())
    }

    fn password(&self, host: HostId) -> Result<Option<String>, PasswordError> {
        Ok(self.passwords.lock().unwrap().get(&host).cloned())
    }

    fn delete_password(&self, host: HostId) -> Result<(), PasswordError> {
        self.passwords.lock().unwrap().remove(&host);
        Ok(())
    }
}
