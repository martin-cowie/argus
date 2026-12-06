use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};

use base64::Engine as _;
use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use futures::{FutureExt as _, Stream, StreamExt as _};

use super::process::{self, ProcessOutput};
use crate::hosts::{Authentication, RemoteHost};

/// Running a command over SSH failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    /// `ssh` could not connect or authenticate.
    #[error("{}", if .0.is_empty() { "Couldn't connect." } else { .0.as_str() })]
    ConnectionFailed(String),
    /// The remote command exited unsuccessfully.
    #[error("{}", if message.is_empty() { format!("The command failed with status {status}.") } else { message.clone() })]
    CommandFailed { status: i32, message: String },
    /// Password authentication was chosen but no password is stored.
    #[error("No password is stored for this host.")]
    MissingPassword,
    /// The remote command's output was not in the expected form.
    #[error("The host's reply wasn't understood.")]
    UnexpectedOutput,
}

/// Runs shell scripts on a host.
pub trait ScriptRunner: Send + Sync {
    /// Runs a POSIX shell script to completion, returning its standard output.
    fn run(&self, script: &str) -> BoxFuture<'static, anyhow::Result<String>>;

    /// Runs a long-lived POSIX shell script, delivering the lines of its standard output as it
    /// prints them.
    ///
    /// The stream ends when the script exits, with an error if it cannot be run or fails.
    /// Dropping the stream stops the script.
    fn lines(&self, script: &str) -> BoxStream<'static, anyhow::Result<String>>;
}

/// Runs shell scripts on a remote host with the system's OpenSSH client.
#[derive(Clone)]
pub struct SshClient {
    host: RemoteHost,
    /// The host's password, required for password authentication.
    password: Option<String>,
}

impl SshClient {
    /// The status `ssh` exits with when it cannot connect or authenticate.
    const SSH_FAILURE_STATUS: i32 = 255;

    pub fn new(host: RemoteHost, password: Option<String>) -> Self {
        Self { host, password }
    }

    /// The `ssh` arguments for running `remote_command` on the host, ending with the
    /// destination and command.
    ///
    /// New host keys are accepted and remembered on first use; changed keys are refused.
    pub fn arguments(&self, remote_command: &str) -> Vec<String> {
        let mut arguments: Vec<String> = [
            "-p",
            &self.host.port.to_string(),
            "-l",
            &self.host.username,
            "-o",
            "ConnectTimeout=10",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-o",
            "LogLevel=ERROR",
        ]
        .map(String::from)
        .into();
        match &self.host.authentication {
            Authentication::Key { path } => {
                arguments.extend(["-i".into(), path.display().to_string()]);
                arguments.extend(
                    [
                        "-o",
                        "IdentitiesOnly=yes",
                        "-o",
                        "BatchMode=yes",
                        "-o",
                        "PreferredAuthentications=publickey",
                    ]
                    .map(String::from),
                );
            }
            Authentication::Password => arguments.extend(
                [
                    "-o",
                    "PreferredAuthentications=password,keyboard-interactive",
                    "-o",
                    "PubkeyAuthentication=no",
                    "-o",
                    "NumberOfPasswordPrompts=1",
                ]
                .map(String::from),
            ),
        }
        arguments.extend([
            "--".into(),
            self.host.hostname.clone(),
            remote_command.into(),
        ]);
        arguments
    }

    /// Wraps a script so it survives whatever login shell the remote user has: the command
    /// line decodes the script and pipes it to `sh`.
    pub fn remote_command(script: &str) -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode(script);
        format!("echo {encoded} | base64 -d | sh")
    }

    fn environment(&self) -> Result<Vec<(String, String)>, SshError> {
        if self.host.authentication != Authentication::Password {
            return Ok(Vec::new());
        }
        let password = self.password.clone().ok_or(SshError::MissingPassword)?;
        // ssh reads passwords only from a terminal or an askpass program, so it is handed one
        // that echoes the password from the environment rather than from its arguments.
        let helper = askpass::helper_path().map_err(|error| {
            SshError::ConnectionFailed(format!("Couldn't prepare the password: {error}"))
        })?;
        Ok(vec![
            ("SSH_ASKPASS".into(), helper.display().to_string()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            (askpass::PASSWORD_VARIABLE.into(), password),
        ])
    }

    fn check_status(output: &ProcessOutput) -> Result<(), SshError> {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        match output.status {
            0 => Ok(()),
            Self::SSH_FAILURE_STATUS => Err(SshError::ConnectionFailed(message)),
            status => Err(SshError::CommandFailed { status, message }),
        }
    }
}

