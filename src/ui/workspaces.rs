use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::anim::{SlidingIndicator, SpringParams};
use crate::config::{Config, WorkspaceDisplayMode, WorkspacesModuleConfig};
use crate::niri::{Workspace, focus_workspace};

struct RenderedButton {
    id: u64,
    label: String,
    button: gtk4::Button,
}

struct ScrollState {
    enabled: bool,
    invert: bool,
    ids: Vec<u64>,
    active_id: Option<u64>,
}

pub struct WorkspacesWidget {
    outer: gtk4::Box,
    indicator: SlidingIndicator,
    strip: gtk4::Box,
    buttons: Vec<RenderedButton>,
    config: WorkspacesModuleConfig,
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

        let ws_cfg = &config.bar.modules.workspaces;
        let scroll_state = Rc::new(RefCell::new(ScrollState {
            enabled: ws_cfg.scroll_switch,
            invert: ws_cfg.scroll_invert,
            ids: Vec::new(),
            active_id: None,
        }));

        let scroll_ctrl = gtk4::EventControllerScroll::new(
            gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::DISCRETE,
        );
        let state_cb = Rc::clone(&scroll_state);
        scroll_ctrl.connect_scroll(move |_, _dx, dy| {
            let (enabled, invert, ids, active_id) = {
                let guard = state_cb.borrow();
                (guard.enabled, guard.invert, guard.ids.clone(), guard.active_id)
            };
            if !enabled || ids.len() < 2 || dy == 0.0 {
                return glib::Propagation::Proceed;
            }
            let dir = if invert { -dy } else { dy };
            let cur_idx = active_id
                .and_then(|aid| ids.iter().position(|&id| id == aid))
                .unwrap_or(0);
            let next_idx = if dir > 0.0 {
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
            config: ws_cfg.clone(),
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
        let next_ws = &config.bar.modules.workspaces;
        let ws_changed = self.config != *next_ws;
        {
            let mut s = self.scroll_state.borrow_mut();
            s.enabled = next_ws.scroll_switch;
            s.invert = next_ws.scroll_invert;
        }
        self.config = next_ws.clone();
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
        let is_dot = config.bar.modules.workspaces.display_mode == WorkspaceDisplayMode::Dot;
        let ind_enabled = !is_dot
            && config.animations.enabled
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
            config.geometry.radii.pill_px,
        );
        toggle_class(&self.outer, "has-sliding-indicator", ind_enabled);
    }

    pub fn update(&mut self, workspaces: &[Workspace]) {
        let focused_output = if self.config.per_monitor {
            workspaces
                .iter()
                .find(|w| w.is_focused)
                .and_then(|w| w.output.as_deref())
        } else {
            None
        };

        let mut sorted: Vec<&Workspace> = workspaces
            .iter()
            .filter(|ws| {
                if let Some(out) = focused_output
                    && ws.output.as_deref() != Some(out)
                {
                    return false;
                }
                self.config.show_empty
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

        let mode = self.config.display_mode;
        let layout_matches = self.buttons.len() == sorted.len()
            && self
                .buttons
                .iter()
                .zip(&sorted)
                .all(|(btn, ws)| btn.id == ws.id && btn.label == workspace_label(ws, mode));

        let rebuilt = !layout_matches;
        if rebuilt {
            while let Some(child) = self.strip.first_child() {
                self.strip.remove(&child);
            }
            self.buttons.clear();

            for ws in &sorted {
                let label = workspace_label(ws, mode);
                let id = ws.id;
                let mut classes = vec!["workspace"];
                if mode == WorkspaceDisplayMode::Dot {
                    classes.push("dot-mode");
                }
                let button = if mode == WorkspaceDisplayMode::Dot {
                    gtk4::Button::builder()
                        .can_focus(false)
                        .focus_on_click(false)
                        .css_classes(classes)
                        .build()
                } else {
                    let lbl = gtk4::Label::builder()
                        .label(&label)
                        .halign(gtk4::Align::Center)
                        .valign(gtk4::Align::Center)
                        .xalign(0.5)
                        .yalign(0.5)
                        .build();
                    gtk4::Button::builder()
                        .child(&lbl)
                        .can_focus(false)
                        .focus_on_click(false)
                        .css_classes(classes)
                        .build()
                };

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

pub fn workspace_label(ws: &Workspace, mode: WorkspaceDisplayMode) -> String {
    match mode {
        WorkspaceDisplayMode::Dot => String::new(),
        WorkspaceDisplayMode::Number => ws.idx.to_string(),
        WorkspaceDisplayMode::Name => ws
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .map_or_else(|| ws.idx.to_string(), str::to_owned),
        WorkspaceDisplayMode::Roman => to_roman(ws.idx),
    }
}

fn to_roman(n: u8) -> String {
    const TABLE: &[(u8, &str)] = &[
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut rem = n.max(1);
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while rem >= val {
            out.push_str(sym);
            rem -= val;
        }
    }
    out
}

fn toggle_class(widget: &impl IsA<gtk4::Widget>, class: &str, enabled: bool) {
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_ws(idx: u8, name: Option<&str>) -> Workspace {
        Workspace {
            id: u64::from(idx),
            idx,
            name: name.map(str::to_owned),
            output: Some("eDP-1".to_owned()),
            is_urgent: false,
            is_active: false,
            is_focused: false,
            active_window_id: None,
        }
    }

    #[test]
    fn formats_all_workspace_display_modes() {
        let ws = mk_ws(4, Some("code"));
        assert_eq!(workspace_label(&ws, WorkspaceDisplayMode::Number), "4");
        assert_eq!(workspace_label(&ws, WorkspaceDisplayMode::Dot), "");
        assert_eq!(workspace_label(&ws, WorkspaceDisplayMode::Name), "code");
        assert_eq!(workspace_label(&ws, WorkspaceDisplayMode::Roman), "IV");
        assert_eq!(
            workspace_label(&mk_ws(9, None), WorkspaceDisplayMode::Roman),
            "IX"
        );
    }
}
