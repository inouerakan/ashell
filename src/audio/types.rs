#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioState {
    pub available: bool,
    pub volume: u8,
    pub muted: bool,
    pub mic_volume: u8,
    pub mic_muted: bool,
    pub sinks: Vec<AudioDevice>,
    pub sources: Vec<AudioDevice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioOsdKind {
    Output,
    Mic,
}

#[derive(Debug)]
pub enum AudioCommand {
    #[allow(dead_code)]
    Refresh,
    SetVolume(u8),
    StepVolume { delta: i8, show_osd: bool },
    ToggleMute { show_osd: bool },
    SetMicVolume(u8),
    ToggleMicMute { show_osd: bool },
    SetDefaultSink(String),
    SetDefaultSource(String),
}

#[derive(Debug)]
pub enum AudioEvent {
    StateChanged(AudioState),
    OsdNotify {
        kind: AudioOsdKind,
        value: u8,
        muted: bool,
    },
}
