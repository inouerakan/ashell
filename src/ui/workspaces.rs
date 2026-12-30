use gtk4::prelude::*;

use crate::niri::{Workspace, focus_workspace};

struct RenderedButton {
    id: u64,
    label: String,
    button: gtk4::Button,
}

pub struct WorkspacesWidget {
    container: gtk4::Box,
    buttons: Vec<RenderedButton>,
}

impl WorkspacesWidget {
    pub fn new() -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["workspaces"])
            .build();

        Self {
            container,
            buttons: Vec::new(),
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn update(&mut self, workspaces: &[Workspace]) {
        let mut sorted: Vec<&Workspace> = workspaces.iter().collect();
        sorted.sort_by_key(|ws| (ws.output.as_deref().unwrap_or(""), ws.idx, ws.id));

        let layout_matches = self.buttons.len() == sorted.len()
            && self
                .buttons
                .iter()
                .zip(&sorted)
                .all(|(btn, ws)| btn.id == ws.id && btn.label == workspace_label(ws));

        if !layout_matches {
            while let Some(child) = self.container.first_child() {
                self.container.remove(&child);
            }
            self.buttons.clear();

            for ws in &sorted {
                let label = workspace_label(ws);
                let id = ws.id;
                let button = gtk4::Button::builder()
                    .label(&label)
                    .can_focus(false)
                    .focus_on_click(false)
                    .css_classes(["workspace"])
                    .build();

                if let Some(output) = &ws.output {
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

fn workspace_label(ws: &Workspace) -> String {
    ws.name
        .as_deref()
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| ws.idx.to_string())
}

fn toggle_class(widget: &impl IsA<gtk4::Widget>, class: &str, enabled: bool) {
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
