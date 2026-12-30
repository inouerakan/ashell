use std::process::{Command, Stdio};

use crate::audio::types::{AudioDevice, AudioState};

fn run_pactl(args: &[&str]) -> Result<String, String> {
    let output = Command::new("pactl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("gagal menjalankan pactl: {err}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(stderr.trim().to_owned())
    }
}

/// Parses `pactl get-sink-volume` / `get-source-volume` output, e.g.:
/// `Volume: front-left: 42598 /  65% / -11.21 dB, front-right: 42598 /  65% / -11.21 dB`
pub fn parse_volume_percent(output: &str) -> Option<u8> {
    for token in output.split_whitespace() {
        if let Some(num) = token.strip_suffix('%')
            && let Ok(val) = num.parse::<u16>()
        {
            return Some(val.min(150) as u8);
        }
    }
    None
}

/// Parses `pactl get-sink-mute` / `get-source-mute` output (`Mute: yes` / `Mute: no`).
pub fn parse_mute(output: &str) -> bool {
    output.to_ascii_lowercase().contains("yes")
}

/// Parses `pactl list sinks` or `pactl list sources` text blocks into devices,
/// skipping PulseAudio `.monitor` virtual sources so mic lists stay clean.
pub fn parse_device_list(output: &str, default_name: &str, skip_monitors: bool) -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_desc: Option<String> = None;

    let flush = |devices: &mut Vec<AudioDevice>,
                 name: &mut Option<String>,
                 desc: &mut Option<String>| {
        if let Some(n) = name.take() {
            let d = desc.take().unwrap_or_else(|| n.clone());
            if skip_monitors && n.ends_with(".monitor") {
                return;
            }
            let is_default = n == default_name;
            devices.push(AudioDevice {
                name: n,
                description: d,
                is_default,
            });
        } else {
            *desc = None;
        }
    };

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Sink #") || trimmed.starts_with("Source #") {
            flush(&mut devices, &mut current_name, &mut current_desc);
        } else if let Some(rest) = trimmed.strip_prefix("Name:") {
            current_name = Some(rest.trim().to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("Description:") {
            current_desc = Some(rest.trim().to_owned());
        }
    }
    flush(&mut devices, &mut current_name, &mut current_desc);

    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.description.to_lowercase().cmp(&b.description.to_lowercase()))
    });
    devices
}

pub fn is_relevant_subscribe_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("on sink") || lower.contains("on source") || lower.contains("on server")
}

pub fn query_state() -> AudioState {
    let Ok(sink_vol_out) = run_pactl(&["get-sink-volume", "@DEFAULT_SINK@"]) else {
        return AudioState::default();
    };
    let volume = parse_volume_percent(&sink_vol_out).unwrap_or(0);
    let muted = run_pactl(&["get-sink-mute", "@DEFAULT_SINK@"])
        .map(|s| parse_mute(&s))
        .unwrap_or(false);

    let mic_volume = run_pactl(&["get-source-volume", "@DEFAULT_SOURCE@"])
        .ok()
        .and_then(|s| parse_volume_percent(&s))
        .unwrap_or(0);
    let mic_muted = run_pactl(&["get-source-mute", "@DEFAULT_SOURCE@"])
        .map(|s| parse_mute(&s))
        .unwrap_or(false);

    let default_sink = run_pactl(&["get-default-sink"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let default_source = run_pactl(&["get-default-source"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();

    let sinks = run_pactl(&["list", "sinks"])
        .map(|s| parse_device_list(&s, &default_sink, false))
        .unwrap_or_default();
    let sources = run_pactl(&["list", "sources"])
        .map(|s| parse_device_list(&s, &default_source, true))
        .unwrap_or_default();

    AudioState {
        available: true,
        volume,
        muted,
        mic_volume,
        mic_muted,
        sinks,
        sources,
    }
}

pub fn set_volume(percent: u8) {
    let clamped = percent.min(100);
    let arg = format!("{clamped}%");
    let _ = run_pactl(&["set-sink-volume", "@DEFAULT_SINK@", &arg]);
}

pub fn step_volume(delta: i8) {
    let current = query_state().volume as i16;
    let next = (current + i16::from(delta)).clamp(0, 100) as u8;
    set_volume(next);
}

pub fn toggle_mute() {
    let _ = run_pactl(&["set-sink-mute", "@DEFAULT_SINK@", "toggle"]);
}

pub fn set_mic_volume(percent: u8) {
    let clamped = percent.min(100);
    let arg = format!("{clamped}%");
    let _ = run_pactl(&["set-source-volume", "@DEFAULT_SOURCE@", &arg]);
}

pub fn toggle_mic_mute() {
    let _ = run_pactl(&["set-source-mute", "@DEFAULT_SOURCE@", "toggle"]);
}

pub fn set_default_sink(name: &str) {
    let _ = run_pactl(&["set-default-sink", name]);
}

pub fn set_default_source(name: &str) {
    let _ = run_pactl(&["set-default-source", name]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_volume_and_mute() {
        let sample = "Volume: front-left: 42598 /  65% / -11.21 dB,   front-right: 42598 /  65% / -11.21 dB";
        assert_eq!(parse_volume_percent(sample), Some(65));
        assert!(parse_mute("Mute: yes\n"));
        assert!(!parse_mute("Mute: no\n"));
    }

    #[test]
    fn parses_device_list_and_skips_monitors() {
        let sample = "\
Source #42
\tState: RUNNING
\tName: alsa_output.pci.analog-stereo.monitor
\tDescription: Monitor of Built-in Audio
Source #43
\tState: IDLE
\tName: alsa_input.pci.analog-stereo
\tDescription: Built-in Microphone
Source #44
\tState: IDLE
\tName: bluez_input.00_11
\tDescription: Headset Mic
";
        let devices = parse_device_list(sample, "bluez_input.00_11", true);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "bluez_input.00_11");
        assert!(devices[0].is_default);
        assert_eq!(devices[1].description, "Built-in Microphone");
    }
}
