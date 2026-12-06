use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::host::{HostId, RemoteHost, deserialize_hosts};
use super::passwords::PasswordStore;

/// The user's hosts, persisted as JSON with their passwords in a [`PasswordStore`].
///
/// The UI holds the store in an entity and notifies its observers after each change.
pub struct HostStore {
    hosts: Vec<RemoteHost>,
    file: PathBuf,
    passwords: Arc<dyn PasswordStore>,
}

impl HostStore {
    /// The default location of the hosts file: `Argus/hosts.json` in the user's application
    /// data directory (Application Support on macOS), shared with the Swift version of Argus.
    pub fn default_file() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Argus")
            .join("hosts.json")
    }

    /// Loads the hosts from `file`.
    ///
    /// An unreadable hosts file is moved aside to `<name>.unreadable` rather than overwritten,
    /// and the store starts empty.
    pub fn open(file: impl Into<PathBuf>, passwords: Arc<dyn PasswordStore>) -> Self {
        let file = file.into();
        Self {
            hosts: load(&file),
            file,
            passwords,
        }
    }

    /// The hosts, in the order they were added.
    pub fn hosts(&self) -> &[RemoteHost] {
        &self.hosts
    }

    /// Where passwords are kept.
    pub fn passwords(&self) -> Arc<dyn PasswordStore> {
        self.passwords.clone()
    }

    /// Adds a host, storing its password if it has one, and saves.
    pub fn add(&mut self, host: RemoteHost, password: Option<&str>) -> anyhow::Result<()> {
        if let Some(password) = password {
            self.passwords.set_password(password, host.id)?;
        }
        let mut hosts = self.hosts.clone();
        hosts.push(host);
        self.save(hosts)
    }

    /// Removes a host and its stored password, and saves.
    pub fn remove(&mut self, id: HostId) -> anyhow::Result<()> {
        let hosts = self
            .hosts
            .iter()
            .filter(|host| host.id != id)
            .cloned()
            .collect();
        self.save(hosts)?;
        self.passwords.delete_password(id)?;
        Ok(())
    }

    /// Retrieves a host's stored password, or `None` if none is stored.
    pub fn password(&self, id: HostId) -> anyhow::Result<Option<String>> {
        Ok(self.passwords.password(id)?)
    }

    fn save(&mut self, hosts: Vec<RemoteHost>) -> anyhow::Result<()> {
        let directory = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(directory)?;
        let mut json = serde_json::to_vec_pretty(&hosts)?;
        json.push(b'\n');
        // Write beside the file and rename over it, so a crash never leaves half a file.
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(&json)?;
        temporary.persist(&self.file)?;
        self.hosts = hosts;
        Ok(())
    }
}

fn load(file: &Path) -> Vec<RemoteHost> {
    let contents = match std::fs::read(file) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            log::error!("Cannot read {}: {error}", file.display());
            return Vec::new();
        }
    };
    deserialize_hosts(&contents).unwrap_or_else(|error| {
        let mut aside = file.as_os_str().to_owned();
        aside.push(".unreadable");
        log::error!(
            "Cannot read {}, moving it to {}: {error}",
            file.display(),
            Path::new(&aside).display()
        );
        let _ = std::fs::remove_file(&aside);
        let _ = std::fs::rename(file, &aside);
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::host::Authentication;
    use crate::hosts::passwords::InMemoryPasswordStore;
    use uuid::Uuid;

    struct Fixture {
        _directory: tempfile::TempDir,
        file: PathBuf,
        passwords: Arc<dyn PasswordStore>,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let file = directory.path().join("Argus").join("hosts.json");
            Self {
                _directory: directory,
                file,
                passwords: Arc::new(InMemoryPasswordStore::default()),
            }
        }

        fn open(&self) -> HostStore {
            HostStore::open(&self.file, self.passwords.clone())
        }
    }

    fn host(authentication: Authentication) -> RemoteHost {
        RemoteHost {
            id: Uuid::new_v4(),
            hostname: "nas".into(),
            port: 22,
            username: "pi".into(),
            authentication,
        }
    }

    #[test]
    fn starts_empty_without_file() {
        assert!(Fixture::new().open().hosts().is_empty());
    }

    #[test]
    fn persists_added_hosts() {
        let fixture = Fixture::new();
        let host = host(Authentication::Key {
            path: "/keys/id".into(),
        });
        fixture.open().add(host.clone(), None).unwrap();
        assert_eq!(fixture.open().hosts(), [host]);
    }

    #[test]
    fn keeps_password_in_password_store() {
        let fixture = Fixture::new();
        let host = host(Authentication::Password);
        let mut store = fixture.open();
        store.add(host.clone(), Some("secret")).unwrap();
        assert_eq!(store.password(host.id).unwrap().as_deref(), Some("secret"));
        assert!(
            !std::fs::read_to_string(&fixture.file)
                .unwrap()
                .contains("secret")
        );
    }

    #[test]
    fn removes_host_and_password() {
        let fixture = Fixture::new();
        let host = host(Authentication::Password);
        let mut store = fixture.open();
        store.add(host.clone(), Some("secret")).unwrap();
        store.remove(host.id).unwrap();
        assert!(store.hosts().is_empty());
        assert_eq!(store.password(host.id).unwrap(), None);
        assert!(fixture.open().hosts().is_empty());
    }

    #[test]
    fn moves_unreadable_file_aside() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.file.parent().unwrap()).unwrap();
        std::fs::write(&fixture.file, "not json").unwrap();
        assert!(fixture.open().hosts().is_empty());
        assert!(fixture.file.with_extension("json.unreadable").exists());
        assert!(!fixture.file.exists());
    }
}
