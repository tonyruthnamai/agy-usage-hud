mod tray;
mod ui;
mod usage;

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use tray::{TrayAction, TrayController};
use ui::{render_hud, DisplayMode};
use usage::{fetch_usage, login_with_agy, logout_with_agy, UsageError, UsageSnapshot};

const DEFAULT_POLL_SECS: u64 = 60;
const HUD_WIDTH: f32 = 300.0;

enum WorkerMsg {
    UsageResult(Result<UsageSnapshot, UsageError>),
    LoginResult(Result<(), UsageError>),
    LogoutResult(Result<(), UsageError>),
}

struct AgyHudApp {
    snapshot: Option<UsageSnapshot>,
    error: Option<UsageError>,
    loading: bool,
    auth_busy: bool,
    signed_out: bool,
    mode: DisplayMode,
    visible: bool,
    demo_mode: bool,
    poll_interval: Duration,
    last_poll: Option<Instant>,
    last_tooltip: String,
    last_height: f32,
    rx: Receiver<WorkerMsg>,
    tx: Sender<WorkerMsg>,
    tray: Option<TrayController>,
}

impl AgyHudApp {
    fn new(cc: &eframe::CreationContext<'_>, demo_mode: bool) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::TRANSPARENT;
        visuals.window_fill = egui::Color32::TRANSPARENT;
        cc.egui_ctx.set_visuals(visuals);

        let (tx, rx) = mpsc::channel();
        let tray = TrayController::new(cc.egui_ctx.clone());

        let mut app = Self {
            snapshot: if demo_mode {
                Some(UsageSnapshot::demo())
            } else {
                None
            },
            error: None,
            loading: false,
            auth_busy: false,
            signed_out: false,
            mode: DisplayMode::Remaining,
            visible: true,
            demo_mode,
            poll_interval: Duration::from_secs(DEFAULT_POLL_SECS),
            last_poll: None,
            last_tooltip: String::new(),
            last_height: 272.0,
            rx,
            tx,
            tray,
        };

        if !demo_mode {
            app.trigger_refresh(cc.egui_ctx.clone());
        } else {
            app.update_tray_tooltip();
        }

        app
    }

