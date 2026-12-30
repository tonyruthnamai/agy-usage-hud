use crate::usage::{unix_now, QuotaBucket, UsageError, UsageSnapshot};
use egui::{
    Align, Color32, CornerRadius, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Remaining,
    Used,
}

impl DisplayMode {
    pub fn toggle(self) -> Self {
        match self {
            DisplayMode::Remaining => DisplayMode::Used,
            DisplayMode::Used => DisplayMode::Remaining,
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            DisplayMode::Remaining => "LEFT",
            DisplayMode::Used => "USED",
        }
    }
}

#[derive(Default)]
pub struct UiActions {
    pub refresh_now: bool,
    pub toggle_mode: bool,
    pub hide_hud: bool,
    pub sign_in: bool,
    pub sign_out: bool,
    pub quit: bool,
    pub desired_height: f32,
}

// Palette tuned for macOS Sequoia dark translucent glass (properly premultiplied RGBA).
const BG_FILL: Color32 = Color32::from_rgba_premultiplied(16, 18, 24, 232);
const BORDER_STROKE: Color32 = Color32::from_rgba_premultiplied(32, 32, 32, 32);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 245, 250);
const TEXT_MUTED: Color32 = Color32::from_rgb(150, 158, 172);
const TRACK_BG: Color32 = Color32::from_rgba_premultiplied(28, 28, 28, 28);
const PILL_BG: Color32 = Color32::from_rgba_premultiplied(22, 22, 22, 22);
const ACCENT_GOOD: Color32 = Color32::from_rgb(80, 210, 145);
const ACCENT_WARN: Color32 = Color32::from_rgb(245, 185, 70);
const ACCENT_CRIT: Color32 = Color32::from_rgb(242, 95, 92);

fn bar_color(remaining_fraction: f64) -> Color32 {
    if remaining_fraction > 0.40 {
        ACCENT_GOOD
    } else if remaining_fraction > 0.15 {
        ACCENT_WARN
    } else {
        ACCENT_CRIT
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_hud(
    ctx: &egui::Context,
    snapshot: Option<&UsageSnapshot>,
    error: Option<&UsageError>,
    loading: bool,
    auth_busy: bool,
    signed_out: bool,
    mode: DisplayMode,
    poll_interval_secs: u64,
) -> UiActions {
    let mut actions = UiActions::default();

    let frame = egui::Frame::NONE
        .fill(BG_FILL)
        .stroke(Stroke::new(1.0_f32, BORDER_STROKE))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(12));

    egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
        // Header row: right-side buttons are laid out independently so the drag region
        // never overlaps or steals hover/clicks from them.
        ui.horizontal(|ui| {
            let title_resp = ui.add(
                egui::Label::new(
                    RichText::new("Antigravity")
                        .font(FontId::proportional(13.0))
                        .strong()
                        .color(TEXT_PRIMARY),
                )
                .sense(Sense::drag()),
            );
            if title_resp.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }

            if let Some(snap) = snapshot {
                if snap.source == "demo" {
                    ui.label(
                        RichText::new("DEMO")
                            .font(FontId::monospace(9.5))
                            .color(ACCENT_WARN),
                    );
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, "×", "Quit Antigravity Usage HUD").clicked() {
                    actions.quit = true;
                }
                if icon_button(ui, "—", "Hide to menu bar").clicked() {
                    actions.hide_hud = true;
                }
                if !signed_out {
                    let refresh_label = if loading { "…" } else { "↻" };
                    if icon_button(ui, refresh_label, "Refresh now").clicked() {
                        actions.refresh_now = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(mode.badge())
                                    .font(FontId::monospace(9.5))
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(PILL_BG)
                            .stroke(Stroke::new(1.0_f32, BORDER_STROKE))
                            .corner_radius(CornerRadius::same(5))
                            .min_size(Vec2::new(36.0, 18.0)),
                        )
                        .on_hover_text("Toggle Remaining / Used")
                        .clicked()
                    {
                        actions.toggle_mode = true;
                    }
                }

                // Make the empty middle gap draggable too (strictly to the left of buttons).
                let gap = ui.available_size();
                if gap.x > 4.0 {
                    let (_, drag_rect) = ui.allocate_space(Vec2::new(gap.x, 18.0));
                    let drag = ui.interact(drag_rect, ui.id().with("header_gap_drag"), Sense::drag());
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }
            });
        });

        ui.add_space(6.0);

        let now = unix_now();

        if signed_out {
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Signed out")
                        .font(FontId::proportional(13.0))
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Credentials stay in the local agy CLI.\nThis app never stores or shares them.")
                        .font(FontId::proportional(10.0))
                        .color(TEXT_MUTED),
                );
                ui.add_space(10.0);
                let label = if auth_busy {
                    "Opening browser…"
                } else {
                    "Sign In with agy"
                };
                let btn = ui.add_enabled(
                    !auth_busy,
                    egui::Button::new(
                        RichText::new(label)
                            .font(FontId::proportional(11.5))
                            .strong()
                            .color(Color32::from_rgb(16, 20, 26)),
                    )
                    .fill(ACCENT_GOOD)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(140.0, 26.0)),
                );
                if btn.clicked() {
                    actions.sign_in = true;
                }
                ui.add_space(6.0);
            });
        } else if let Some(snap) = snapshot {
            for (idx, group) in snap.groups.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(4.0);
                }

                ui.label(
                    RichText::new(&group.name)
                        .font(FontId::proportional(11.5))
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(3.0);

                for bucket in &group.buckets {
                    render_bucket_row(ui, bucket, now, mode);
                    ui.add_space(4.0);
                }
            }
        } else if loading || auth_busy {
            ui.vertical_centered(|ui| {
                ui.add_space(16.0);
                ui.label(
                    RichText::new(if auth_busy {
                        "Completing sign-in in browser…"
                    } else {
                        "Fetching quotas from agy…"
                    })
                    .font(FontId::proportional(12.0))
                    .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
            });
        }

        if let Some(err) = error {
            ui.add_space(4.0);
            ui.label(
                RichText::new(&err.message)
                    .font(FontId::proportional(11.0))
                    .color(ACCENT_CRIT),
            );
            if let Some(detail) = &err.detail {
                ui.label(
                    RichText::new(detail)
                        .font(FontId::proportional(10.0))
                        .color(TEXT_MUTED),
                );
            }
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let status_txt = if signed_out {
                "local session cleared".to_string()
            } else if loading {
                "updating…".to_string()
            } else if let Some(snap) = snapshot {
                let age_secs = (now - snap.fetched_at_unix).max(0);
                if age_secs < 60 {
                    format!("updated just now · {}s poll", poll_interval_secs)
                } else {
                    format!("updated {}m ago · {}s poll", age_secs / 60, poll_interval_secs)
                }
            } else {
                format!("{}s poll", poll_interval_secs)
            };
            ui.label(
                RichText::new(status_txt)
                    .font(FontId::monospace(9.0))
                    .color(Color32::from_rgb(108, 116, 130)),
            );

            if !signed_out {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Sign Out")
                                    .font(FontId::proportional(9.5))
                                    .color(TEXT_MUTED),
                            )
                            .fill(Color32::TRANSPARENT)
                            .min_size(Vec2::new(44.0, 14.0)),
                        )
                        .on_hover_text("Clear saved agy credentials and hide data")
                        .clicked()
                    {
                        actions.sign_out = true;
                    }
                });
            }
        });

        actions.desired_height = (ui.min_rect().height() + 26.0).ceil();
    });

    actions
}

