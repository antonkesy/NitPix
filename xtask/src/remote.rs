//! Running commands on the Windows machine over OpenSSH.
//!
//! The remote login shell may be cmd.exe or PowerShell, so every command is a PowerShell script
//! passed with `-EncodedCommand` (base64 of UTF-16LE). That avoids quoting through two shells.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use crate::config::Windows;
use crate::tools::run;

/// Runs a PowerShell script on the remote machine. Its output streams to the terminal.
pub(crate) fn powershell(win: &Windows, script: &str) -> Result<()> {
    run(Command::new("ssh").arg(win.destination()).args([
        "powershell",
        "-NoProfile",
        "-NonInteractive",
        "-EncodedCommand",
        &encode_command(script),
    ]))
}

/// Copies local files into `remote_dir` (relative to the remote home).
pub(crate) fn upload(win: &Windows, files: &[&Path], remote_dir: &str) -> Result<()> {
    let mut scp = Command::new("scp");
    scp.arg("-q").args(files).arg(format!("{}:{remote_dir}/", win.destination()));
    run(&mut scp)
}

/// Copies `remote_path` (relative to the remote home) to `local`.
pub(crate) fn download(win: &Windows, remote_path: &str, local: &Path) -> Result<()> {
    run(Command::new("scp").arg("-q").arg(format!("{}:{remote_path}", win.destination())).arg(local))
}

/// Quotes a string as a PowerShell single-quoted literal.
pub(crate) fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn encode_command(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64(&bytes)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected, "{input:?}");
        }
    }

    #[test]
    fn encoded_command_is_utf16le() {
        // "a" in UTF-16LE is 61 00.
        assert_eq!(encode_command("a"), "YQA=");
    }

    #[test]
    fn ps_quote_escapes_single_quotes() {
        assert_eq!(ps_quote("it's"), "'it''s'");
    }
}