impl ScriptRunner for SshClient {
    fn run(&self, script: &str) -> BoxFuture<'static, anyhow::Result<String>> {
        let arguments = self.arguments(&Self::remote_command(script));
        let environment = self.environment();
        async move {
            let output = process::run("ssh", arguments, environment?)
                .await
                .map_err(launch_error)?;
            Self::check_status(&output)?;
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        .boxed()
    }

    fn lines(&self, script: &str) -> BoxStream<'static, anyhow::Result<String>> {
        let arguments = self.arguments(&Self::remote_command(script));
        let environment = self.environment();
        line_stream(move |line| async move {
            let output = process::run_lines("ssh", arguments, environment?, line)
                .await
                .map_err(launch_error)?;
            Self::check_status(&output)?;
            Ok(())
        })
        .boxed()
    }
}

/// Explains a failure to start `ssh`.
fn launch_error(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        SshError::ConnectionFailed(
            "The ssh command wasn't found. Install OpenSSH to connect.".into(),
        )
        .into()
    } else {
        error.into()
    }
}

/// Adapts a future that reports lines to a callback into a stream of those lines, ending with
/// the future's error, if any.
///
/// The future is driven by polling the stream, and dropped with it.
pub fn line_stream<F>(
    run: impl FnOnce(Box<dyn FnMut(String) + Send>) -> F,
) -> impl Stream<Item = anyhow::Result<String>> + Send
where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let (sender, receiver) = mpsc::unbounded();
    let on_line: Box<dyn FnMut(String) + Send> = Box::new(move |line| {
        let _ = sender.unbounded_send(line);
    });
    LineStream {
        // `run` owns the only sender, so the receiver ends once `run` finishes.
        run: Some(run(on_line).boxed()),
        receiver,
        outcome: None,
    }
}

struct LineStream {
    run: Option<BoxFuture<'static, anyhow::Result<()>>>,
    receiver: mpsc::UnboundedReceiver<String>,
    outcome: Option<anyhow::Result<()>>,
}

