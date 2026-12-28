//! Settings file and the saved login token.
//!
//! Windows: %APPDATA%\standup-summary\config.toml
//! macOS:   ~/Library/Application Support/standup-summary/config.toml
//! Linux:   ~/.config/standup-summary/config.toml

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Tidy a Kanban address the user typed: add https:// if missing, drop a trailing slash.
pub fn normalize_base_url(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() || s.starts_with("http://") || s.starts_with("https://") {
        s.to_string()
    } else {
        format!("https://{s}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Address of the Kanban site (asked for on first sign-in).
    pub base_url: String,
    /// Your Kanban username (the password is never stored here).
    pub username: Option<String>,
    /// Boards to read tickets from (matched by name, case-insensitive). Picked in the app.
    pub boards: Vec<String>,
    /// Which AI the "Rewrite with AI" button uses: "claude", "codex" or "ollama:<model>".
    /// Empty = the first one found.
    pub ai_backend: String,
    /// Optional ChatGPT Project link (https://chatgpt.com/g/g-p-…/project) for "Open in ChatGPT".
    pub chatgpt_project_url: String,
    /// Optional Claude Project link (https://claude.ai/project/…) for "Open in Claude".
    pub claude_project_url: String,
    /// Manual location of claude.exe if it isn't found automatically.
    pub claude_path: String,
    /// Manual location of codex.exe if it isn't found automatically.
    pub codex_path: String,
    /// Discord Nitro allows 4000-character messages instead of 2000.
    pub nitro: bool,
    /// Ask ChatGPT (Codex) for its faster priority tier. Quicker, but uses your plan's limits faster.
    pub ai_fast: bool,
    /// Look for a newer version on GitHub when the app opens.
    pub check_for_updates: bool,
    /// GitHub repo to update from ("owner/name"). Empty = the one this build came from.
    pub update_repo: String,
    /// The version that ran last time, to show "What's new" once after an update.
    pub last_version: String,
    /// Which tab was open when the app was last closed: "standup", "timesheet" or "" (none).
    pub tab: String,
    /// Boards the Timesheet Tracker reads (empty = the same as Standup Summary).
    pub timesheet_boards: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            username: None,
            boards: Vec::new(),
            ai_backend: String::new(),
            chatgpt_project_url: String::new(),
            claude_project_url: String::new(),
            claude_path: String::new(),
            codex_path: String::new(),
            nitro: false,
            ai_fast: false,
            check_for_updates: true,
            update_repo: String::new(),
            last_version: String::new(),
            tab: "standup".into(),
            timesheet_boards: Vec::new(),
        }
    }
}

pub fn dir() -> Result<PathBuf> {
    let d = dirs::config_dir()
        .context("could not find your settings folder")?
        .join("standup-summary");
    fs::create_dir_all(&d)?;
    Ok(d)
}

pub fn config_path() -> Result<PathBuf> {
    Ok(dir()?.join("config.toml"))
}

fn token_path() -> Result<PathBuf> {
    Ok(dir()?.join("token"))
}

impl Config {
    pub fn load() -> Result<Self> {
        let p = config_path()?;
        if !p.exists() {
            let c = Config::default();
            c.save()?;
            return Ok(c);
        }
        let text = fs::read_to_string(&p)?;
        toml::from_str(&text).with_context(|| format!("could not read {}", p.display()))
    }

    pub fn save(&self) -> Result<()> {
        fs::write(config_path()?, toml::to_string_pretty(self)?)?;
        Ok(())
    }
}

pub fn load_token() -> Option<String> {
    let t = fs::read_to_string(token_path().ok()?).ok()?;
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

pub fn save_token(token: &str) -> Result<()> {
    let p = token_path()?;
    fs::write(&p, token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn clear_token() -> Result<()> {
    let p = token_path()?;
    if p.exists() {
        fs::remove_file(p)?;
    }
    Ok(())
}