fn render_bucket_row(ui: &mut Ui, bucket: &QuotaBucket, now_unix: i64, mode: DisplayMode) {
    let pct = match mode {
        DisplayMode::Remaining => bucket.remaining_percent(),
        DisplayMode::Used => bucket.used_percent(),
    };
    let bar_fill_frac = match mode {
        DisplayMode::Remaining => bucket.remaining_fraction.clamp(0.0, 1.0) as f32,
        DisplayMode::Used => (1.0 - bucket.remaining_fraction.clamp(0.0, 1.0)) as f32,
    };
    let color = bar_color(bucket.remaining_fraction);

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(bucket.window.label())
                .font(FontId::monospace(10.5))
                .strong()
                .color(TEXT_PRIMARY),
        );

        ui.label(
            RichText::new(format!("{pct:>5.1}%"))
                .font(FontId::monospace(10.5))
                .color(color),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("↻ {}", bucket.countdown_text(now_unix)))
                    .font(FontId::monospace(9.5))
                    .color(TEXT_MUTED),
            );
        });
    });

    let desired = Vec2::new(ui.available_width(), 5.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), TRACK_BG);

    if bar_fill_frac > 0.0 {
        let filled = Rect::from_min_size(
            rect.min,
            Vec2::new((rect.width() * bar_fill_frac).max(3.0), rect.height()),
        );
        painter.rect_filled(filled, CornerRadius::same(3), color);
    }
}

fn icon_button(ui: &mut Ui, label: &str, tooltip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(FontId::proportional(12.5))
                .color(TEXT_MUTED),
        )
        .fill(Color32::TRANSPARENT)
        .min_size(Vec2::new(22.0, 20.0)),
    )
    .on_hover_text(tooltip)
}