impl Stream for LineStream {
    type Item = anyhow::Result<String>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(run) = self.run.as_mut()
            && let Poll::Ready(outcome) = run.poll_unpin(cx)
        {
            self.run = None;
            self.outcome = Some(outcome);
        }
        // Lines printed before the script ended are delivered before its outcome.
        match self.receiver.poll_next_unpin(cx) {
            Poll::Ready(Some(line)) => Poll::Ready(Some(Ok(line))),
            Poll::Ready(None) => Poll::Ready(self.outcome.take().and_then(Result::err).map(Err)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A helper program for `SSH_ASKPASS` that prints the password from the environment.
mod askpass {
    use super::*;

    pub const PASSWORD_VARIABLE: &str = "ARGUS_SSH_PASSWORD";

    /// Writes the helper to a directory only this user can read, returning its path.
    pub fn helper_path() -> std::io::Result<PathBuf> {
        let directory = dirs::runtime_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Argus");
        std::fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
            let helper = directory.join("askpass.sh");
            std::fs::write(
                &helper,
                format!("#!/bin/sh\nprintf '%s\\n' \"${PASSWORD_VARIABLE}\"\n"),
            )?;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
            Ok(helper)
        }
        #[cfg(windows)]
        {
            let helper = directory.join("askpass.cmd");
            std::fs::write(
                &helper,
                format!("@echo off\r\necho %{PASSWORD_VARIABLE}%\r\n"),
            )?;
            Ok(helper)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use uuid::Uuid;

    fn host(authentication: Authentication, port: u16) -> RemoteHost {
        RemoteHost {
            id: Uuid::new_v4(),
            hostname: "nas".into(),
            port,
            username: "pi".into(),
            authentication,
        }
    }

    #[test]
    fn key_authentication_uses_only_that_key_without_prompting() {
        let host = host(
            Authentication::Key {
                path: "/keys/id".into(),
            },
            2222,
        );
        let arguments = SshClient::new(host, None).arguments("true");
        assert_eq!(arguments[..4], ["-p", "2222", "-l", "pi"]);
        assert!(arguments.contains(&"BatchMode=yes".into()));
        assert!(arguments.contains(&"IdentitiesOnly=yes".into()));
        assert_eq!(arguments[arguments.len() - 3..], ["--", "nas", "true"]);
    }

    #[test]
    fn password_authentication_disables_keys() {
        let client = SshClient::new(host(Authentication::Password, 22), Some("secret".into()));
        let arguments = client.arguments("true");
        assert!(arguments.contains(&"PubkeyAuthentication=no".into()));
        assert!(!arguments.contains(&"secret".into()));
    }

    #[test]
    fn missing_password_fails_before_connecting() {
        let client = SshClient::new(host(Authentication::Password, 22), None);
        let error = block_on(client.run("true")).unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&SshError::MissingPassword));
    }

    #[test]
    fn errors_read_as_the_swift_version_did() {
        assert_eq!(
            SshError::ConnectionFailed(String::new()).to_string(),
            "Couldn't connect."
        );
        assert_eq!(
            SshError::ConnectionFailed("refused".into()).to_string(),
            "refused"
        );
        assert_eq!(
            SshError::CommandFailed {
                status: 2,
                message: String::new()
            }
            .to_string(),
            "The command failed with status 2."
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_command_round_trips_script() {
        let script = "printf '%s' \"it's $((6 * 7))\"";
        let output = block_on(process::run(
            "/bin/sh",
            ["-c", &SshClient::remote_command(script)],
            [],
        ))
        .unwrap();
        assert_eq!(output.stdout, b"it's 42");
    }

    #[cfg(unix)]
    #[test]
    fn askpass_helper_prints_the_password() {
        let helper = askpass::helper_path().unwrap();
        let output = block_on(process::run(
            &helper,
            Vec::<&str>::new(),
            [(askpass::PASSWORD_VARIABLE.into(), "it's secret".into())],
        ))
        .unwrap();
        assert_eq!(output.stdout, b"it's secret\n");
    }

    #[test]
    fn refused_connection_is_a_connection_failure() {
        let host = RemoteHost {
            id: Uuid::new_v4(),
            hostname: "127.0.0.1".into(),
            port: 1,
            username: "nobody".into(),
            authentication: Authentication::Key {
                path: std::env::temp_dir().join("argus-test-no-such-key"),
            },
        };
        let error = block_on(SshClient::new(host, None).run("true")).unwrap_err();
        match error.downcast_ref() {
            // Unix refuses at once; Windows retries a closed port and words it differently.
            Some(SshError::ConnectionFailed(_message)) => {
                #[cfg(unix)]
                assert!(_message.contains("refused"), "{_message}")
            }
            _ => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn line_stream_delivers_lines_then_the_error() {
        let stream = line_stream(|mut line| async move {
            line("one".into());
            line("two".into());
            Err(SshError::UnexpectedOutput.into())
        });
        let items: Vec<_> = block_on(stream.collect::<Vec<_>>());
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].as_ref().unwrap(), "one");
        assert_eq!(items[1].as_ref().unwrap(), "two");
        assert!(items[2].is_err());
    }

    #[cfg(unix)]
    #[test]
    fn line_stream_from_a_process_ends_when_it_exits() {
        let stream = line_stream(|line| async move {
            process::run_lines("/bin/sh", ["-c", "echo a; echo b"], [], line).await?;
            Ok(())
        });
        let lines: Vec<String> = block_on(stream.map(Result::unwrap).collect());
        assert_eq!(lines, ["a", "b"]);
    }
}
