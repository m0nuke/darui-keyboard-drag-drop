//! Persistent state (stage + history) and config. No daemon: plain files.
use std::{fs, path::PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default)]
pub struct State {
    pub stage: Vec<PathBuf>,
    /// newest first
    pub history: Vec<Vec<PathBuf>>,
}

#[derive(Deserialize)]
#[serde(default)]
pub struct Config {
    pub history_limit: usize,
    pub notify: bool,
    pub include_git: bool,
    pub restore_clipboard: bool,
}
impl Default for Config {
    fn default() -> Self { Config { history_limit: 3, notify: false, include_git: false, restore_clipboard: true } }
}

fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| home().join(fallback))
}
fn state_path() -> PathBuf { xdg("XDG_STATE_HOME", ".local/state").join("darui/state.json") }
pub fn clips_dir() -> PathBuf { xdg("XDG_STATE_HOME", ".local/state").join("darui/clips") }
pub fn config_path() -> PathBuf { xdg("XDG_CONFIG_HOME", ".config").join("darui/config.toml") }

impl State {
    pub fn load() -> State {
        fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<()> {
        let p = state_path();
        fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, p)?; // atomic
        Ok(())
    }
    pub fn push_history(&mut self, set: Vec<PathBuf>, limit: usize) {
        self.history.retain(|h| *h != set);
        self.history.insert(0, set);
        self.history.truncate(limit.max(1));
    }
}

impl Config {
    pub fn load() -> Config {
        match fs::read_to_string(config_path()) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                eprintln!("darui: bad config ({e}), using defaults");
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }
}
