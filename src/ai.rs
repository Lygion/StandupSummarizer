//! Rewriting the standup with an AI you already have, at no extra cost:
//!   1. Claude Code (`claude -p`), which uses your Claude subscription
//!   2. Codex CLI (`codex exec`), which uses your ChatGPT subscription
//!   3. Ollama, a free model running on this PC
//! If none is installed, the app falls back to "Copy AI prompt".

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const OLLAMA: &str = "http://127.0.0.1:11434";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    ClaudeCode(PathBuf),
    Codex(PathBuf),
    Ollama(String),
}

impl Backend {
    pub fn id(&self) -> String {
        match self {
            Backend::ClaudeCode(_) => "claude".into(),
            Backend::Codex(_) => "codex".into(),
            Backend::Ollama(m) => format!("ollama:{m}"),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Backend::ClaudeCode(_) => "Claude (Claude Code, your subscription)".into(),
            Backend::Codex(_) => "ChatGPT (Codex CLI, your subscription)".into(),
            Backend::Ollama(m) => format!("Ollama · {m} (free, on this PC)"),
        }
    }
}

/// Look for each tool. `claude_path` / `codex_path` are manual overrides from the settings.
/// Returns what was found and the folders that were searched (shown in the app for troubleshooting).
pub async fn detect(claude_path: &str, codex_path: &str) -> (Vec<Backend>, Vec<String>) {
    let (claude_path, codex_path) = (claude_path.to_string(), codex_path.to_string());
    // Searching and test-running `--version` blocks, so do it off the async threads.
    let (mut found, searched) =
        tokio::task::spawn_blocking(move || find_clis(&claude_path, &codex_path))
            .await
            .unwrap_or_default();
    if let Ok(models) = ollama_models().await {
        found.extend(models.into_iter().map(Backend::Ollama));
    }
    (found, searched)
}

fn find_clis(claude_path: &str, codex_path: &str) -> (Vec<Backend>, Vec<String>) {
    let dirs = search_dirs();
    let mut searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    let mut found = Vec::new();
    let mut claude = candidates("claude", &dirs);
    if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
        // Claude desktop keeps its own copy of Claude Code: %APPDATA%\Claude\claude-code\<version>\claude.exe
        let d = roaming.join("Claude").join("claude-code");
        searched.push(format!("{} (and sub-folders)", d.display()));
        claude.extend(find_recursive(&d, 3, |n| n == "claude.exe"));
    }
    let mut codex = candidates("codex", &dirs);
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        // Codex desktop app ships the CLI: %LOCALAPPDATA%\OpenAI\Codex\bin\codex*.exe
        let d = local.join("OpenAI").join("Codex").join("bin");
        searched.push(format!("{} (and sub-folders)", d.display()));
        codex.extend(find_recursive(&d, 3, |n| {
            n.starts_with("codex") && n.ends_with(".exe")
        }));
    }
    if let Some(p) = manual(claude_path).or_else(|| first_working(claude, "claude code")) {
        found.push(Backend::ClaudeCode(p));
    }
    if let Some(p) = manual(codex_path).or_else(|| first_working(codex, "codex")) {
        found.push(Backend::Codex(p));
    }
    (found, searched)
}

fn manual(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path.trim().trim_matches('"'));
    (!path.trim().is_empty() && p.is_file()).then_some(p)
}

/// Every folder an install of Claude Code or Codex is likely to be in.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    // PATH as saved in the registry: picks up tools installed after this app (or Explorer) started.
    dirs.extend(registry_path());
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if let Some(home) = dirs::home_dir() {
        for sub in [
            ".local/bin",
            ".claude/local",
            ".claude/bin",
            ".codex/bin",
            ".cargo/bin",
            ".bun/bin",
            ".volta/bin",
            "scoop/shims",
            ".npm-global",
            ".npm-global/bin",
        ] {
            dirs.push(home.join(sub));
        }
    }
    if let Some(roaming) = env("APPDATA") {
        dirs.push(roaming.join("npm"));
    }
    if let Some(local) = env("LOCALAPPDATA") {
        dirs.push(local.join("OpenAI").join("Codex").join("bin"));
        dirs.push(local.join("Programs").join("claude"));
        dirs.push(local.join("Programs").join("codex"));
        dirs.push(local.join("Microsoft").join("WindowsApps"));
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
        dirs.push(local.join("pnpm"));
        dirs.push(local.join("Volta").join("bin"));
    }
    for k in ["ProgramFiles", "ProgramW6432"] {
        if let Some(pf) = env(k) {
            dirs.push(pf.join("nodejs"));
        }
    }
    if let Some(nvm) = env("NVM_SYMLINK") {
        dirs.push(nvm);
    }
    if let Some(prefix) = npm_prefix() {
        dirs.push(prefix.join("bin"));
        dirs.push(prefix);
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| !d.as_os_str().is_empty() && seen.insert(d.to_string_lossy().to_lowercase()));
    dirs
}

