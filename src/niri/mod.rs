pub mod ipc;
pub mod types;

pub use ipc::{focus_workspace, spawn_event_stream};
pub use types::{IpcMessage, NiriEvent, Window, Workspace};
