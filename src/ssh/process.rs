//! Runs external processes asynchronously.
//!
//! Dropping a returned future kills the process, so cancelling a task that runs one is enough
//! to stop it.

use std::ffi::OsStr;
use std::io;
use std::process::{ExitStatus, Stdio};

use async_process::Command;
use futures::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, BufReader};

/// The result of running a process to completion.
#[derive(Debug)]
pub struct ProcessOutput {
    /// The exit status, or 128 plus the signal number if a signal ended the process.
    pub status: i32,
    /// Everything written to standard output, unless it was delivered line by line.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs a process with standard input from the null device, collecting its output.
///
/// `env` adds variables to the current environment.
pub async fn run<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = S>,
    env: impl IntoIterator<Item = (String, String)>,
) -> io::Result<ProcessOutput> {
    run_with(program, args, env, async |stdout| {
        let mut buffer = Vec::new();
        BufReader::new(stdout).read_to_end(&mut buffer).await?;
        Ok(buffer)
    })
    .await
}

/// Runs a process with standard input from the null device, passing each line of its standard
/// output to `on_line`, without its terminator, as it is written.
///
/// The returned output's `stdout` is empty.
pub async fn run_lines<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = S>,
    env: impl IntoIterator<Item = (String, String)>,
    mut on_line: impl FnMut(String),
) -> io::Result<ProcessOutput> {
    run_with(program, args, env, async move |stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line).await? == 0 {
                return Ok(Vec::new());
            }
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            on_line(String::from_utf8_lossy(&line).into_owned());
        }
    })
    .await
}

async fn run_with<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = S>,
    env: impl IntoIterator<Item = (String, String)>,
    read_stdout: impl AsyncFnOnce(async_process::ChildStdout) -> io::Result<Vec<u8>>,
) -> io::Result<ProcessOutput> {
    let mut child = Command::new(program)
        .args(args)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    // Both pipes are drained together so a child filling one cannot deadlock on the other.
    let (stdout, stderr) = futures::try_join!(read_stdout(stdout), read_to_end(stderr))?;
    let status = child.status().await?;
    Ok(ProcessOutput {
        status: exit_code(status),
        stdout,
        stderr,
    })
}

async fn read_to_end(mut pipe: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    pipe.read_to_end(&mut buffer).await?;
    Ok(buffer)
}

fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(-1)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use futures::future::Either;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn sh(script: &str) -> [&str; 2] {
        ["-c", script]
    }

    #[test]
    fn collects_large_output_from_both_streams() {
        let output = block_on(run(
            "/bin/sh",
            sh("head -c 1000000 /dev/zero; head -c 200000 /dev/zero >&2; exit 3"),
            [],
        ))
        .unwrap();
        assert_eq!(output.status, 3);
        assert_eq!(output.stdout.len(), 1_000_000);
        assert_eq!(output.stderr.len(), 200_000);
    }

    #[test]
    fn passes_environment() {
        let output = block_on(run(
            "/bin/sh",
            sh("printf %s \"$ARGUS_TEST\""),
            [("ARGUS_TEST".into(), "watching".into())],
        ))
        .unwrap();
        assert_eq!(output.stdout, b"watching");
    }

    #[test]
    fn joins_lines_split_across_writes() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let output = block_on(run_lines(
            "/bin/sh",
            sh("printf on; sleep 0.2; printf 'e\\ntwo\\n\\nlast'"),
            [],
            {
                let lines = lines.clone();
                move |line| lines.lock().unwrap().push(line)
            },
        ))
        .unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(*lines.lock().unwrap(), ["one", "two", "", "last"]);
    }

    #[test]
    fn delivers_lines_before_exit_and_dropping_kills_the_process() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let start = Instant::now();
        let running = run_lines("/bin/sh", sh("echo $$; exec sleep 30"), [], move |line| {
            sender.send(line).unwrap();
        });
        // Run the process until it prints its pid, then drop it.
        let pid = block_on(async {
            let wait_for_pid = async {
                loop {
                    if let Ok(pid) = receiver.try_recv() {
                        return pid;
                    }
                    async_io::Timer::after(Duration::from_millis(20)).await;
                }
            };
            match futures::future::select(Box::pin(running), Box::pin(wait_for_pid)).await {
                Either::Right((pid, running)) => {
                    drop(running);
                    pid
                }
                Either::Left(_) => panic!("sleep exited early"),
            }
        });
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            !std::process::Command::new("kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        });
        assert!(gone, "process {pid} is still running");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn missing_executable_is_an_error() {
        assert!(block_on(run("/nonexistent", Vec::<&str>::new(), [])).is_err());
    }

    #[test]
    fn signal_is_reported_as_128_plus_signal() {
        let output = block_on(run("/bin/sh", sh("kill -TERM $$"), [])).unwrap();
        assert_eq!(output.status, 128 + 15);
    }
}