/// Files under `dir` (up to `depth` levels) whose lower-case name matches, newest first.
fn find_recursive(dir: &Path, depth: usize, matches: impl Fn(&str) -> bool + Copy) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries.reverse();
    for p in entries {
        if p.is_dir() {
            if depth > 0 {
                out.extend(find_recursive(&p, depth - 1, matches));
            }
        } else if p
            .file_name()
            .map(|n| matches(&n.to_string_lossy().to_lowercase()))
            .unwrap_or(false)
        {
            out.push(p);
        }
    }
    out
}

/// Every `name.exe` / `name.cmd` in the folders, in search order.
fn candidates(name: &str, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let mut out = Vec::new();
    for d in dirs {
        for ext in exts {
            let p = d.join(format!("{name}{ext}"));
            // App-execution aliases (WindowsApps) are reparse points: exists() can be false,
            // but symlink_metadata still works.
            if p.is_file() || std::fs::symlink_metadata(&p).is_ok() {
                out.push(p);
            }
        }
    }
    out
}

/// The first candidate whose `--version` output mentions `expect` (so we never launch a
/// desktop app by mistake, and skip broken installs).
fn first_working(cands: Vec<PathBuf>, expect: &str) -> Option<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    cands
        .into_iter()
        .filter(|p| seen.insert(p.to_string_lossy().to_lowercase()))
        .find(|p| version_ok(p, expect))
}

fn version_ok(program: &Path, expect: &str) -> bool {
    let is_script = program
        .extension()
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);
    let mut cmd = if is_script {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg(program);
        c
    } else {
        std::process::Command::new(program)
    };
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    // Give it 10 seconds; anything slower (or a GUI that never exits) is not what we want.
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                return false;
            }
        }
    }
    let Ok(out) = child.wait_with_output() else {
        return false;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    let first = expect.split(' ').next().unwrap_or(expect);
    out.status.success() && (text.contains(expect) || text.contains(first))
}

#[cfg(windows)]
fn registry_path() -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut out = Vec::new();
    let keys = [
        (HKEY_CURRENT_USER, "Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ];
    for (root, sub) in keys {
        if let Ok(k) = RegKey::predef(root).open_subkey(sub) {
            if let Ok(v) = k.get_value::<String, _>("Path") {
                out.extend(
                    v.split(';')
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| PathBuf::from(expand_env(s.trim()))),
                );
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn registry_path() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg_attr(not(windows), allow(dead_code))]
/// Expand %VAR% references.
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&format!("%{name}%")),
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where `npm install -g` puts commands, if npm is installed (handles custom prefixes).
fn npm_prefix() -> Option<PathBuf> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "npm", "prefix", "-g"]);
        c
    } else {
        let mut c = std::process::Command::new("npm");
        c.args(["prefix", "-g"]);
        c
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !p.is_empty()).then(|| PathBuf::from(p))
}

async fn ollama_models() -> Result<Vec<String>> {
    let v: Value = reqwest::Client::new()
        .get(format!("{OLLAMA}/api/tags"))
        .timeout(Duration::from_millis(800))
        .send()
        .await?
        .json()
        .await?;
    Ok(v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["name"].as_str().map(str::to_string))
        .collect())
}

/// Build a command; `.cmd`/`.bat` shims (npm installs) have to go through cmd.exe on Windows.
fn command(program: &Path) -> Command {
    let is_script = program
        .extension()
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);
    let mut cmd = if is_script {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(program);
        c
    } else {
        Command::new(program)
    };
    #[cfg(windows)]
    {
        // Don't flash a console window.
        cmd.creation_flags(0x0800_0000);
    }
    // Always run in the same dedicated folder so every rewrite is grouped under one
    // project in Claude Code / Codex, away from your real projects.
    cmd.current_dir(work_dir());
    cmd.kill_on_drop(true);
    cmd
}

