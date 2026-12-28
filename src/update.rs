//! Self-update from GitHub Releases, the same way Rust Browser does it.
//!
//! On start (and every few hours while open) the app asks
//! `api.github.com/repos/<repo>/releases/latest`. Only published (non-draft,
//! non-prerelease) releases are returned there, so nothing reaches anyone until
//! a release is published on purpose. If it's newer than this build and carries
//! `standup-summary.exe` with a SHA-256 (GitHub's asset digest or a
//! `standup-summary.exe.sha256` file), the top bar offers "Update to vX".
//!
//! Installing: download next to the running exe, verify the hash, rename the
//! running exe to `standup-summary.exe.old` (Windows allows renaming a running
//! exe), move the new one into place and restart. `standup-cli.exe` is updated
//! the same way when the release carries it. The `.old` files are deleted on the
//! next start.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

/// Windows release assets the updater installs.
pub const APP_ASSET: &str = "standup-summary.exe";
pub const CLI_ASSET: &str = "standup-cli.exe";

/// GitHub repo to update from, "owner/name". Can be overridden at build time with
/// `STANDUP_UPDATE_REPO=owner/name` and in config.toml (`update_repo`).
pub const DEFAULT_REPO: &str = match option_env!("STANDUP_UPDATE_REPO") {
    Some(r) => r,
    None => "Lygion/StandupSummarizer",
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// GitHub's own checksum of the uploaded file, "sha256:<hex>".
    #[serde(default)]
    digest: Option<String>,
}

/// One file to download and check.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub url: String,
    /// Expected SHA-256 (lowercase hex), if GitHub provided it.
    pub sha256: Option<String>,
    /// URL of a "<asset>.sha256" file, used if GitHub gave no digest.
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Available {
    pub version: String,
    pub app: File,
    /// The command-line tool, if the release has it (with a checksum).
    pub cli: Option<File>,
    /// What changed (from the release's CHANGELOG.md, or the release notes).
    pub notes: String,
}

/// Parse "v1.2.3" / "1.2.3" into numbers. Pre-release suffixes are ignored.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>());
    let major = it.next()?.ok()?;
    let minor = it.next().unwrap_or(Ok(0)).ok()?;
    let patch = it.next().unwrap_or(Ok(0)).ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn file(r: &Release, asset: &str) -> Option<File> {
    let a = r
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(asset))?;
    let sha_name = format!("{asset}.sha256");
    let sha256_url = r
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&sha_name))
        .map(|a| a.browser_download_url.clone());
    let sha256 = a
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    // Refuse a file we can't verify.
    if sha256.is_none() && sha256_url.is_none() {
        return None;
    }
    Some(File {
        url: a.browser_download_url.clone(),
        sha256,
        sha256_url,
    })
}

/// Given the JSON of `releases/latest`, return the update to install, if the
/// release is newer than `current` and carries the app with a checksum.
pub fn pick_update(release_json: &str, current: &str) -> Option<Available> {
    let r: Release = serde_json::from_str(release_json).ok()?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, current) {
        return None;
    }
    Some(Available {
        version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
        app: file(&r, APP_ASSET)?,
        cli: file(&r, CLI_ASSET),
        notes: r
            .body
            .clone()
            .unwrap_or_default()
            .chars()
            .take(20_000)
            .collect(),
    })
}

/// First 64-hex-digit token of a `.sha256` file ("<hex>  standup-summary.exe").
pub fn parse_sha256_file(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?;
    (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
}

/// Every CHANGELOG.md section newer than `old` up to and including `new`,
/// newest first, with their `## version` headings. If `old` can't be read,
/// only `new`'s section is given.
pub fn changelog_between(md: &str, old: &str, new: &str) -> String {
    let (Some(newv), oldv) = (parse_version(new), parse_version(old)) else {
        return String::new();
    };
    let mut out: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let v = parse_version(h.split_whitespace().next().unwrap_or(""));
            inside = v.is_some_and(|v| {
                v <= newv
                    && match oldv {
                        Some(o) => v > o,
                        None => v == newv,
                    }
            });
        }
        if inside {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
}

/// This build's own changelog, for "What's new" after an update.
pub const CHANGELOG: &str = include_str!("../CHANGELOG.md");

// ---------- network ----------

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(format!("standup-summary/{CURRENT}"))
        .timeout(Duration::from_secs(120))
        .build()?)
}

async fn fetch(url: &str) -> Result<Vec<u8>> {
    if let Some(path) = url.strip_prefix("file://") {
        return Ok(std::fs::read(path)?);
    }
    let res = client()?
        .get(url)
        .send()
        .await
        .context("could not reach GitHub")?;
    let res = res.error_for_status()?;
    Ok(res.bytes().await?.to_vec())
}

