use anyhow::{Result, bail};
use clap::ValueEnum;
use std::ffi::OsString;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Copy, ValueEnum)]
pub enum IfOpen {
    Fail,
    Wait,
    Send,
}

fn matches_session(args: &[OsString], id: &str) -> bool {
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        let Some(arg) = arg.to_str() else { continue };
        if arg == "--" {
            break;
        }
        let value = match arg {
            "--resume" | "--session-id" | "-r" => args.next().and_then(|arg| arg.to_str()),
            _ => arg
                .strip_prefix("--resume=")
                .or_else(|| arg.strip_prefix("--session-id=")),
        };
        if value.is_some_and(|value| value.eq_ignore_ascii_case(id)) {
            return true;
        }
    }
    false
}

pub fn holder(id: &str) -> Option<sysinfo::Pid> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let candidates: Vec<_> = system
        .processes()
        .iter()
        .filter(|(_, process)| {
            ["claude", "claude.exe"]
                .iter()
                .any(|name| process.name().eq_ignore_ascii_case(name))
        })
        .map(|(pid, _)| *pid)
        .collect();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&candidates),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    candidates.into_iter().find(|pid| {
        system
            .process(*pid)
            .is_some_and(|process| matches_session(process.cmd(), id))
    })
}

pub fn check(id: &str, mode: IfOpen, timeout: Duration) -> Result<()> {
    check_with(id, mode, timeout, || holder(id).map(|pid| pid.as_u32()))
}

fn check_with(
    id: &str,
    mode: IfOpen,
    timeout: Duration,
    mut detect: impl FnMut() -> Option<u32>,
) -> Result<()> {
    let started = Instant::now();
    let mut announced = false;
    while let Some(pid) = detect() {
        match mode {
            IfOpen::Fail => bail!(
                "Claude session {id} is open in the Claude app or another Claude process (PID {pid}). Close it or switch chats there first, or use --if-open wait or --if-open send."
            ),
            IfOpen::Send => {
                eprintln!(
                    "Warning: Claude session {id} is open (PID {pid}). Concurrent writes may interleave. Reopen the chat in Claude Desktop to see this turn."
                );
                return Ok(());
            }
            IfOpen::Wait => {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    bail!("Timed out waiting for Claude session {id} to close (PID {pid}).");
                }
                if !announced {
                    eprintln!("Waiting for Claude session {id} to close (PID {pid}).");
                    announced = true;
                }
                std::thread::sleep(remaining.min(Duration::from_secs(1)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_session_flags_only() {
        for flags in [
            "--resume=ABC",
            "--resume abc",
            "--session-id=abc",
            "--session-id abc",
        ] {
            let args = ["claude"]
                .into_iter()
                .chain(flags.split_whitespace())
                .map(Into::into)
                .collect::<Vec<_>>();
            assert!(matches_session(&args, "abc"));
            assert!(!matches_session(&args, "ab"));
        }
        assert!(!matches_session(
            &["claude".into(), "--".into(), "--resume=abc".into()],
            "abc"
        ));
    }

    #[test]
    fn handles_open_session_policies() {
        assert!(check_with("abc", IfOpen::Fail, Duration::ZERO, || Some(42)).is_err());
        assert!(check_with("abc", IfOpen::Send, Duration::ZERO, || Some(42)).is_ok());
        assert!(check_with("abc", IfOpen::Wait, Duration::ZERO, || Some(42)).is_err());
        let mut states = [Some(42), None].into_iter();
        assert!(
            check_with("abc", IfOpen::Wait, Duration::from_millis(1), || states
                .next()
                .unwrap())
            .is_ok()
        );
    }
}
