use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;

use crate::config::{EllipsizeConfig, WindowTitleModuleConfig};

pub struct WindowTitleWidget {
    label: gtk4::Label,
    hide_when_empty: bool,
    empty_placeholder: String,
    show_app_id_prefix: bool,
}

impl WindowTitleWidget {
    pub fn new() -> Self {
        let label = gtk4::Label::builder()
            .single_line_mode(true)
            .ellipsize(EllipsizeMode::End)
            .max_width_chars(48)
            .visible(false)
            .css_classes(["window-title"])
            .build();

        Self {
            label,
            hide_when_empty: true,
            empty_placeholder: "Desktop".to_owned(),
            show_app_id_prefix: false,
        }
    }

    pub fn widget(&self) -> &gtk4::Label {
        &self.label
    }

    pub fn apply_config(&mut self, cfg: &WindowTitleModuleConfig) {
        self.label.set_max_width_chars(cfg.max_chars);
        let ellip = match cfg.ellipsize {
            EllipsizeConfig::End => EllipsizeMode::End,
            EllipsizeConfig::Middle => EllipsizeMode::Middle,
            EllipsizeConfig::Start => EllipsizeMode::Start,
            EllipsizeConfig::None => EllipsizeMode::None,
        };
        self.label.set_ellipsize(ellip);
        self.hide_when_empty = cfg.hide_when_empty;
        self.empty_placeholder = cfg.empty_placeholder.clone();
        self.show_app_id_prefix = cfg.show_app_id_prefix;
    }

    pub fn update(&self, title: &str, app_id: &str) {
        let display = if title.is_empty() {
            if self.hide_when_empty {
                ""
            } else {
                self.empty_placeholder.as_str()
            }
        } else if self.show_app_id_prefix && !app_id.is_empty() && app_id != title {
            // Avoid unnecessary allocation when comparing unchanged text below.
            return self.set_display(&format!("{app_id} · {title}"));
        } else {
            title
        };
        self.set_display(display);
    }

    fn set_display(&self, text: &str) {
        if self.label.text().as_str() != text {
            self.label.set_text(text);
        }
        let visible = !text.is_empty();
        if self.label.is_visible() != visible {
            self.label.set_visible(visible);
        }
    }
}