/// %LOCALAPPDATA%\Standup Summary\ai (falls back to the temp folder).
pub fn work_dir() -> PathBuf {
    let dir = dirs::data_local_dir()
        .map(|d| d.join("Standup Summary").join("ai"))
        .unwrap_or_else(std::env::temp_dir);
    if std::fs::create_dir_all(&dir).is_ok() {
        dir
    } else {
        std::env::temp_dir()
    }
}

async fn run_with_stdin(mut cmd: Command, input: &str) -> Result<(String, String)> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("could not start the AI tool")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes()).await?;
        drop(stdin);
    }
    let out = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
        .await
        .context("the AI tool took longer than 5 minutes")??;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        let detail = if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        };
        bail!("{}", last_lines(detail, 6));
    }
    Ok((stdout, stderr))
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.trim().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Send the prompt and return the rewritten Discord message (full-message prompts).
pub async fn rewrite(backend: &Backend, prompt: &str) -> Result<String> {
    let msg = extract_message(&complete(backend, prompt, false).await?);
    if msg.is_empty() {
        bail!("the AI returned an empty reply");
    }
    Ok(msg)
}

/// Send a prompt and return the AI's raw reply. `fast` asks Codex for ChatGPT's faster
/// (priority) tier, which can use more of your plan's allowance.
pub async fn complete(backend: &Backend, prompt: &str, fast: bool) -> Result<String> {
    let reply = match backend {
        Backend::ClaudeCode(path) => {
            // Fast settings: low effort, no tools, no MCP servers, skills or saved history.
            // Older Claude Code versions may not know some flags, so retry with the basics.
            const BASE: &[&str] = &[
                "-p",
                "--tools",
                "",
                "--no-session-persistence",
                "--output-format",
                "text",
            ];
            const FAST: &[&str] = &[
                "--effort",
                "low",
                "--strict-mcp-config",
                "--disable-slash-commands",
            ];
            let mut quick = command(path);
            quick.args(BASE).args(FAST);
            match run_with_stdin(quick, prompt).await {
                Ok((out, _)) => out,
                Err(_) => {
                    let mut cmd = command(path);
                    cmd.args(BASE);
                    run_with_stdin(cmd, prompt)
                        .await
                        .context("Claude Code failed (is it signed in? open Claude Code once and sign in)")?
                        .0
                }
            }
        }
        Backend::Codex(path) => {
            // Measured on a real Windows PC: low effort is the lowest the default model accepts, other
            // models weren't faster, and Codex waits ~1.5 s after answering before it exits.
            // So: low effort, skip the user config (plugins/MCP; auth still works), and read the
            // JSON event stream so we can return the moment the turn completes.
            let mut args: Vec<&str> = vec![
                "exec",
                "--skip-git-repo-check",
                "--ephemeral",
                "-s",
                "read-only",
                "-c",
                "model_reasoning_effort=\"low\"",
                "--ignore-user-config",
            ];
            if fast {
                args.extend(["-c", "service_tier=\"fast\""]);
            }
            match codex_json(path, &args, prompt).await {
                Ok(text) => text,
                Err(first) => {
                    // Older/newer Codex that doesn't accept one of the options: plain run.
                    let out_file =
                        work_dir().join(format!("standup-codex-{}.txt", std::process::id()));
                    let mut cmd = command(path);
                    cmd.args([
                        "exec",
                        "--skip-git-repo-check",
                        "--ephemeral",
                        "-s",
                        "read-only",
                        "-o",
                    ])
                    .arg(&out_file)
                    .arg("-");
                    let (stdout, _) = run_with_stdin(cmd, prompt).await.with_context(|| {
                        format!("Codex failed (is it signed in? open Codex once and sign in). First try: {first:#}")
                    })?;
                    let text = std::fs::read_to_string(&out_file).unwrap_or(stdout);
                    let _ = std::fs::remove_file(&out_file);
                    text
                }
            }
        }
        Backend::Ollama(model) => {
            let v: Value = reqwest::Client::new()
                .post(format!("{OLLAMA}/api/generate"))
                .timeout(Duration::from_secs(600))
                .json(&json!({ "model": model, "prompt": prompt, "stream": false }))
                .send()
                .await
                .context("could not reach Ollama")?
                .error_for_status()
                .context("Ollama request failed")?
                .json()
                .await?;
            v["response"].as_str().unwrap_or_default().to_string()
        }
    };
    if reply.trim().is_empty() {
        bail!("the AI returned an empty reply");
    }
    Ok(reply)
}

