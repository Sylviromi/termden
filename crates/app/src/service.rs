//! The background service: a systemd user unit that runs `termden --daemon`
//! (agents and the phone server, no window) from login on, so a phone reaches
//! the agents without anyone opening termden at the PC. Lingering keeps the
//! user's services up from boot, before anyone logs in.

use std::path::{Path, PathBuf};
use std::process::Command;

const UNIT: &str = "termden.service";

fn unit_path() -> Option<PathBuf> {
    let config = match std::env::var("XDG_CONFIG_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".config"),
    };
    Some(config.join("systemd/user").join(UNIT))
}

pub fn installed() -> bool {
    unit_path().is_some_and(|path| path.is_file())
}

fn unit_text(exe: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=termden in the background (agents and the phone server, no window)\n\
         \n\
         [Service]\n\
         ExecStart=\"{}\" --daemon\n\
         # Agents live in tmux sessions this daemon started: stopping the service\n\
         # must not end them.\n\
         KillMode=process\n\
         # Not on a failed exit: a second daemon refuses to start while the\n\
         # window's own one runs.\n\
         Restart=on-abnormal\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        exe.display()
    )
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Install and enable the unit for this binary; it starts from the next login
/// (the window's daemon serves until then). The reply says what happened.
pub fn enable() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = unit_path().ok_or("no home directory")?;
    std::fs::create_dir_all(path.parent().ok_or("bad unit path")?).map_err(|e| e.to_string())?;
    std::fs::write(&path, unit_text(&exe)).map_err(|e| e.to_string())?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT])?;
    let user = std::env::var("USER").unwrap_or_default();
    let linger = Command::new("loginctl")
        .args(["enable-linger", &user])
        .status()
        .is_ok_and(|s| s.success());
    Ok(if linger {
        "On: termden runs from boot, window or not".into()
    } else {
        "On from login; starting at boot needs `loginctl enable-linger`".into()
    })
}

/// Disable and remove the unit. The running daemon stays (the window uses it);
/// lingering is left as it was, other services may rely on it.
pub fn disable() -> Result<String, String> {
    if installed() {
        let _ = systemctl(&["disable", UNIT]);
        if let Some(path) = unit_path() {
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        systemctl(&["daemon-reload"])?;
    }
    Ok("Off: termden runs while its window is open".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_keeps_agents_and_quotes_the_binary() {
        let text = unit_text(Path::new("/home/a b/.local/bin/termden"));
        assert!(text.contains("ExecStart=\"/home/a b/.local/bin/termden\" --daemon\n"));
        assert!(text.contains("\nKillMode=process\n"));
        assert!(text.contains("\nRestart=on-abnormal\n"));
        assert!(text.contains("\nWantedBy=default.target\n"));
    }
}