/// Ask GitHub for the latest published release. `Ok(None)` = up to date.
pub async fn check(repo: &str) -> Result<Option<Available>> {
    let repo = repo.trim();
    if repo.is_empty() || !repo.contains('/') {
        bail!("no update repository configured");
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let res = client()?
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("could not reach GitHub")?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None); // no published release yet
    }
    let body = res.error_for_status()?.text().await?;
    let mut found = pick_update(&body, CURRENT);
    // Show every version's notes between this one and the new one, from the
    // CHANGELOG.md attached to the release.
    if let Some(a) = found.as_mut() {
        let url = format!(
            "https://github.com/{repo}/releases/download/v{}/CHANGELOG.md",
            a.version
        );
        if let Ok(md) = fetch(&url).await {
            let range = changelog_between(&String::from_utf8_lossy(&md), CURRENT, &a.version);
            if !range.is_empty() {
                a.notes = range;
            }
        }
    }
    Ok(found)
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Download and verify one file. Returns its bytes.
async fn download_verified(f: &File) -> Result<Vec<u8>> {
    let expected = match &f.sha256 {
        Some(h) => h.clone(),
        None => {
            let url = f.sha256_url.as_deref().context("release has no checksum")?;
            let text = fetch(url)
                .await
                .context("could not download the checksum")?;
            parse_sha256_file(&String::from_utf8_lossy(&text))
                .context("checksum file is not valid")?
        }
    };
    let bytes = fetch(&f.url).await.context("download failed")?;
    if hex(&bytes) != expected {
        bail!("checksum mismatch: the download was not installed");
    }
    Ok(bytes)
}

/// Put verified bytes in place of `exe`, keeping the old one as `<exe>.old`.
fn swap_in(bytes: &[u8], exe: &Path) -> Result<()> {
    let tmp = exe.with_extension("download");
    std::fs::write(&tmp, bytes).context("could not save the download")?;
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    if exe.exists() {
        if let Err(e) = std::fs::rename(exe, &old) {
            let _ = std::fs::remove_file(&tmp);
            bail!("could not move the old version aside: {e}");
        }
    }
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::rename(&old, exe); // put the old one back
        let _ = std::fs::remove_file(&tmp);
        bail!("could not install: {e}");
    }
    Ok(())
}

/// Download, verify and swap in the new app (and command-line tool, if it sits
/// next to the app). Nothing is replaced unless every download checks out.
/// On success the running exe has been replaced and the caller restarts.
pub async fn install(a: &Available, exe: &Path) -> Result<()> {
    let app = download_verified(&a.app).await?;
    let cli_path = exe.with_file_name(CLI_ASSET);
    let cli = match (&a.cli, cli_path.exists()) {
        (Some(f), true) => Some(download_verified(f).await?),
        _ => None,
    };
    swap_in(&app, exe)?;
    if let Some(bytes) = cli {
        // The app is already updated; an old command-line tool is not worth failing over.
        let _ = swap_in(&bytes, &cli_path);
    }
    Ok(())
}

/// Remove what a previous update left behind.
pub fn cleanup(exe: &Path) {
    for p in [exe.to_path_buf(), exe.with_file_name(CLI_ASSET)] {
        let _ = std::fs::remove_file(p.with_extension("exe.old"));
        let _ = std::fs::remove_file(p.with_extension("download"));
    }
}

/// After a self-update, keep the version shown in Settings > Apps in step with
/// the running exe. Only for installed copies (the installer leaves
/// `Uninstall.exe` next to the exe).
#[cfg(windows)]
pub fn sync_installed_version(exe: &Path) {
    let Some(dir) = exe.parent() else { return };
    if !dir.join("Uninstall.exe").exists() {
        return;
    }
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\StandupSummary";
    if let Ok(k) =
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE)
    {
        let _ = k.set_value("DisplayVersion", &CURRENT);
        let _ = k.set_value("DisplayName", &APP_NAME);
    }
    rename_shortcuts();
}

/// The app's name, shown in the window title, shortcuts and Settings > Apps.
pub const APP_NAME: &str = "Kanban Tools";

/// After the rename, an updated copy still has the installer's old shortcut names.
/// Rename them (the shortcuts keep pointing at the same exe).
#[cfg(windows)]
fn rename_shortcuts() {
    const OLD_NAME: &str = "Standup Summary";
    if let Some(programs) =
        dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs"))
    {
        let old_dir = programs.join(OLD_NAME);
        if old_dir.is_dir() {
            let new_dir = programs.join(APP_NAME);
            let _ = std::fs::create_dir_all(&new_dir);
            let _ = std::fs::rename(
                old_dir.join(format!("{OLD_NAME}.lnk")),
                new_dir.join(format!("{APP_NAME}.lnk")),
            );
            let _ = std::fs::rename(
                old_dir.join(format!("Uninstall {OLD_NAME}.lnk")),
                new_dir.join(format!("Uninstall {APP_NAME}.lnk")),
            );
            let _ = std::fs::remove_dir(&old_dir);
        }
    }
    if let Some(desk) = dirs::desktop_dir() {
        let old = desk.join(format!("{OLD_NAME}.lnk"));
        if old.exists() {
            let _ = std::fs::rename(&old, desk.join(format!("{APP_NAME}.lnk")));
        }
    }
}

