use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipboardContent {
    Text {
        text: String,
    },
    Image {
        path: PathBuf,
        mime: String,
        bytes: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: u64,
    pub content: ClipboardContent,
    pub copied_at: u64,
}

#[derive(Debug)]
pub enum ClipboardCommand {
    UpdateMaxEntries(usize),
    Capture,
    Refresh,
    CopyEntry(u64),
    DeleteEntry(u64),
    ClearAll,
}

#[derive(Debug)]
pub enum ClipboardEvent {
    HistoryUpdated(Vec<ClipboardEntry>),
    ActionError(String),
    Copied,
}
