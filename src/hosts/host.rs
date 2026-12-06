use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Identifies a host across launches; also the account its password is stored under.
pub type HostId = Uuid;

/// How Argus authenticates with a host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Authentication {
    /// A private key file. Passphrase-protected keys must be loaded into `ssh-agent`.
    Key { path: PathBuf },
    /// A password, held in the system keychain under the host's id.
    Password,
}

/// A Unix host that Argus connects to over SSH.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "HostRecord", into = "HostRecord")]
pub struct RemoteHost {
    pub id: HostId,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub authentication: Authentication,
}

impl RemoteHost {
    /// The standard SSH port.
    pub const DEFAULT_PORT: u16 = 22;

    /// The host as `user@hostname`, with the port appended when it is not the default.
    pub fn display_name(&self) -> String {
        format!("{}@{}", self.username, address(&self.hostname, self.port))
    }

    /// How the host authenticates, for showing to the user.
    pub fn authentication_description(&self) -> String {
        match &self.authentication {
            Authentication::Key { path } => format!("Private key {}", abbreviate_home(path)),
            Authentication::Password => "Password (in the keychain)".into(),
        }
    }
}

/// `hostname`, or `hostname:port` when the port is not the default.
pub fn address(hostname: &str, port: u16) -> String {
    if port == RemoteHost::DEFAULT_PORT {
        hostname.to_owned()
    } else {
        format!("{hostname}:{port}")
    }
}

