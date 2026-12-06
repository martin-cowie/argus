//! The hosts the user has added, and finding hosts to add.

mod add_host;
mod bonjour;
mod draft;
mod host;
mod passwords;
mod store;
mod suggestion;

pub use add_host::{AddHostForm, ConnectionTest, OnAdd};
pub use bonjour::BonjourBrowser;
pub use draft::{HostDraft, Method, default_key_path};
pub use host::{
    Authentication, HostId, RemoteHost, abbreviate_home, address, deserialize_hosts, expand_home,
    host_address,
};
pub use passwords::{InMemoryPasswordStore, KeychainPasswordStore, PasswordError, PasswordStore};
pub use store::HostStore;
pub use suggestion::{HostSuggestion, known_hosts, merge, natural_cmp};