/// Run `codex exec --json …` and return the final agent message as soon as the turn completes,
/// without waiting for Codex to shut down.
async fn codex_json(path: &Path, args: &[&str], prompt: &str) -> Result<String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut cmd = command(path);
    cmd.args(args).arg("--json").arg("-");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("could not start Codex")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
    }
    let stdout = child.stdout.take().context("no output from Codex")?;
    let stderr = child.stderr.take();
    let mut lines = BufReader::new(stdout).lines();
    let mut answer: Option<String> = None;
    let mut error: Option<String> = None;

    let read = async {
        while let Some(line) = lines.next_line().await? {
            let Ok(ev) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match ev["type"].as_str().unwrap_or("") {
                "item.completed" => {
                    let item = &ev["item"];
                    let kind = item["type"].as_str().unwrap_or("");
                    if kind == "agent_message" || kind == "assistant_message" {
                        if let Some(t) = item["text"].as_str() {
                            answer = Some(t.to_string());
                        }
                    }
                }
                "turn.completed" => break,
                "turn.failed" => {
                    error = Some(
                        ev["error"]["message"]
                            .as_str()
                            .unwrap_or("turn failed")
                            .to_string(),
                    );
                    break;
                }
                "error" => {
                    error = Some(ev["message"].as_str().unwrap_or("error").to_string());
                }
                _ => {}
            }
        }
        anyhow::Ok(())
    };
    let res = tokio::time::timeout(Duration::from_secs(300), read).await;
    // We have what we need; don't wait for Codex to tidy up.
    let _ = child.start_kill();
    res.context("Codex took longer than 5 minutes")??;
    if let Some(a) = answer {
        return Ok(a);
    }
    let mut err_text = String::new();
    if let Some(mut e) = stderr {
        use tokio::io::AsyncReadExt;
        let _ = tokio::time::timeout(Duration::from_secs(2), e.read_to_string(&mut err_text)).await;
    }
    bail!(
        "{}",
        error
            .unwrap_or_else(|| last_lines(&err_text, 6))
            .trim()
            .to_string()
    )
}

/// The prompt asks for the message in a code block; take what's inside it.
pub fn extract_message(reply: &str) -> String {
    // Some local models write their reasoning in <think> tags first.
    let reply = match reply.rfind("</think>") {
        Some(i) => &reply[i + 8..],
        None => reply,
    };
    if let Some(start) = reply.find("```") {
        let after = &reply[start + 3..];
        let after = match after.find('\n') {
            Some(nl) if !after[..nl].contains(' ') => &after[nl + 1..],
            _ => after,
        };
        if let Some(end) = after.find("```") {
            return after[..end].trim().to_string();
        }
    }
    reply.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_expansion() {
        unsafe { std::env::set_var("STANDUP_TEST_X", "C:\\x") };
        assert_eq!(
            expand_env("%STANDUP_TEST_X%\\bin;%NOPE_NOT_SET%"),
            "C:\\x\\bin;%NOPE_NOT_SET%"
        );
    }

    #[test]
    fn code_block() {
        assert_eq!(
            extract_message("Here:\n```\n- a\n  - b\n```\nDone"),
            "- a\n  - b"
        );
        assert_eq!(extract_message("```markdown\n- a\n```"), "- a");
        assert_eq!(extract_message("<think>hmm ```x```</think>\n- a"), "- a");
        assert_eq!(extract_message("- a"), "- a");
    }
}

#[cfg(all(test, unix))]
mod detect_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn finds_working_cli_and_skips_impostor() {
        let root = std::env::temp_dir().join(format!("standup-detect-{}", std::process::id()));
        let bad = root.join("bad");
        let good = root.join("Codex/bin/v2");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::create_dir_all(&good).unwrap();
        let write = |p: &Path, body: &str| {
            std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write(&bad.join("codex"), "echo something else");
        write(&good.join("codex-x86_64.exe"), "echo codex-cli 0.179.0");
        let mut c = candidates("codex", &[bad.clone()]);
        c.extend(find_recursive(&root.join("Codex/bin"), 3, |n| {
            n.starts_with("codex") && n.ends_with(".exe")
        }));
        assert_eq!(c.len(), 2);
        assert_eq!(
            first_working(c, "codex"),
            Some(good.join("codex-x86_64.exe"))
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
