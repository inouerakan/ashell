#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiStatus {
    pub radio_enabled: bool,
    pub connected_ssid: Option<String>,
    pub signal: Option<u8>,
    pub security: Option<String>,
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u8,
    pub security: String,
    pub in_use: bool,
    pub saved: bool,
}

impl WifiNetwork {
    pub fn is_secured(&self) -> bool {
        !self.security.is_empty() && self.security != "--"
    }
}

#[derive(Debug)]
pub enum WifiCommand {
    Scan { force_rescan: bool, generation: u64 },
    ToggleRadio(bool),
    Connect { ssid: String, password: Option<String> },
    Disconnect { device: String },
    Forget { ssid: String },
}

#[derive(Debug)]
pub enum WifiEvent {
    StatusChanged(WifiStatus),
    ScanStarted {
        #[allow(dead_code)]
        generation: u64,
    },
    NetworksUpdated {
        generation: u64,
        networks: Vec<WifiNetwork>,
        #[allow(dead_code)]
        is_final: bool,
    },
    ActionResult {
        ok: bool,
        #[allow(dead_code)]
        ssid: Option<String>,
        message: Option<String>,
    },
}
