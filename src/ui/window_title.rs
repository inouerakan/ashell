use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;

pub struct WindowTitleWidget {
    label: gtk4::Label,
}

impl WindowTitleWidget {
    pub fn new() -> Self {
        let label = gtk4::Label::builder()
            .single_line_mode(true)
            .ellipsize(EllipsizeMode::End)
            .max_width_chars(64)
            .visible(false)
            .css_classes(["window-title"])
            .build();

        Self { label }
    }

    pub fn widget(&self) -> &gtk4::Label {
        &self.label
    }

    pub fn set_max_width_chars(&self, chars: i32) {
        self.label.set_max_width_chars(chars);
    }

    pub fn update(&self, title: &str) {
        if self.label.text().as_str() != title {
            self.label.set_text(title);
        }
        let visible = !title.is_empty();
        if self.label.is_visible() != visible {
            self.label.set_visible(visible);
        }
    }
}
