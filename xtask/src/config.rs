//! `.cargo/xtask.toml`: per-developer settings, not committed.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub windows: Windows,
}

/// The Windows test machine, reached with the system `ssh` and `scp`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Windows {
    /// Host name or `~/.ssh/config` alias.
    pub host: String,
    /// SSH user; omit to use the default from `~/.ssh/config`.
    pub user: Option<String>,
    /// Directory for test runs, relative to the remote user's home.
    #[serde(default = "default_test_dir")]
    pub test_dir: String,
    /// Directory the deployed build is unpacked into, relative to the remote user's home.
    #[serde(default = "default_deploy_dir")]
    pub deploy_dir: String,
    /// The `cargo-nextest` executable on the remote machine.
    #[serde(default = "default_nextest")]
    pub nextest: String,
}

fn default_test_dir() -> String {
    "nitpix-test".into()
}

fn default_deploy_dir() -> String {
    "nitpix".into()
}

fn default_nextest() -> String {
    "cargo-nextest".into()
}

impl Windows {
    /// `user@host` or `host`, as `ssh` and `scp` expect.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }
}

pub fn load(workspace: &Path) -> Result<Config> {
    let path = workspace.join(".cargo/xtask.toml");
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!("could not read {} (copy .cargo/xtask.toml.example and fill in your Windows machine)", path.display())
    })?;
    toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_config_with_defaults() {
        let c: Config = toml::from_str("[windows]\nhost = \"winbox\"\n").unwrap();
        assert_eq!(c.windows.destination(), "winbox");
        assert_eq!(c.windows.test_dir, "nitpix-test");
        assert_eq!(c.windows.deploy_dir, "nitpix");
        assert_eq!(c.windows.nextest, "cargo-nextest");
    }

    #[test]
    fn parses_user_and_rejects_typos() {
        let c: Config = toml::from_str("[windows]\nhost = \"10.0.0.5\"\nuser = \"ak\"\n").unwrap();
        assert_eq!(c.windows.destination(), "ak@10.0.0.5");
        assert!(toml::from_str::<Config>("[windows]\nhots = \"x\"\n").is_err());
    }

    #[test]
    fn example_config_parses() {
        let text = include_str!("../../.cargo/xtask.toml.example");
        toml::from_str::<Config>(text).unwrap();
    }
}
