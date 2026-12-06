//! Running scripts on hosts with the system's OpenSSH client.

mod client;
pub mod process;

pub use client::{ScriptRunner, SshClient, SshError, line_stream};
