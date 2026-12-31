//! The window's own socket: verbs only the window can answer (its panes,
//! theme, settings, updates, shared results). `termdend` owns the control
//! socket and forwards these here, so clients still use one socket.
//!
//! Access control is the 0700 runtime directory around the socket.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};

use gpui::Context;
use serde_json::json;
use termden_core::{HarnessId, HarnessKind};

use crate::state::TermdenApp;

type Request = (String, async_channel::Sender<String>);

pub fn listen(cx: &mut Context<TermdenApp>) {
    let path = termden_engine::daemon::gui_socket();
    if UnixStream::connect(&path).is_ok() {
        eprintln!(
            "termden: another instance owns {}; control disabled",
            path.display()
        );
        return;
    }
    let _ = fs::remove_file(&path);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("termden: could not bind {}: {error}", path.display());
            return;
        }
    };

    let (tx, rx) = async_channel::unbounded::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || serve(stream, tx));
        }
    });

    cx.spawn(async move |this, cx| {
        while let Ok((line, reply)) = rx.recv().await {
            let out = this
                .update(cx, |this, cx| {
                    let out = this.command_line(line.as_str(), cx);
                    cx.notify();
                    out
                })
                .unwrap_or_else(|_| "error: app is shutting down".into());
            let _ = reply.send(out).await;
        }
    })
    .detach();
}

fn serve(stream: UnixStream, tx: async_channel::Sender<Request>) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let (reply_tx, reply_rx) = async_channel::bounded(1);
    if tx
        .send_blocking((line.trim().to_string(), reply_tx))
        .is_err()
    {
        return;
    }
    if let Ok(out) = reply_rx.recv_blocking() {
        let mut stream = stream;
        let _ = writeln!(stream, "{out}");
    }
}

impl TermdenApp {
    /// A harness by id, else by name.
    fn find_harness(&self, arg: Option<&str>) -> Option<HarnessId> {
        let arg = arg?;
        let all = || self.workspaces.iter().flat_map(|w| &w.harnesses);
        match arg.parse::<u32>() {
            Ok(raw) => all().find(|h| h.id.raw() == raw).map(|h| h.id),
            Err(_) => all().find(|h| h.name == arg).map(|h| h.id),
        }
    }

    fn command_line(&mut self, line: &str, cx: &mut Context<Self>) -> String {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or("help");
        let arg = words.next();
        const NO_HARNESS: &str = "error: unknown harness";

        match verb {
            "window-state" => self.window_json().to_string(),
            "stats" => match arg {
                Some("on") => {
                    self.set_screen(HarnessId::STATS, true);
                    cx.notify();
                    "ok".into()
                }
                Some("off") => {
                    self.set_screen(HarnessId::STATS, false);
                    cx.notify();
                    "ok".into()
                }
                _ => self.stats_json().to_string(),
            },
            "activity" => {
                self.set_screen(HarnessId::ACTIVITY, arg != Some("off"));
                cx.notify();
                "ok".into()
            }
            "show" => {
                let body: serde_json::Value =
                    match serde_json::from_str(line.trim_start()["show".len()..].trim()) {
                        Ok(body) => body,
                        Err(error) => return format!("error: bad json: {error}"),
                    };
                let Some(from) = self.find_harness(body["from"].as_str()) else {
                    return NO_HARNESS.into();
                };
                let Some(url) = crate::choices::url() else {
                    return "error: results server is not running".into();
                };
                match crate::showcase::parse(&body) {
                    Ok((title, description, items)) => {
                        self.add_showcase(from, title, description, items);
                        format!("{url}r/")
                    }
                    Err(error) => format!("error: {error}"),
                }
            }
            "settings" => {
                self.settings_open = arg != Some("close");
                if arg == Some("themes") {
                    self.theme_browser = Some(crate::settings::ThemeBrowser {
                        filter: String::new(),
                    });
                    self.theme_scroll_to
                        .set(crate::settings::panel_index("", &self.config.theme.0));
                }
                "ok".into()
            }
            "theme" => match arg {
                None => {
                    self.cycle_theme();
                    self.config.theme.0.clone()
                }
                Some("list") => crate::theme::all()
                    .iter()
                    .map(|t| format!("{:<22} {}", t.id, t.name))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some(id) if crate::theme::all().iter().any(|t| t.id == id) => {
                    self.set_theme(id);
                    id.into()
                }
                Some(id) => format!("error: unknown theme {id} (see `theme list`)"),
            },
            "version" => match &self.update {
                Some(update) => format!(
                    "{} ({} available)",
                    crate::update::VERSION,
                    update.release.tag
                ),
                None => crate::update::VERSION.into(),
            },
            "update" if arg == Some("check") => {
                self.check_now(cx);
                "checking; `termdenctl version` shows the result in a moment".into()
            }
            "update" if arg == Some("status") => self.update_status_line(),
            "update" => {
                // Show the popup too, so a CLI update is visible in the window.
                self.update_open = self.update.is_some();
                match arg {
                    Some("show") => "ok".into(),
                    Some("remote") => self.remote_update(cx),
                    _ => self.apply_update(cx),
                }
            }
            "reload" => {
                // Agents may not restart termden under the user; ask instead.
                self.request_restart("Restart requested");
                "restart offered to the user (sidebar banner)".into()
            }
            _ => format!("error: unknown command {verb}"),
        }
    }