#[cfg(not(windows))]
pub fn sync_installed_version(_exe: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, extra: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"body":"Faster AI","assets":[
              {{"name":"standup-summary.exe","browser_download_url":"https://github.com/o/r/releases/download/{tag}/standup-summary.exe"{extra}}},
              {{"name":"standup-summary.exe.sha256","browser_download_url":"https://github.com/o/r/releases/download/{tag}/standup-summary.exe.sha256"}},
              {{"name":"standup-cli.exe","browser_download_url":"https://github.com/o/r/releases/download/{tag}/standup-cli.exe"}}]}}"#
        )
    }

    #[test]
    fn versions() {
        assert!(is_newer("v1.9.0", "1.8.0"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("v1.8.0", "1.8.0"));
        assert!(!is_newer("v1.7.9", "1.8.0"));
        assert!(!is_newer("garbage", "1.8.0"));
        assert_eq!(parse_version("v1.2.3-beta"), Some((1, 2, 3)));
    }

    #[test]
    fn picks_newer_release() {
        let d = format!(r#","digest":"sha256:{}""#, "AB".repeat(32));
        let a = pick_update(&rel("v9.0.0", &d), "1.8.0").unwrap();
        assert_eq!(a.version, "9.0.0");
        assert_eq!(a.app.sha256.as_deref(), Some("ab".repeat(32).as_str()));
        // The CLI has neither a digest nor a .sha256 file, so it's skipped.
        assert!(a.cli.is_none());
        assert!(pick_update(&rel("v1.8.0", &d), "1.8.0").is_none());
        let draft = rel("v9.0.0", &d).replace(r#""draft":false"#, r#""draft":true"#);
        assert!(pick_update(&draft, "1.8.0").is_none());
    }

    #[test]
    fn needs_a_checksum() {
        let a = pick_update(&rel("v9.0.0", ""), "1.8.0").unwrap();
        assert!(a.app.sha256.is_none() && a.app.sha256_url.is_some());
        let none = r#"{"tag_name":"v9.0.0","assets":[{"name":"standup-summary.exe","browser_download_url":"https://x/s.exe"}]}"#;
        assert!(pick_update(none, "1.8.0").is_none());
        assert_eq!(
            parse_sha256_file(&format!("{}  standup-summary.exe\n", "C".repeat(64))),
            Some("c".repeat(64))
        );
    }

    #[test]
    fn changelog_range() {
        let md = "# C\n\n## 1.10.0 - x\n- ten\n\n## 1.9.0 - x\n- nine\n\n## 1.8.0\n- eight\n";
        let r = changelog_between(md, "1.8.0", "1.10.0");
        assert!(r.starts_with("## 1.10.0") && r.contains("- nine") && !r.contains("eight"));
        assert_eq!(changelog_between(md, "?", "1.9.0"), "## 1.9.0 - x\n- nine");
        assert!(
            !changelog_between(CHANGELOG, "0.0.1", CURRENT).is_empty(),
            "CHANGELOG.md needs a section for this version"
        );
    }

    fn setup(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, String) {
        let d = std::env::temp_dir().join(format!("standup-upd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app")).unwrap();
        let exe = d.join("app/standup-summary.exe");
        std::fs::write(&exe, b"old build").unwrap();
        let new = d.join("new.exe");
        std::fs::write(&new, b"new build").unwrap();
        (exe, new, hex(b"new build"))
    }

    fn avail(new: &Path, sha256: Option<String>, sha256_url: Option<String>) -> Available {
        Available {
            version: "9.9.9".into(),
            app: File {
                url: format!("file://{}", new.display()),
                sha256,
                sha256_url,
            },
            cli: None,
            notes: String::new(),
        }
    }

    #[tokio::test]
    async fn installs_verified_update_and_cleans_up() {
        let (exe, new, hash) = setup("ok");
        install(&avail(&new, Some(hash), None), &exe).await.unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new build");
        assert_eq!(
            std::fs::read(exe.with_extension("exe.old")).unwrap(),
            b"old build"
        );
        cleanup(&exe);
        assert!(!exe.with_extension("exe.old").exists());
    }

    #[tokio::test]
    async fn refuses_tampered_download() {
        let (exe, new, _) = setup("bad");
        let err = install(&avail(&new, Some("0".repeat(64)), None), &exe)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("checksum"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old build");
        assert!(!exe.with_extension("download").exists());
    }

    #[tokio::test]
    async fn uses_sha256_file_when_no_digest() {
        let (exe, new, hash) = setup("file");
        let sha = new.with_extension("exe.sha256");
        std::fs::write(&sha, format!("{hash}  standup-summary.exe\n")).unwrap();
        install(
            &avail(&new, None, Some(format!("file://{}", sha.display()))),
            &exe,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new build");
    }
}
