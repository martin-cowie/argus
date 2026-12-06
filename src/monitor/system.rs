use crate::ssh::{ScriptRunner, SshError};

/// The name and version of a host's operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatingSystem {
    pub name: String,
    pub version: String,
}

/// What a host is: its operating system and how many processor cores it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemInfo {
    pub operating_system: OperatingSystem,
    /// The number of online processor cores, if the host reports it.
    pub processor_count: Option<u32>,
}

impl SystemInfo {
    /// A POSIX shell script that prints the operating system's name and version and the number
    /// of online cores on separate lines.
    ///
    /// Linux and the BSDs describe themselves in `/etc/os-release`, macOS through `sw_vers`;
    /// anything else falls back to the kernel's name and release.
    pub const SCRIPT: &str = r#"if [ -r /etc/os-release ]; then
    . /etc/os-release
    printf '%s\n%s\n' "${NAME:-$(uname -s)}" "${VERSION:-${VERSION_ID:-$(uname -r)}}"
elif command -v sw_vers >/dev/null 2>&1; then
    sw_vers -productName
    sw_vers -productVersion
else
    uname -s
    uname -r
fi
getconf _NPROCESSORS_ONLN 2>/dev/null || nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo
"#;

    /// Parses the output of [`Self::SCRIPT`], or returns `None` if it does not name an
    /// operating system.
    pub fn parse(output: &str) -> Option<Self> {
        let lines: Vec<&str> = output.split('\n').map(str::trim).collect();
        if lines.len() < 2 || lines[0].is_empty() {
            return None;
        }
        Some(Self {
            operating_system: OperatingSystem {
                name: lines[0].to_owned(),
                version: lines[1].to_owned(),
            },
            processor_count: lines
                .get(2)
                .and_then(|count| count.parse().ok())
                .filter(|&count| count > 0),
        })
    }

    /// Asks a host what it is.
    pub async fn fetch(host: &dyn ScriptRunner) -> anyhow::Result<Self> {
        let output = host.run(Self::SCRIPT).await?;
        Self::parse(&output).ok_or_else(|| SshError::UnexpectedOutput.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_operating_system_and_cores() {
        let system = SystemInfo::parse("Ubuntu\n24.04.1 LTS (Noble Numbat)\n8\n").unwrap();
        assert_eq!(
            system.operating_system,
            OperatingSystem {
                name: "Ubuntu".into(),
                version: "24.04.1 LTS (Noble Numbat)".into()
            }
        );
        assert_eq!(system.processor_count, Some(8));
    }

    #[test]
    fn tolerates_missing_core_count() {
        for output in ["Linux\n6.1\n\n", "Linux\n6.1\n0\n", "Linux\n6.1"] {
            assert_eq!(
                SystemInfo::parse(output).unwrap().processor_count,
                None,
                "{output:?}"
            );
        }
    }

    #[test]
    fn rejects_output_without_name_and_version() {
        for output in ["", "\n", "\nDebian\n", "Linux"] {
            assert_eq!(SystemInfo::parse(output), None, "{output:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn script_describes_this_machine() {
        let output = futures::executor::block_on(crate::ssh::process::run(
            "/bin/sh",
            ["-c", SystemInfo::SCRIPT],
            [],
        ))
        .unwrap();
        let system = SystemInfo::parse(&String::from_utf8_lossy(&output.stdout)).unwrap();
        assert!(!system.operating_system.name.is_empty());
        assert!(system.processor_count.is_some());
        #[cfg(target_os = "macos")]
        assert_eq!(system.operating_system.name, "macOS");
    }
}