    fn trigger_refresh(&mut self, ctx: egui::Context) {
        if self.loading || self.auth_busy || self.signed_out || self.demo_mode {
            return;
        }
        self.loading = true;
        self.last_poll = Some(Instant::now());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = fetch_usage();
            let _ = tx.send(WorkerMsg::UsageResult(res));
            ctx.request_repaint();
        });
    }

    fn trigger_sign_in(&mut self, ctx: egui::Context) {
        if self.auth_busy || self.demo_mode {
            return;
        }
        self.auth_busy = true;
        self.error = None;
        self.set_visible(&ctx, true);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = login_with_agy();
            let _ = tx.send(WorkerMsg::LoginResult(res));
            ctx.request_repaint();
        });
    }

    fn trigger_sign_out(&mut self, ctx: egui::Context) {
        if self.auth_busy {
            return;
        }
        // Immediately wipe in-memory usage data and tooltip so nothing lingers on screen.
        self.snapshot = None;
        self.error = None;
        self.signed_out = true;
        self.loading = false;
        self.set_tooltip("Antigravity Usage HUD (signed out)");

        if self.demo_mode {
            return;
        }

        self.auth_busy = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = logout_with_agy();
            let _ = tx.send(WorkerMsg::LogoutResult(res));
            ctx.request_repaint();
        });
    }

    fn set_tooltip(&mut self, text: &str) {
        if let Some(tray) = &self.tray {
            if text != self.last_tooltip {
                tray.update_tooltip(text);
                self.last_tooltip = text.to_string();
            }
        }
    }

    fn update_tray_tooltip(&mut self) {
        if let Some(snap) = &self.snapshot {
            let parts: Vec<String> = snap
                .groups
                .iter()
                .map(|g| {
                    let b_str: Vec<String> = g
                        .buckets
                        .iter()
                        .map(|b| format!("{}: {:.0}%", b.window.label(), b.remaining_percent()))
                        .collect();
                    format!("{} ({})", g.name, b_str.join(" · "))
                })
                .collect();
            self.set_tooltip(&parts.join(" | "));
        }
    }

    fn set_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.visible = visible;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(visible));
    }

    fn handle_tray_actions(&mut self, ctx: &egui::Context) {
        let actions = self
            .tray
            .as_ref()
            .map(|t| t.poll_actions())
            .unwrap_or_default();

        for action in actions {
            match action {
                TrayAction::ToggleVisibility => {
                    self.set_visible(ctx, !self.visible);
                }
                TrayAction::RefreshNow => {
                    self.trigger_refresh(ctx.clone());
                }
                TrayAction::ToggleDisplayMode => {
                    self.mode = self.mode.toggle();
                }
                TrayAction::SetIntervalSecs(secs) => {
                    self.poll_interval = Duration::from_secs(secs);
                }
                TrayAction::SignIn => {
                    self.trigger_sign_in(ctx.clone());
                }
                TrayAction::SignOut => {
                    self.trigger_sign_out(ctx.clone());
                }
                TrayAction::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn next_repaint_delay(&self) -> Duration {
        let until_poll = self
            .last_poll
            .map(|t| self.poll_interval.saturating_sub(t.elapsed()))
            .unwrap_or(self.poll_interval);

        if self.signed_out {
            return Duration::from_secs(60);
        }

        if !self.visible || self.loading || self.auth_busy {
            return until_poll.max(Duration::from_secs(1));
        }

        let countdown_delay = self
            .snapshot
            .as_ref()
            .map(|s| Duration::from_secs(s.next_repaint_secs(usage::unix_now())))
            .unwrap_or(Duration::from_secs(60));

        if self.demo_mode {
            countdown_delay
        } else {
            countdown_delay.min(until_poll.max(Duration::from_secs(1)))
        }
    }
}

impl eframe::App for AgyHudApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_tray_actions(ctx);

        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                WorkerMsg::UsageResult(res) => {
                    self.loading = false;
                    if !self.signed_out {
                        match res {
                            Ok(snap) => {
                                self.snapshot = Some(snap);
                                self.error = None;
                                self.update_tray_tooltip();
                            }
                            Err(err) => {
                                self.error = Some(err);
                            }
                        }
                    }
                }
                WorkerMsg::LoginResult(res) => {
                    self.auth_busy = false;
                    match res {
                        Ok(()) => {
                            self.signed_out = false;
                            self.error = None;
                            self.trigger_refresh(ctx.clone());
                        }
                        Err(err) => {
                            self.error = Some(err);
                        }
                    }
                }
                WorkerMsg::LogoutResult(res) => {
                    self.auth_busy = false;
                    if let Err(err) = res {
                        self.error = Some(err);
                    }
                }
            }
        }

        if !self.demo_mode && !self.loading && !self.auth_busy && !self.signed_out {
            let due = self
                .last_poll
                .map(|t| t.elapsed() >= self.poll_interval)
                .unwrap_or(true);
            if due {
                self.trigger_refresh(ctx.clone());
            }
        }

        if !self.visible {
            ctx.request_repaint_after(self.next_repaint_delay());
            return;
        }

        let actions = render_hud(
            ctx,
            self.snapshot.as_ref(),
            self.error.as_ref(),
            self.loading,
            self.auth_busy,
            self.signed_out,
            self.mode,
            self.poll_interval.as_secs(),
        );

        if actions.desired_height > 0.0 {
            let target_h = actions.desired_height.clamp(120.0, 640.0);
            if (target_h - self.last_height).abs() > 1.5 {
                self.last_height = target_h;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    HUD_WIDTH, target_h,
                )));
            }
        }

        if actions.refresh_now {
            self.trigger_refresh(ctx.clone());
        }
        if actions.toggle_mode {
            self.mode = self.mode.toggle();
        }
        if actions.hide_hud {
            self.set_visible(ctx, false);
        }
        if actions.sign_in {
            self.trigger_sign_in(ctx.clone());
        }
        if actions.sign_out {
            self.trigger_sign_out(ctx.clone());
        }
        if actions.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        ctx.request_repaint_after(self.next_repaint_delay());
    }
}

fn main() -> eframe::Result<()> {
    let demo_mode = std::env::args().any(|a| a == "--demo");

    let viewport = egui::ViewportBuilder::default()
        .with_title("Antigravity Usage HUD")
        .with_inner_size([HUD_WIDTH, 272.0])
        .with_min_inner_size([240.0, 120.0])
        .with_always_on_top()
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false);

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "Antigravity Usage HUD",
        options,
        Box::new(move |cc| Ok(Box::new(AgyHudApp::new(cc, demo_mode)))),
    )
}
