mod tray;
mod ui;
mod usage;

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use tray::{TrayAction, TrayController};
use ui::{render_hud, DisplayMode};
use usage::{fetch_usage, UsageError, UsageSnapshot};

const DEFAULT_POLL_SECS: u64 = 60;

enum WorkerMsg {
    Result(Result<UsageSnapshot, UsageError>),
}

struct AgyHudApp {
    snapshot: Option<UsageSnapshot>,
    error: Option<UsageError>,
    loading: bool,
    mode: DisplayMode,
    visible: bool,
    demo_mode: bool,
    poll_interval: Duration,
    last_poll: Option<Instant>,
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
            mode: DisplayMode::Remaining,
            visible: true,
            demo_mode,
            poll_interval: Duration::from_secs(DEFAULT_POLL_SECS),
            last_poll: None,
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
        if self.loading || self.demo_mode {
            return;
        }
        self.loading = true;
        self.last_poll = Some(Instant::now());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = fetch_usage();
            let _ = tx.send(WorkerMsg::Result(res));
            ctx.request_repaint();
        });
    }

    fn update_tray_tooltip(&self) {
        let Some(tray) = &self.tray else {
            return;
        };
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
            tray.update_tooltip(&parts.join(" | "));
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
                TrayAction::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

impl eframe::App for AgyHudApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle menu bar events first.
        self.handle_tray_actions(ctx);

        // Drain completed background quota fetches.
        while let Ok(WorkerMsg::Result(res)) = self.rx.try_recv() {
            self.loading = false;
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

        // Scheduled background refresh.
        if !self.demo_mode && !self.loading {
            let due = self
                .last_poll
                .map(|t| t.elapsed() >= self.poll_interval)
                .unwrap_or(true);
            if due {
                self.trigger_refresh(ctx.clone());
            }
        }

        let actions = render_hud(
            ctx,
            self.snapshot.as_ref(),
            self.error.as_ref(),
            self.loading,
            self.mode,
            self.poll_interval.as_secs(),
        );

        if actions.refresh_now {
            self.trigger_refresh(ctx.clone());
        }
        if actions.toggle_mode {
            self.mode = self.mode.toggle();
        }
        if actions.hide_hud {
            self.set_visible(ctx, false);
        }
        if actions.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Very low idle CPU: repaint once per second when visible (for countdown ticks),
        // or every 10s when hidden to check tray/poll timers.
        let repaint_delay = if self.visible {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(10)
        };
        ctx.request_repaint_after(repaint_delay);
    }
}

fn main() -> eframe::Result<()> {
    let demo_mode = std::env::args().any(|a| a == "--demo");

    let viewport = egui::ViewportBuilder::default()
        .with_title("Antigravity Usage HUD")
        .with_inner_size([292.0, 212.0])
        .with_min_inner_size([240.0, 140.0])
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