/// Writes a path under the home directory as `~/…`.
pub fn abbreviate_home(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(relative) if relative.as_os_str().is_empty() => "~".into(),
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

/// Expands a leading `~` to the home directory.
pub fn expand_home(path: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// The JSON form of a host, matching the files written by the Swift version of Argus: keys in
/// alphabetical order, an uppercase UUID, and the authentication as `{"key":{"path":…}}` or
/// `{"password":{}}`.
#[derive(Serialize, Deserialize)]
struct HostRecord {
    authentication: AuthenticationRecord,
    hostname: String,
    id: String,
    port: u16,
    username: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AuthenticationRecord {
    Key { path: PathBuf },
    Password {},
}

impl From<RemoteHost> for HostRecord {
    fn from(host: RemoteHost) -> Self {
        Self {
            authentication: match host.authentication {
                Authentication::Key { path } => AuthenticationRecord::Key { path },
                Authentication::Password => AuthenticationRecord::Password {},
            },
            hostname: host.hostname,
            id: host.id.hyphenated().to_string().to_uppercase(),
            port: host.port,
            username: host.username,
        }
    }
}

impl TryFrom<HostRecord> for RemoteHost {
    type Error = uuid::Error;

    fn try_from(record: HostRecord) -> Result<Self, Self::Error> {
        Ok(Self {
            id: Uuid::parse_str(&record.id)?,
            hostname: record.hostname,
            port: record.port,
            username: record.username,
            authentication: match record.authentication {
                AuthenticationRecord::Key { path } => Authentication::Key { path },
                AuthenticationRecord::Password {} => Authentication::Password,
            },
        })
    }
}

/// Decodes a hosts file, rejecting it whole if any host is malformed.
pub fn deserialize_hosts(json: &[u8]) -> serde_json::Result<Vec<RemoteHost>> {
    serde_json::from_slice(json)
}

/// Validation rules for the parts of a host's address.
pub mod host_address {
    use super::*;

    /// Whether a port number is a valid TCP port.
    pub fn is_valid_port(port: u32) -> bool {
        (1..=65535).contains(&port)
    }

    /// Whether a string is an IPv4 address, an IPv6 address or an RFC 1123 hostname.
    ///
    /// `address` is the candidate without surrounding whitespace.
    pub fn is_valid(address: &str) -> bool {
        address.parse::<IpAddr>().is_ok() || is_hostname(address)
    }

    fn is_hostname(address: &str) -> bool {
        let name = address.strip_suffix('.').unwrap_or(address);
        if name.is_empty() || name.len() > 253 {
            return false;
        }
        let labels: Vec<&str> = name.split('.').collect();
        // An all-numeric top-level label is disallowed (RFC 3696 §2), so a mistyped IPv4
        // address such as 256.1.1.1 is not mistaken for a hostname.
        let has_numeric_top_level = labels.len() > 1
            && labels
                .last()
                .is_some_and(|label| label.chars().all(|c| c.is_ascii_digit()));
        !has_numeric_top_level && labels.iter().all(|label| is_label(label))
    }

    fn is_label(label: &str) -> bool {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_addresses() {
        for address in [
            "server",
            "server.example.com",
            "server.example.com.",
            "a-b.c1",
            "192.168.1.10",
            "::1",
            "fe80::1",
        ] {
            assert!(host_address::is_valid(address), "{address}");
        }
    }

    #[test]
    fn rejects_invalid_addresses() {
        let long = "a".repeat(64);
        for address in [
            "",
            ".",
            "-server",
            "server-",
            "ser ver",
            "server..com",
            "user@server",
            "256.1.1.1",
            "10.0.0",
            long.as_str(),
        ] {
            assert!(!host_address::is_valid(address), "{address}");
        }
    }

    fn host(port: u16) -> RemoteHost {
        RemoteHost {
            id: Uuid::new_v4(),
            hostname: "nas".into(),
            port,
            username: "pi".into(),
            authentication: Authentication::Password,
        }
    }

    #[test]
    fn display_name_omits_default_port() {
        assert_eq!(host(22).display_name(), "pi@nas");
    }

    #[test]
    fn display_name_shows_other_ports() {
        assert_eq!(host(2222).display_name(), "pi@nas:2222");
    }

    #[test]
    fn reads_hosts_written_by_the_swift_version() {
        let json = br#"[
          {
            "authentication" : { "key" : { "path" : "/Users/pi/.ssh/id_ed25519" } },
            "hostname" : "nas.local",
            "id" : "0E3B1C1B-6E5C-4D7B-9C4A-2F1E8D9A7B6C",
            "port" : 22,
            "username" : "pi"
          },
          {
            "authentication" : { "password" : { } },
            "hostname" : "router",
            "id" : "5A0C2B5E-0E89-4C3B-8E0D-7C6B5A4F3E2D",
            "port" : 2222,
            "username" : "admin"
          }
        ]"#;
        let hosts = deserialize_hosts(json).unwrap();
        assert_eq!(
            hosts[0].authentication,
            Authentication::Key {
                path: "/Users/pi/.ssh/id_ed25519".into()
            }
        );
        assert_eq!(hosts[1].authentication, Authentication::Password);
        assert_eq!(hosts[1].port, 2222);
    }

    #[test]
    fn writes_hosts_as_the_swift_version_did() {
        let mut host = host(22);
        host.id = Uuid::parse_str("0e3b1c1b-6e5c-4d7b-9c4a-2f1e8d9a7b6c").unwrap();
        let json = serde_json::to_value(&host).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "authentication": { "password": {} },
                "hostname": "nas",
                "id": "0E3B1C1B-6E5C-4D7B-9C4A-2F1E8D9A7B6C",
                "port": 22,
                "username": "pi",
            })
        );
        let round_trip = deserialize_hosts(format!("[{json}]").as_bytes()).unwrap();
        assert_eq!(round_trip, vec![host]);
    }

    #[test]
    fn rejects_a_file_with_a_malformed_id() {
        let json = br#"[{"authentication":{"password":{}},"hostname":"nas","id":"nope","port":22,"username":"pi"}]"#;
        assert!(deserialize_hosts(json).is_err());
    }

    #[test]
    fn expands_and_abbreviates_the_home_directory() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~/.ssh/id"), home.join(".ssh/id"));
        assert_eq!(expand_home("/keys/id"), PathBuf::from("/keys/id"));
        assert_eq!(abbreviate_home(&home.join(".ssh/id")), "~/.ssh/id");
    }
}
