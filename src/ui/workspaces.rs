use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::anim::{SlidingIndicator, SpringParams};
use crate::config::{Config, WorkspacesConfig};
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
    outer: gtk4::Box,
    indicator: SlidingIndicator,
    strip: gtk4::Box,
    buttons: Vec<RenderedButton>,
    config: WorkspacesConfig,
    scroll_state: Rc<RefCell<ScrollState>>,
}

impl WorkspacesWidget {
    pub fn new(config: &Config) -> Self {
        let strip = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["workspaces-strip"])
            .build();

        let indicator = SlidingIndicator::new();
        indicator.set_child(Some(&strip));

        let outer = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["workspaces"])
            .build();
        outer.append(&indicator);

        let scroll_state = Rc::new(RefCell::new(ScrollState {
            enabled: config.workspaces.scroll_to_switch,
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
        outer.add_controller(scroll_ctrl);

        let mut widget = Self {
            outer,
            indicator,
            strip,
            buttons: Vec::new(),
            config: config.workspaces.clone(),
            scroll_state,
        };
        widget.apply_indicator_config(config);
        widget
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.outer
    }

    pub fn set_config(&mut self, config: &Config, workspaces: &[Workspace]) {
        self.apply_indicator_config(config);
        let ws_changed = self.config != config.workspaces;
        self.scroll_state.borrow_mut().enabled = config.workspaces.scroll_to_switch;
        self.config = config.workspaces.clone();
        if ws_changed {
            self.buttons.clear();
            while let Some(child) = self.strip.first_child() {
                self.strip.remove(&child);
            }
            self.indicator.reset();
        }
        self.update(workspaces);
    }

    fn apply_indicator_config(&mut self, config: &Config) {
        let ind_enabled = config.animations.enabled
            && !config.animations.reduce_motion
            && config.animations.workspace_indicator.enabled;
        let spring = config.animations.resolve_spring(
            Some(&config.animations.workspace_indicator.spring),
            SpringParams::snappy(),
        );
        self.indicator.configure(
            ind_enabled,
            spring,
            config.animations.workspace_indicator.stretch,
            config.animations.speed_multiplier,
            config.theme.pill_radius,
        );
        toggle_class(&self.outer, "has-sliding-indicator", ind_enabled);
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

        let rebuilt = !layout_matches;
        if rebuilt {
            while let Some(child) = self.strip.first_child() {
                self.strip.remove(&child);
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

                self.strip.append(&button);
                self.buttons.push(RenderedButton { id, label, button });
            }
        }

        let mut primary_btn: Option<gtk4::Button> = None;
        for (rendered, ws) in self.buttons.iter().zip(&sorted) {
            toggle_class(&rendered.button, "occupied", ws.active_window_id.is_some());
            toggle_class(&rendered.button, "active", ws.is_active);
            toggle_class(&rendered.button, "focused", ws.is_focused);
            toggle_class(&rendered.button, "urgent", ws.is_urgent);
            if ws.is_focused || (ws.is_active && primary_btn.is_none()) {
                primary_btn = Some(rendered.button.clone());
            }
        }

        if self.indicator.is_enabled() {
            self.indicator.set_target(primary_btn.as_ref(), rebuilt);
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
