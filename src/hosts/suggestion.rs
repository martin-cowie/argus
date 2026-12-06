use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::host::{RemoteHost, address, host_address};

/// A host offered in the Add Host dialog's hostname menu.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HostSuggestion {
    pub hostname: String,
    pub port: u16,
}

impl HostSuggestion {
    pub fn new(hostname: impl Into<String>, port: u16) -> Self {
        Self {
            hostname: hostname.into(),
            port,
        }
    }

    /// The hostname, with the port when it is not the default.
    pub fn label(&self) -> String {
        address(&self.hostname, self.port)
    }
}

/// Prepares suggestions from several sources for showing to the user, source by source.
///
/// `sources` lists each source's suggestions, most authoritative first; a hostname suggested
/// by an earlier source is left out of later ones. `excluded` hostnames, such as hosts already
/// added, are left out, and only hostnames containing `query` are kept. Each returned source
/// has one suggestion per hostname, compared without regard to case, sorted by hostname.
pub fn merge<'a>(
    sources: &[Vec<HostSuggestion>],
    excluded: impl IntoIterator<Item = &'a str>,
    query: &str,
) -> Vec<Vec<HostSuggestion>> {
    let mut seen: HashSet<String> = excluded.into_iter().map(str::to_lowercase).collect();
    let query = query.trim().to_lowercase();
    sources
        .iter()
        .map(|source| {
            let mut kept: Vec<HostSuggestion> = source
                .iter()
                .filter(|suggestion| seen.insert(suggestion.hostname.to_lowercase()))
                .filter(|suggestion| suggestion.hostname.to_lowercase().contains(&query))
                .cloned()
                .collect();
            kept.sort_by(|a, b| natural_cmp(&a.hostname, &b.hostname));
            kept
        })
        .collect()
}

/// Compares strings as Finder does: ignoring case, and with runs of digits compared by value,
/// so `host9` sorts before `host10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take_number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.next_if(char::is_ascii_digit) {
                        digits.push(c);
                    }
                    digits
                };
                let (x, y) = (take_number(&mut a), take_number(&mut b));
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Reads hosts from OpenSSH's `known_hosts` file.
pub mod known_hosts {
    use super::*;

    /// The user's `known_hosts` file.
    pub fn default_file() -> Option<PathBuf> {
        Some(dirs::home_dir()?.join(".ssh").join("known_hosts"))
    }

    /// Reads the hosts in a `known_hosts` file, or none if it is missing or unreadable.
    ///
    /// This reads the disk; call it off the UI thread.
    pub fn load(file: &Path) -> Vec<HostSuggestion> {
        std::fs::read_to_string(file)
            .map(|contents| hosts(&contents))
            .unwrap_or_default()
    }

    /// Parses the contents of a `known_hosts` file, returning its hosts in file order, each once.
    ///
    /// Only the first name on each line is taken, since OpenSSH lists the name the user typed
    /// before the address it resolved to. Hashed names, wildcard patterns, and certificate
    /// authority and revocation lines are skipped.
    pub fn hosts(contents: &str) -> Vec<HostSuggestion> {
        let mut seen = HashSet::new();
        contents
            .lines()
            .filter_map(|line| {
                let field = line.split_whitespace().next()?;
                if field.starts_with(['#', '@', '|']) {
                    return None;
                }
                suggestion(field.split(',').next()?)
            })
            .filter(|suggestion| seen.insert(suggestion.clone()))
            .collect()
    }

    fn suggestion(name: &str) -> Option<HostSuggestion> {
        if name.is_empty() || name.contains(['*', '?', '!']) {
            return None;
        }
        // A non-standard port is written as `[host]:port`.
        if let Some(rest) = name.strip_prefix('[') {
            let (host, port) = rest.split_once("]:")?;
            let port: u32 = port.parse().ok()?;
            if host.is_empty() || !host_address::is_valid_port(port) {
                return None;
            }
            return Some(HostSuggestion::new(host, port as u16));
        }
        Some(HostSuggestion::new(name, RemoteHost::DEFAULT_PORT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_first_name_of_each_line_once() {
        let contents = "\
nas.local,192.168.1.10 ssh-ed25519 AAAA
nas.local,192.168.1.10 ecdsa-sha2-nistp256 AAAA
[router]:2222 ssh-ed25519 AAAA
10.0.0.5 ssh-rsa AAAA
";
        assert_eq!(
            known_hosts::hosts(contents),
            [
                HostSuggestion::new("nas.local", 22),
                HostSuggestion::new("router", 2222),
                HostSuggestion::new("10.0.0.5", 22),
            ]
        );
    }

    #[test]
    fn skips_lines_that_name_no_single_host() {
        let contents = "\
# a comment

|1|F1E1KeoE/eEWhi10WpGv4OdiO6Y=|3988QV0VE8wmZL7suNrYQLITLCg= ssh-rsa AAAA
@cert-authority *.example.com ssh-rsa AAAA
@revoked nas ssh-rsa AAAA
*.example.com ssh-rsa AAAA
server? ssh-rsa AAAA
!bad ssh-rsa AAAA
[router]:99999 ssh-rsa AAAA
";
        assert!(known_hosts::hosts(contents).is_empty());
    }

    #[test]
    fn missing_file_has_no_hosts() {
        let directory = tempfile::tempdir().unwrap();
        assert!(known_hosts::load(&directory.path().join("known_hosts")).is_empty());
    }

    fn sources() -> Vec<Vec<HostSuggestion>> {
        vec![
            vec![HostSuggestion::new("nas.local", 2222)],
            vec![
                HostSuggestion::new("NAS.local", 22),
                HostSuggestion::new("router", 22),
                HostSuggestion::new("backup", 22),
            ],
        ]
    }

    #[test]
    fn keeps_sources_apart_and_earlier_source_wins() {
        assert_eq!(
            merge(&sources(), [], ""),
            [
                vec![HostSuggestion::new("nas.local", 2222)],
                vec![
                    HostSuggestion::new("backup", 22),
                    HostSuggestion::new("router", 22)
                ],
            ]
        );
    }

    #[test]
    fn leaves_out_existing_hosts_and_non_matches() {
        let merged = merge(&sources(), ["Router"], " A ");
        let names: Vec<Vec<&str>> = merged
            .iter()
            .map(|source| source.iter().map(|s| s.hostname.as_str()).collect())
            .collect();
        assert_eq!(names, [vec!["nas.local"], vec!["backup"]]);
    }

    #[test]
    fn sorts_numbers_by_value_and_ignores_case() {
        let mut names = vec!["host10", "Host9", "host1", "alpha"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["alpha", "host1", "Host9", "host10"]);
    }
}
