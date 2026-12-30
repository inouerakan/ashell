pub mod ipc;
pub mod types;

pub use ipc::{ScreenshotMode, focus_workspace, quit, spawn_event_stream, take_screenshot};
pub use types::{IpcMessage, NiriEvent, Window, Workspace};
