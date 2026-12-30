pub mod ipc;
pub mod types;

pub use ipc::{
    ScreenshotMode, focus_workspace, focus_workspace_down, focus_workspace_up, quit,
    spawn_event_stream, take_screenshot,
};
pub use types::{IpcMessage, NiriEvent, Window, Workspace};
