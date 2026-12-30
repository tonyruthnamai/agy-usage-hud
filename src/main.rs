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

    fn update_tray_tooltip(&mut self) {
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
            let next = parts.join(" | ");
            if next != self.last_tooltip {
                tray.update_tooltip(&next);
                self.last_tooltip = next;
            }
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

    fn next_repaint_delay(&self) -> Duration {
        let until_poll = self
            .last_poll
            .map(|t| self.poll_interval.saturating_sub(t.elapsed()))
            .unwrap_or(self.poll_interval);

        if !self.visible || self.loading {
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

        if !self.demo_mode && !self.loading {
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
        if actions.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        ctx.request_repaint_after(self.next_repaint_delay());
    }
}

const HUD_WIDTH: f32 = 300.0;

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
