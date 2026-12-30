pub mod clock;
pub mod css;
pub mod wallpaper_picker;
pub mod window_title;
pub mod workspaces;

use std::collections::HashMap;

use gtk4::prelude::*;

use crate::niri::{IpcMessage, NiriEvent, Window, Workspace};
use crate::ui::clock::ClockWidget;
use crate::ui::window_title::WindowTitleWidget;
use crate::ui::workspaces::WorkspacesWidget;

#[derive(Default)]
struct BarState {
    workspaces: Vec<Workspace>,
    windows: HashMap<u64, Window>,
    focused_window_id: Option<u64>,
}

impl BarState {
    fn clear(&mut self) {
        self.workspaces.clear();
        self.windows.clear();
        self.focused_window_id = None;
    }

    fn apply(&mut self, event: NiriEvent) -> (bool, bool) {
        match event {
            NiriEvent::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces;
                (true, false)
            }
            NiriEvent::WorkspaceUrgencyChanged { id, urgent } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id) {
                    ws.is_urgent = urgent;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WorkspaceActivated { id, focused } => {
                let target_output = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == id)
                    .and_then(|w| w.output.clone());

                for ws in &mut self.workspaces {
                    if ws.output == target_output {
                        ws.is_active = ws.id == id;
                    }
                    if focused {
                        ws.is_focused = ws.id == id;
                    }
                }
                (true, false)
            }
            NiriEvent::WorkspaceActiveWindowChanged {
                workspace_id,
                active_window_id,
            } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    ws.active_window_id = active_window_id;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WindowsChanged { windows } => {
                self.focused_window_id = windows.iter().find(|w| w.is_focused).map(|w| w.id);
                self.windows = windows.into_iter().map(|w| (w.id, w)).collect();
                (false, true)
            }
            NiriEvent::WindowOpenedOrChanged { window } => {
                if window.is_focused {
                    for existing in self.windows.values_mut() {
                        existing.is_focused = false;
                    }
                    self.focused_window_id = Some(window.id);
                } else if self.focused_window_id == Some(window.id) {
                    self.focused_window_id = None;
                }
                self.windows.insert(window.id, window);
                (false, true)
            }
            NiriEvent::WindowClosed { id } => {
                let removed = self.windows.remove(&id).is_some();
                if self.focused_window_id == Some(id) {
                    self.focused_window_id = None;
                }
                (false, removed)
            }
            NiriEvent::WindowFocusChanged { id } => {
                self.focused_window_id = id;
                for win in self.windows.values_mut() {
                    win.is_focused = Some(win.id) == id;
                }
                (false, true)
            }
        }
    }

    fn active_window_title(&self) -> &str {
        let focused = self
            .focused_window_id
            .and_then(|id| self.windows.get(&id))
            .or_else(|| self.windows.values().find(|w| w.is_focused));

        let Some(window) = focused else {
            return "";
        };

        window
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .or_else(|| window.app_id.as_deref().filter(|a| !a.is_empty()))
            .unwrap_or("")
    }
}

pub struct StatusBar {
    root: gtk4::CenterBox,
    wallpaper_trigger: gtk4::Button,
    workspaces: WorkspacesWidget,
    window_title: WindowTitleWidget,
    _clock: ClockWidget,
    state: BarState,
}

impl StatusBar {
    pub fn new(on_toggle_wallpaper: impl Fn() + 'static) -> Self {
        let wallpaper_trigger = gtk4::Button::builder()
            .icon_name("image-x-generic-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Ganti wallpaper")
            .css_classes(["wallpaper-trigger"])
            .build();
        wallpaper_trigger.connect_clicked(move |_| {
            on_toggle_wallpaper();
        });

        let workspaces = WorkspacesWidget::new();
        let window_title = WindowTitleWidget::new();
        let clock = ClockWidget::new();

        let left = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["bar-left"])
            .build();
        left.append(&wallpaper_trigger);
        left.append(workspaces.widget());

        let root = gtk4::CenterBox::builder()
            .css_classes(["bar"])
            .start_widget(&left)
            .center_widget(window_title.widget())
            .end_widget(clock.widget())
            .build();

        Self {
            root,
            wallpaper_trigger,
            workspaces,
            window_title,
            _clock: clock,
            state: BarState::default(),
        }
    }

    pub fn widget(&self) -> &gtk4::CenterBox {
        &self.root
    }

    pub fn set_wallpaper_open(&self, open: bool) {
        if open {
            self.wallpaper_trigger.add_css_class("active");
        } else {
            self.wallpaper_trigger.remove_css_class("active");
        }
    }

    pub fn handle_message(&mut self, msg: IpcMessage) {
        match msg {
            IpcMessage::Event(event) => {
                let (update_ws, update_title) = self.state.apply(event);
                if update_ws {
                    self.workspaces.update(&self.state.workspaces);
                }
                if update_title {
                    self.window_title.update(self.state.active_window_title());
                }
            }
            IpcMessage::Disconnected => {
                self.state.clear();
                self.workspaces.update(&self.state.workspaces);
                self.window_title.update("");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: u64, idx: u8, output: &str, is_active: bool, is_focused: bool) -> Workspace {
        Workspace {
            id,
            idx,
            name: None,
            output: Some(output.to_owned()),
            is_urgent: false,
            is_active,
            is_focused,
            active_window_id: None,
        }
    }

    #[test]
    fn workspace_activation_scopes_active_per_output() {
        let mut state = BarState::default();
        state.apply(NiriEvent::WorkspacesChanged {
            workspaces: vec![
                ws(1, 1, "eDP-1", true, true),
                ws(2, 2, "eDP-1", false, false),
                ws(3, 1, "HDMI-A-1", true, false),
            ],
        });

        state.apply(NiriEvent::WorkspaceActivated {
            id: 2,
            focused: false,
        });

        assert!(!state.workspaces[0].is_active);
        assert!(state.workspaces[1].is_active);
        assert!(state.workspaces[2].is_active);
        assert!(state.workspaces[0].is_focused);
        assert!(!state.workspaces[1].is_focused);

        state.apply(NiriEvent::WorkspaceActivated {
            id: 3,
            focused: true,
        });

        assert!(state.workspaces[2].is_focused);
        assert!(!state.workspaces[0].is_focused);
    }

    #[test]
    fn active_window_title_fallback_and_close() {
        let mut state = BarState::default();
        state.apply(NiriEvent::WindowsChanged {
            windows: vec![
                Window {
                    id: 1,
                    title: Some("Editor".to_owned()),
                    app_id: Some("helix".to_owned()),
                    is_focused: true,
                },
                Window {
                    id: 2,
                    title: None,
                    app_id: Some("foot".to_owned()),
                    is_focused: false,
                },
            ],
        });
        assert_eq!(state.active_window_title(), "Editor");

        state.apply(NiriEvent::WindowFocusChanged { id: Some(2) });
        assert_eq!(state.active_window_title(), "foot");

        state.apply(NiriEvent::WindowClosed { id: 2 });
        assert_eq!(state.active_window_title(), "");
    }
}
