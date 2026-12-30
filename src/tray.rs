#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleVisibility,
    RefreshNow,
    ToggleDisplayMode,
    SetIntervalSecs(u64),
    Quit,
}

#[cfg(target_os = "macos")]
mod imp {
    use super::TrayAction;
    use std::sync::mpsc::Sender;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct TrayController {
        _tray: TrayIcon,
        action_rx: std::sync::mpsc::Receiver<TrayAction>,
    }

    impl TrayController {
        pub fn new(repaint_ctx: egui::Context) -> Option<Self> {
            let toggle = MenuItem::new("Show / Hide HUD", true, None);
            let refresh = MenuItem::new("Refresh Now", true, None);
            let mode = MenuItem::new("Switch Remaining / Used", true, None);

            let interval_menu = Submenu::new("Refresh Interval", true);
            let i30 = MenuItem::new("Every 30s", true, None);
            let i60 = MenuItem::new("Every 1m", true, None);
            let i120 = MenuItem::new("Every 2m", true, None);
            let i300 = MenuItem::new("Every 5m", true, None);
            let _ = interval_menu.append_items(&[&i30, &i60, &i120, &i300]);

            let quit = MenuItem::new("Quit", true, None);

            let menu = Menu::new();
            let _ = menu.append_items(&[
                &toggle,
                &refresh,
                &mode,
                &interval_menu,
                &PredefinedMenuItem::separator(),
                &quit,
            ]);

            let icon = make_gauge_icon()?;
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Antigravity Usage HUD")
                .with_icon(icon)
                .with_icon_as_template(true)
                .with_menu_on_left_click(false)
                .build()
                .ok()?;

            let (tx, rx) = std::sync::mpsc::channel();
            let toggle_id = toggle.id().0.clone();
            let refresh_id = refresh.id().0.clone();
            let mode_id = mode.id().0.clone();
            let i30_id = i30.id().0.clone();
            let i60_id = i60.id().0.clone();
            let i120_id = i120.id().0.clone();
            let i300_id = i300.id().0.clone();
            let quit_id = quit.id().0.clone();

            // Forward left-click on tray icon to toggle HUD visibility.
            let click_tx: Sender<TrayAction> = tx.clone();
            let click_ctx = repaint_ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = click_tx.send(TrayAction::ToggleVisibility);
                    click_ctx.request_repaint();
                }
            }));

            let ids = (
                toggle_id,
                refresh_id,
                mode_id,
                i30_id,
                i60_id,
                i120_id,
                i300_id,
                quit_id,
            );
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                let id = event.id.0.as_str();
                let action = if id == ids.0 {
                    Some(TrayAction::ToggleVisibility)
                } else if id == ids.1 {
                    Some(TrayAction::RefreshNow)
                } else if id == ids.2 {
                    Some(TrayAction::ToggleDisplayMode)
                } else if id == ids.3 {
                    Some(TrayAction::SetIntervalSecs(30))
                } else if id == ids.4 {
                    Some(TrayAction::SetIntervalSecs(60))
                } else if id == ids.5 {
                    Some(TrayAction::SetIntervalSecs(120))
                } else if id == ids.6 {
                    Some(TrayAction::SetIntervalSecs(300))
                } else if id == ids.7 {
                    Some(TrayAction::Quit)
                } else {
                    None
                };
                if let Some(a) = action {
                    let _ = tx.send(a);
                    repaint_ctx.request_repaint();
                }
            }));

            Some(Self {
                _tray: tray,
                action_rx: rx,
            })
        }

        pub fn poll_actions(&self) -> Vec<TrayAction> {
            let mut out = Vec::new();
            while let Ok(a) = self.action_rx.try_recv() {
                out.push(a);
            }
            out
        }

        pub fn update_tooltip(&self, text: &str) {
            let _ = self._tray.set_tooltip(Some(text));
        }
    }

    /// Generate a crisp 32x32 monochrome template ring-gauge icon for macOS menu bar.
    fn make_gauge_icon() -> Option<Icon> {
        let size: usize = 32;
        let mut rgba = vec![0u8; size * size * 4];
        let cx = (size as f32 - 1.0) / 2.0;
        let cy = (size as f32 - 1.0) / 2.0;
        let r_outer = 12.0f32;
        let r_inner = 8.4f32;

        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let angle = dy.atan2(dx); // -PI..PI

                // Outer ring with small bottom-right notch for a modern quota-gauge look.
                let in_ring = dist >= r_inner && dist <= r_outer;
                let in_notch = angle > 0.7 && angle < 1.35;
                // Center dot
                let in_dot = dist <= 3.0;

                if (in_ring && !in_notch) || in_dot {
                    let idx = (y * size + x) * 4;
                    rgba[idx] = 255;
                    rgba[idx + 1] = 255;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                }
            }
        }

        Icon::from_rgba(rgba, size as u32, size as u32).ok()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::TrayAction;

    pub struct TrayController;

    impl TrayController {
        pub fn new(_repaint_ctx: egui::Context) -> Option<Self> {
            Some(Self)
        }

        pub fn poll_actions(&self) -> Vec<TrayAction> {
            Vec::new()
        }

        pub fn update_tooltip(&self, _text: &str) {}
    }
}

pub use imp::TrayController;