    /// Per-workspace usage as JSON: what the stats pane draws, for scripts.
    fn stats_json(&self) -> serde_json::Value {
        let workspaces: Vec<_> = self
            .workspaces
            .iter()
            .map(|workspace| {
                let stats = self.stats.workspaces.get(&workspace.id);
                let agents: Vec<_> = workspace
                    .harnesses
                    .iter()
                    .filter(|harness| harness.kind != HarnessKind::Shell)
                    .map(|harness| {
                        let agent = stats.and_then(|stats| stats.agent(harness.id));
                        json!({
                            "id": harness.id,
                            "name": harness.name,
                            "kind": harness.kind,
                            "started": agent.and_then(|agent| agent.started),
                            "age_s": agent.and_then(|agent| agent.age()),
                            "tracked": agent.is_some_and(|agent| agent.tracked),
                            "context_percent": agent.and_then(|agent| agent.context_percent),
                            "cache": agent.and_then(|agent| agent.cache).map(|cache| json!({
                                "ttl_min": cache.ttl_min,
                                "left_min": cache.left_min,
                                "context": cache.context,
                            })),
                            "mcp": agent.map(|agent| agent.mcp.clone()).unwrap_or_default(),
                            "tokens": agent.and_then(|agent| agent.usage).map(|usage| json!({
                                "input": usage.input,
                                "output": usage.output,
                                "cache_read": usage.cache_read,
                                "cache_write": usage.cache_write,
                            })),
                        })
                    })
                    .collect();
                json!({
                    "id": workspace.id,
                    "name": workspace.name,
                    "age_s": stats.and_then(|stats| stats.age()),
                    "mcp": stats.map(|stats| stats.mcp.clone()).unwrap_or_default(),
                    "tokens": stats.filter(|stats| stats.known()).map(|stats| stats.usage()).map(|usage| json!({
                        "input": usage.input,
                        "output": usage.output,
                        "cache_read": usage.cache_read,
                        "cache_write": usage.cache_write,
                    })),
                    "agents": agents,
                })
            })
            .collect();
        json!({
            "mode": format!("{:?}", self.mode).to_lowercase(),
            "open": self.screen_on(HarnessId::STATS),
            "active": self.active,
            "sampled_s": self.stats.at.map(|at| at.elapsed().as_secs()),
            "plans": self.stats.plans.iter().map(|plan| json!({
                "name": plan.name,
                "note": plan.note,
                "limits": plan.limits.iter().map(|limit| json!({
                    "label": limit.label,
                    "used_percent": limit.used_percent,
                    "resets_at": limit.resets_at,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "workspaces": workspaces,
        })
    }

    /// What only the window knows, merged into the daemon's `state`.
    fn window_json(&self) -> serde_json::Value {
        json!({
            "mode": format!("{:?}", self.mode).to_lowercase(),
            "window": {
                "width": self.viewport.0, "height": self.viewport.1,
                // Title bar diagnostics: what was asked for, whether the
                // compositor can draw it, and whether termden draws its own.
                "title_bar": self.config.title_bar,
                "server_decorations": self.server_decorations,
                "own_chrome": self.own_chrome.is_some(),
                "tiled": self.tiled,
                "maximized": self.own_chrome == Some(true),
                "session": std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
                "desktop": std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            },
            "theme": self.config.theme,
            "zoomed": self.zoomed,
        })
    }
}
