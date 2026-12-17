use crate::history::{Chat, sample};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn configured_command(executable: &Path, config_dir: &Path) -> Command {
    let mut command = Command::new(executable);
    if env::home_dir().is_some_and(|home| home.join(".claude") == config_dir) {
        command.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        command.env("CLAUDE_CONFIG_DIR", config_dir);
    }
    command
}

fn executable_candidates() -> Vec<PathBuf> {
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let mut candidates: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .map(|path| path.join(name))
        .collect();
    if let Some(home) = env::home_dir() {
        candidates.push(home.join(".local").join("bin").join(name));
    }
    #[cfg(windows)]
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        let directories = |path: PathBuf| {
            std::fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| entry.file_type().ok()?.is_dir().then(|| entry.path()))
                .collect::<Vec<_>>()
        };
        let mut bundled = Vec::new();
        for app in directories(PathBuf::from(local).join("Claude-Data")) {
            for version in directories(app.join("claude-code")) {
                let key: Vec<u32> = version
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .split('.')
                    .map(|part| part.parse().unwrap_or_default())
                    .collect();
                for build in directories(version) {
                    bundled.push((key.clone(), build.join(name)));
                }
            }
        }
        bundled.sort_unstable_by(|a, b| b.cmp(a));
        candidates.extend(bundled.into_iter().map(|(_, path)| path));
    }
    candidates.retain(|path| path.is_file());
    candidates
}

fn find_signed_in(config_dir: &Path) -> Result<PathBuf> {
    let candidates = executable_candidates();
    ensure!(
        !candidates.is_empty(),
        "Claude Code was not found; install it or pass --claude"
    );
    for path in &candidates {
        let status = configured_command(path, config_dir)
            .args(["auth", "status"])
            .stdin(Stdio::null())
            .output();
        if status.is_ok_and(|status| {
            status.status.success()
                && serde_json::from_slice::<Value>(&status.stdout)
                    .is_ok_and(|value| value["loggedIn"] == true)
        }) {
            return Ok(path.clone());
        }
    }
    bail!(
        "no signed-in Claude Code CLI found among {} executable(s); sign in with Claude Code or pass --claude to a configured CLI",
        candidates.len()
    )
}

pub fn send(
    chat: &Chat,
    config_dir: &Path,
    task: &str,
    executable: Option<PathBuf>,
    accept_edits: bool,
) -> Result<String> {
    ensure!(!task.trim().is_empty(), "handoff task is empty");
    let cwd = PathBuf::from(sample(chat)?.cwd);
    ensure!(
        cwd.is_absolute() && cwd.is_dir(),
        "Claude session {} has no usable recorded working directory: {}",
        chat.source.id,
        cwd.display()
    );
    let config_dir = std::path::absolute(config_dir)?;
    let executable = executable.or_else(|| env::var_os("CLAUDE_CHATS_CLAUDE").map(PathBuf::from));
    let executable = match executable {
        Some(path) => std::path::absolute(path)?,
        None => find_signed_in(&config_dir)?,
    };
    #[cfg(windows)]
    ensure!(
        executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "set --claude to the native Claude Code .exe"
    );
    let permission = if accept_edits {
        "acceptEdits"
    } else {
        "default"
    };
    let child = configured_command(&executable, &config_dir)
        .current_dir(&cwd)
        .args([
            "--resume",
            &chat.source.id,
            "--print",
            "--output-format",
            "json",
            "--permission-mode",
            permission,
            "--",
            task,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| {
            format!(
                "could not run Claude Code at {}; install or set --claude to the native CLI path",
                executable.display()
            )
        })?;

    match report(&child.stdout, child.status.success(), &chat.source.id) {
        Ok(report) => Ok(report),
        Err(error) => {
            if !child.stdout.is_empty() {
                let _ = io::stderr().write_all(&child.stdout);
            }
            Err(error.context(format!("Claude Code exited with {}", child.status)))
        }
    }
}

fn report(output: &[u8], success: bool, session: &str) -> Result<String> {
    let result: Value =
        serde_json::from_slice(output).context("Claude Code did not return a JSON result")?;
    if !success || result["is_error"] == true {
        bail!("Claude Code reported a failed handoff");
    }
    ensure!(
        result["type"] == "result"
            && result["subtype"] == "success"
            && result["session_id"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(session)),
        "Claude Code did not confirm completion in the requested session"
    );
    let text = result["result"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .context("Claude Code returned an empty report")?;
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_only_success_in_the_requested_session() {
        let output = json!({"type": "result", "subtype": "success", "session_id": "original",
            "is_error": false, "result": "Tests passed."})
        .to_string();
        assert_eq!(
            report(output.as_bytes(), true, "original").unwrap(),
            "Tests passed."
        );
        assert!(report(output.as_bytes(), true, "another").is_err());
        assert!(report(output.as_bytes(), false, "original").is_err());
        assert!(report(b"Not logged in", false, "original").is_err());
    }
}
