use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::config::WorkspacesConfig;
use crate::niri::{Workspace, focus_workspace};

struct RenderedButton {
    id: u64,
    label: String,
    button: gtk4::Button,
}

struct ScrollState {
    enabled: bool,
    ids: Vec<u64>,
    active_id: Option<u64>,
}

pub struct WorkspacesWidget {
    container: gtk4::Box,
    buttons: Vec<RenderedButton>,
    config: WorkspacesConfig,
    scroll_state: Rc<RefCell<ScrollState>>,
}

impl WorkspacesWidget {
    pub fn new(config: WorkspacesConfig) -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["workspaces"])
            .build();

        let scroll_state = Rc::new(RefCell::new(ScrollState {
            enabled: config.scroll_to_switch,
            ids: Vec::new(),
            active_id: None,
        }));

        let scroll_ctrl = gtk4::EventControllerScroll::new(
            gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::DISCRETE,
        );
        let state_cb = Rc::clone(&scroll_state);
        scroll_ctrl.connect_scroll(move |_, _dx, dy| {
            let (enabled, ids, active_id) = {
                let guard = state_cb.borrow();
                (guard.enabled, guard.ids.clone(), guard.active_id)
            };
            if !enabled || ids.len() < 2 || dy == 0.0 {
                return glib::Propagation::Proceed;
            }
            let cur_idx = active_id
                .and_then(|aid| ids.iter().position(|&id| id == aid))
                .unwrap_or(0);
            let next_idx = if dy > 0.0 {
                (cur_idx + 1).min(ids.len() - 1)
            } else {
                cur_idx.saturating_sub(1)
            };
            if next_idx != cur_idx {
                focus_workspace(ids[next_idx]);
            }
            glib::Propagation::Stop
        });
        container.add_controller(scroll_ctrl);

        Self {
            container,
            buttons: Vec::new(),
            config,
            scroll_state,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn set_config(&mut self, config: WorkspacesConfig, workspaces: &[Workspace]) {
        self.scroll_state.borrow_mut().enabled = config.scroll_to_switch;
        self.config = config;
        self.buttons.clear();
        while let Some(child) = self.container.first_child() {
            self.container.remove(&child);
        }
        self.update(workspaces);
    }

    pub fn update(&mut self, workspaces: &[Workspace]) {
        let mut sorted: Vec<&Workspace> = workspaces
            .iter()
            .filter(|ws| {
                !self.config.hide_empty
                    || ws.active_window_id.is_some()
                    || ws.is_active
                    || ws.is_focused
                    || ws.is_urgent
            })
            .collect();
        sorted.sort_by_key(|ws| (ws.output.as_deref().unwrap_or(""), ws.idx, ws.id));

        {
            let mut s = self.scroll_state.borrow_mut();
            s.ids = sorted.iter().map(|w| w.id).collect();
            s.active_id = sorted
                .iter()
                .find(|w| w.is_focused)
                .or_else(|| sorted.iter().find(|w| w.is_active))
                .map(|w| w.id);
        }

        let show_names = self.config.show_names;
        let layout_matches = self.buttons.len() == sorted.len()
            && self
                .buttons
                .iter()
                .zip(&sorted)
                .all(|(btn, ws)| btn.id == ws.id && btn.label == workspace_label(ws, show_names));

        if !layout_matches {
            while let Some(child) = self.container.first_child() {
                self.container.remove(&child);
            }
            self.buttons.clear();

            for ws in &sorted {
                let label = workspace_label(ws, show_names);
                let id = ws.id;
                let button = gtk4::Button::builder()
                    .label(&label)
                    .can_focus(false)
                    .focus_on_click(false)
                    .css_classes(["workspace"])
                    .build();

                if self.config.show_output_tooltip
                    && let Some(output) = &ws.output
                {
                    button.set_tooltip_text(Some(output));
                }

                button.connect_clicked(move |_| {
                    focus_workspace(id);
                });

                self.container.append(&button);
                self.buttons.push(RenderedButton { id, label, button });
            }
        }

        for (rendered, ws) in self.buttons.iter().zip(&sorted) {
            toggle_class(&rendered.button, "occupied", ws.active_window_id.is_some());
            toggle_class(&rendered.button, "active", ws.is_active);
            toggle_class(&rendered.button, "focused", ws.is_focused);
            toggle_class(&rendered.button, "urgent", ws.is_urgent);
        }
    }
}

fn workspace_label(ws: &Workspace, show_names: bool) -> String {
    if show_names
        && let Some(name) = ws.name.as_deref().filter(|n| !n.is_empty())
    {
        return name.to_owned();
    }
    ws.idx.to_string()
}

fn toggle_class(widget: &impl IsA<gtk4::Widget>, class: &str, enabled: bool) {
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
