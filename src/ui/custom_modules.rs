use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use gtk4::glib;
use gtk4::prelude::*;
use serde::Deserialize;

use crate::config::{CustomModuleConfig, CustomModuleSide};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomOutput {
    pub text: String,
    pub tooltip: Option<String>,
    pub class: Option<String>,
}

#[derive(Deserialize)]
struct JsonOutput {
    text: String,
    tooltip: Option<String>,
    class: Option<String>,
}

/// Parses a custom module line: either JSON `{"text","tooltip","class"}` or plain text.
pub fn parse_custom_line(raw: &str) -> CustomOutput {
    let trimmed = raw.trim();
    if trimmed.starts_with('{')
        && let Ok(parsed) = serde_json::from_str::<JsonOutput>(trimmed)
    {
        return CustomOutput {
            text: parsed.text,
            tooltip: parsed.tooltip,
            class: parsed.class,
        };
    }
    CustomOutput {
        text: trimmed.to_owned(),
        tooltip: None,
        class: None,
    }
}

struct StreamGuard {
    stopping: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl StreamGuard {
    fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Manages user-defined `custom_modules` in the left and right bar slots.
/// Supports one-shot `exec` (at startup & on click) and event-driven line-streaming
/// commands (`stream: true`) with `PR_SET_PDEATHSIG` and zero polling loops.
pub struct CustomModulesHost {
    left_box: gtk4::Box,
    right_box: gtk4::Box,
    active_configs: Vec<CustomModuleConfig>,
    streams: Vec<StreamGuard>,
}

impl CustomModulesHost {
    pub fn new() -> Self {
        let left_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .css_classes(["custom-modules-left"])
            .build();

        let right_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .css_classes(["custom-modules-right"])
            .build();

        Self {
            left_box,
            right_box,
            active_configs: Vec::new(),
            streams: Vec::new(),
        }
    }

    pub fn left_widget(&self) -> &gtk4::Box {
        &self.left_box
    }

    pub fn right_widget(&self) -> &gtk4::Box {
        &self.right_box
    }

    pub fn shutdown(&mut self) {
        for s in &self.streams {
            s.shutdown();
        }
        self.streams.clear();
    }

    pub fn apply(&mut self, modules: &[CustomModuleConfig]) {
        if self.active_configs == modules {
            return;
        }
        self.shutdown();
        clear_box(&self.left_box);
        clear_box(&self.right_box);
        self.active_configs = modules.to_vec();

        let mut left_count = 0;
        let mut right_count = 0;

        for cfg in modules {
            let (pill, label) = build_module_widget(cfg);
            let target = match cfg.side {
                CustomModuleSide::Left => {
                    left_count += 1;
                    &self.left_box
                }
                CustomModuleSide::Right => {
                    right_count += 1;
                    &self.right_box
                }
            };
            target.append(&pill);

            if let Some(exec_cmd) = cfg.exec.as_deref().filter(|s| !s.trim().is_empty()) {
                let (tx, rx) = async_channel::unbounded::<CustomOutput>();
                if cfg.stream {
                    let guard = spawn_stream_command(exec_cmd.to_owned(), tx);
                    self.streams.push(guard);
                } else {
                    spawn_oneshot_command(exec_cmd.to_owned(), tx);
                }

                let pill_cb = pill.clone();
                let label_cb = label.clone();
                glib::spawn_future_local(async move {
                    let mut last_class: Option<String> = None;
                    while let Ok(out) = rx.recv().await {
                        apply_output(&pill_cb, &label_cb, &out, &mut last_class);
                    }
                });
            }

            if let Some(click_cmd) = cfg.on_click.clone().filter(|s| !s.trim().is_empty()) {
                let refresh_exec = if !cfg.stream { cfg.exec.clone() } else { None };
                let pill_cb = pill.clone();
                let label_cb = label.clone();
                let click = gtk4::GestureClick::builder().button(1).build();
                click.connect_released(move |_, _, _, _| {
                    spawn_detached(&click_cmd);
                    if let Some(ref ex) = refresh_exec
                        && !ex.trim().is_empty()
                    {
                        let (tx, rx) = async_channel::unbounded::<CustomOutput>();
                        spawn_oneshot_command(ex.clone(), tx);
                        let p = pill_cb.clone();
                        let l = label_cb.clone();
                        glib::spawn_future_local(async move {
                            let mut last = None;
                            if let Ok(out) = rx.recv().await {
                                apply_output(&p, &l, &out, &mut last);
                            }
                        });
                    }
                });
                pill.add_controller(click);
                pill.set_cursor_from_name(Some("pointer"));
            }

            if let Some(rclick_cmd) = cfg.on_right_click.clone().filter(|s| !s.trim().is_empty()) {
                let click = gtk4::GestureClick::builder().button(3).build();
                click.connect_released(move |_, _, _, _| {
                    spawn_detached(&rclick_cmd);
                });
                pill.add_controller(click);
                pill.set_cursor_from_name(Some("pointer"));
            }
        }

        self.left_box.set_visible(left_count > 0);
        self.right_box.set_visible(right_count > 0);
    }
}

fn build_module_widget(cfg: &CustomModuleConfig) -> (gtk4::Box, gtk4::Label) {
    let pill = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk4::Align::Center)
        .css_classes(["custom-module"])
        .build();
    if !cfg.name.trim().is_empty() {
        let safe_name: String = cfg
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        pill.add_css_class(&format!("custom-{safe_name}"));
    }

    if let Some(icon_name) = cfg.icon.as_deref().filter(|s| !s.trim().is_empty()) {
        let icon = gtk4::Image::builder()
            .icon_name(icon_name)
            .pixel_size(14)
            .valign(gtk4::Align::Center)
            .build();
        pill.append(&icon);
    }

    let initial_text = cfg.text.as_deref().unwrap_or("");
    let label = gtk4::Label::builder()
        .label(initial_text)
        .visible(!initial_text.is_empty())
        .valign(gtk4::Align::Center)
        .css_classes(["custom-module-label"])
        .build();
    pill.append(&label);

    (pill, label)
}

fn apply_output(
    pill: &gtk4::Box,
    label: &gtk4::Label,
    out: &CustomOutput,
    last_class: &mut Option<String>,
) {
    label.set_label(&out.text);
    label.set_visible(!out.text.is_empty());
    if let Some(tt) = &out.tooltip {
        pill.set_tooltip_text(Some(tt));
    }
    if let Some(old) = last_class.take() {
        pill.remove_css_class(&old);
    }
    if let Some(cls) = out.class.as_deref().filter(|s| !s.trim().is_empty()) {
        pill.add_css_class(cls);
        *last_class = Some(cls.to_owned());
    }
}

fn spawn_detached(cmd: &str) {
    let cmd = cmd.to_owned();
    thread::spawn(move || {
        let _ = Command::new("sh")
            .args(["-c", &cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

fn spawn_oneshot_command(cmd: String, tx: async_channel::Sender<CustomOutput>) {
    thread::spawn(move || {
        let Ok(out) = Command::new("sh")
            .args(["-c", &cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(first_line) = text.lines().next() {
            let _ = tx.send_blocking(parse_custom_line(first_line));
        }
    });
}

fn spawn_stream_command(cmd: String, tx: async_channel::Sender<CustomOutput>) -> StreamGuard {
    let stopping = Arc::new(AtomicBool::new(false));
    let child_arc: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

    let stop_clone = Arc::clone(&stopping);
    let child_clone = Arc::clone(&child_arc);
    let _ = thread::Builder::new()
        .name("custom-module-stream".into())
        .spawn(move || {
            let mut proc_cmd = Command::new("sh");
            proc_cmd
                .args(["-c", &cmd])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            crate::util::process::set_parent_death_signal(&mut proc_cmd);

            let Ok(mut child) = proc_cmd.spawn() else {
                return;
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };

            if let Ok(mut guard) = child_clone.lock() {
                if stop_clone.load(Ordering::SeqCst) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                *guard = Some(child);
            }

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            while !stop_clone.load(Ordering::SeqCst) {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send_blocking(parse_custom_line(&line)).is_err() {
                            break;
                        }
                    }
                }
            }

            if let Ok(mut guard) = child_clone.lock()
                && let Some(mut c) = guard.take()
            {
                let _ = c.kill();
                let _ = c.wait();
            }
        });

    StreamGuard {
        stopping,
        child: child_arc,
    }
}

fn clear_box(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_and_plain_custom_module_lines() {
        let json = parse_custom_line(
            r#"{"text":"42°C","tooltip":"CPU Temp","class":"warm"}"#,
        );
        assert_eq!(json.text, "42°C");
        assert_eq!(json.tooltip.as_deref(), Some("CPU Temp"));
        assert_eq!(json.class.as_deref(), Some("warm"));

        let plain = parse_custom_line("  Up 2h  \n");
        assert_eq!(plain.text, "Up 2h");
        assert_eq!(plain.tooltip, None);
        assert_eq!(plain.class, None);
    }
}
