use std::fs::File;
use std::path::PathBuf;

use super::host::{Authentication, HostId, RemoteHost, expand_home, host_address};

/// The authentication method chosen in the Add Host form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Key,
    Password,
}

impl Method {
    /// The methods in the order the form offers them.
    pub const ALL: [Method; 2] = [Method::Key, Method::Password];

    pub fn label(self) -> &'static str {
        match self {
            Method::Key => "Private key",
            Method::Password => "Password",
        }
    }
}

/// The editable state of the Add Host form, as text the user typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDraft {
    pub hostname: String,
    pub port: String,
    pub username: String,
    pub method: Method,
    pub key_path: String,
    pub password: String,
}

impl Default for HostDraft {
    fn default() -> Self {
        Self {
            hostname: String::new(),
            port: RemoteHost::DEFAULT_PORT.to_string(),
            username: current_username(),
            method: Method::Key,
            key_path: default_key_path()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            password: String::new(),
        }
    }
}

impl HostDraft {
    pub fn is_hostname_valid(&self) -> bool {
        host_address::is_valid(self.hostname.trim())
    }

    pub fn is_port_valid(&self) -> bool {
        self.parsed_port().is_some()
    }

    pub fn is_username_valid(&self) -> bool {
        let name = self.username.trim();
        !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c == '@')
    }

    pub fn is_credential_valid(&self) -> bool {
        match self.method {
            Method::Key => is_readable_file(&self.expanded_key_path()),
            Method::Password => !self.password.is_empty(),
        }
    }

    pub fn is_valid(&self) -> bool {
        self.is_hostname_valid()
            && self.is_port_valid()
            && self.is_username_valid()
            && self.is_credential_valid()
    }

    /// The first thing stopping the form being submitted, once the user has typed a hostname.
    pub fn problem(&self) -> Option<&'static str> {
        if self.hostname.is_empty() {
            None
        } else if !self.is_hostname_valid() {
            Some("Enter a valid hostname or IP address.")
        } else if !self.is_port_valid() {
            Some("The port must be between 1 and 65535.")
        } else if !self.is_username_valid() {
            Some("Enter a username.")
        } else if !self.is_credential_valid() {
            Some(match self.method {
                Method::Key => "Choose a readable private key file.",
                Method::Password => "Enter a password.",
            })
        } else {
            None
        }
    }

    /// Builds a host from the form, or `None` if the form is not valid.
    pub fn make_host(&self, id: HostId) -> Option<RemoteHost> {
        if !self.is_valid() {
            return None;
        }
        Some(RemoteHost {
            id,
            hostname: self.hostname.trim().to_owned(),
            port: self.parsed_port()?,
            username: self.username.trim().to_owned(),
            authentication: match self.method {
                Method::Key => Authentication::Key {
                    path: self.expanded_key_path(),
                },
                Method::Password => Authentication::Password,
            },
        })
    }

    /// The password to store with the host, if password authentication is chosen.
    pub fn password_to_store(&self) -> Option<&str> {
        (self.method == Method::Password).then_some(self.password.as_str())
    }

    fn parsed_port(&self) -> Option<u16> {
        let port: u32 = self.port.trim().parse().ok()?;
        host_address::is_valid_port(port).then_some(port as u16)
    }

    fn expanded_key_path(&self) -> PathBuf {
        expand_home(self.key_path.trim())
    }
}

/// The first of the user's conventional SSH private keys that exists, if any.
pub fn default_key_path() -> Option<PathBuf> {
    let ssh = dirs::home_dir()?.join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .into_iter()
        .map(|name| ssh.join(name))
        .find(|path| is_readable_file(path))
}

fn is_readable_file(path: &std::path::Path) -> bool {
    path.is_file() && File::open(path).is_ok()
}

fn current_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn password_draft() -> HostDraft {
        HostDraft {
            hostname: " nas.local ".into(),
            username: "pi".into(),
            method: Method::Password,
            password: "secret".into(),
            ..HostDraft::default()
        }
    }

    #[test]
    fn defaults_to_port_22_and_key_authentication() {
        let draft = HostDraft::default();
        assert_eq!(draft.port, "22");
        assert_eq!(draft.method, Method::Key);
    }

    #[test]
    fn makes_trimmed_host() {
        let host = password_draft().make_host(Uuid::new_v4()).unwrap();
        assert_eq!(host.hostname, "nas.local");
        assert_eq!(host.port, 22);
        assert_eq!(host.authentication, Authentication::Password);
    }

    #[test]
    fn stores_password_only_for_password_authentication() {
        let mut draft = password_draft();
        assert_eq!(draft.password_to_store(), Some("secret"));
        draft.method = Method::Key;
        assert_eq!(draft.password_to_store(), None);
    }

    #[test]
    fn rejects_ports_out_of_range() {
        for port in ["0", "65536", "ssh", ""] {
            let draft = HostDraft {
                port: port.into(),
                ..password_draft()
            };
            assert!(draft.make_host(Uuid::new_v4()).is_none(), "{port}");
            assert_eq!(
                draft.problem(),
                Some("The port must be between 1 and 65535.")
            );
        }
    }

    #[test]
    fn rejects_empty_password() {
        let draft = HostDraft {
            password: String::new(),
            ..password_draft()
        };
        assert!(draft.make_host(Uuid::new_v4()).is_none());
        assert_eq!(draft.problem(), Some("Enter a password."));
    }

    #[test]
    fn rejects_missing_key_file() {
        let draft = HostDraft {
            method: Method::Key,
            key_path: "/nonexistent/id_ed25519".into(),
            ..password_draft()
        };
        assert!(draft.make_host(Uuid::new_v4()).is_none());
        assert_eq!(draft.problem(), Some("Choose a readable private key file."));
    }

    #[test]
    fn rejects_a_directory_as_key_file() {
        let directory = tempfile::tempdir().unwrap();
        let draft = HostDraft {
            method: Method::Key,
            key_path: directory.path().display().to_string(),
            ..password_draft()
        };
        assert!(draft.make_host(Uuid::new_v4()).is_none());
    }

    #[test]
    fn accepts_readable_key_file() {
        let directory = tempfile::tempdir().unwrap();
        let key = directory.path().join("id_test");
        std::fs::write(&key, "key").unwrap();
        let draft = HostDraft {
            method: Method::Key,
            key_path: key.display().to_string(),
            ..password_draft()
        };
        assert_eq!(
            draft.make_host(Uuid::new_v4()).unwrap().authentication,
            Authentication::Key { path: key }
        );
    }

    #[test]
    fn says_nothing_until_a_hostname_is_typed() {
        let draft = HostDraft {
            hostname: String::new(),
            password: String::new(),
            ..password_draft()
        };
        assert_eq!(draft.problem(), None);
        let draft = HostDraft {
            hostname: "bad host".into(),
            ..draft
        };
        assert_eq!(
            draft.problem(),
            Some("Enter a valid hostname or IP address.")
        );
    }
}
