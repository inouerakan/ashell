#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayPixmap {
    pub width: i32,
    pub height: i32,
    /// RGBA8888 (non-premultiplied) pixel data, length = width * height * 4.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayItem {
    pub service: String,
    pub bus_name: String,
    pub object_path: String,
    pub id: String,
    pub title: String,
    pub icon_name: String,
    pub icon_theme_path: Option<String>,
    pub icon_pixmap: Option<TrayPixmap>,
    /// Resolved local filesystem path to an icon image (or cached PNG dumped from `icon_pixmap`
    /// under `$XDG_RUNTIME_DIR/shellie-tray/`), ready for `<image src="{{ item.icon_path }}" />`.
    pub icon_path: Option<String>,
    pub tooltip: String,
    pub menu_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuEntry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub is_separator: bool,
}
