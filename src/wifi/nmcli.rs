use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};

use crate::wifi::types::{WifiNetwork, WifiStatus};

/// Splits a terse `nmcli -t` line on unescaped `:` delimiters and unescapes `\:` and `\\`.
pub fn split_nmcli_escaped(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some(next) => current.push(next),
                None => current.push('\\'),
            },
            ':' => {
                fields.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

pub fn is_relevant_monitor_event(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    ["connected", "disconnected", "unavailable", "enabled", "disabled", "wifi"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn run_nmcli(args: &[&str]) -> Result<String, String> {
    let output = Command::new("nmcli")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("gagal menjalankan nmcli: {err}"))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim()
        } else if !stdout.trim().is_empty() {
            stdout.trim()
        } else {
            "perintah nmcli gagal"
        };
        Err(msg.to_owned())
    }
}

pub fn parse_radio_enabled(output: &str) -> bool {
    output.trim().eq_ignore_ascii_case("enabled")
}

pub fn parse_saved_wifi_profiles(output: &str) -> HashSet<String> {
    let mut saved = HashSet::new();
    for line in output.lines() {
        if line.is_empty() {
            continue;
        }
        let fields = split_nmcli_escaped(line);
        if fields.len() >= 2 && fields[1] == "802-11-wireless" && !fields[0].is_empty() {
            saved.insert(fields[0].clone());
        }
    }
    saved
}

pub fn parse_active_status(output: &str) -> Option<WifiStatus> {
    for line in output.lines() {
        if line.is_empty() {
            continue;
        }
        let fields = split_nmcli_escaped(line);
        if fields.len() < 5 || fields[0] != "yes" {
            continue;
        }
        let ssid = fields[1].trim();
        let signal = fields[2].parse::<u8>().ok().map(|s| s.min(100));
        let security = normalize_security(&fields[3]);
        let device = (!fields[4].trim().is_empty()).then(|| fields[4].trim().to_owned());

        return Some(WifiStatus {
            radio_enabled: true,
            connected_ssid: (!ssid.is_empty()).then(|| ssid.to_owned()),
            signal,
            security: (!security.is_empty()).then_some(security),
            device,
        });
    }
    None
}

pub fn parse_wifi_list(output: &str, saved_profiles: &HashSet<String>) -> Vec<WifiNetwork> {
    let mut best_by_ssid: HashMap<String, WifiNetwork> = HashMap::new();

    for line in output.lines() {
        if line.is_empty() {
            continue;
        }
        let fields = split_nmcli_escaped(line);
        if fields.len() < 5 {
            continue;
        }
        let ssid = fields[1].trim();
        if ssid.is_empty() {
            continue;
        }
        let in_use = fields[0] == "yes";
        let signal = fields[2].parse::<u8>().unwrap_or(0).min(100);
        let security = normalize_security(&fields[3]);
        let saved = saved_profiles.contains(ssid);

        let candidate = WifiNetwork {
            ssid: ssid.to_owned(),
            signal,
            security,
            in_use,
            saved,
        };

        match best_by_ssid.get(ssid) {
            Some(existing)
                if (existing.in_use && !candidate.in_use)
                    || (existing.in_use == candidate.in_use
                        && existing.signal >= candidate.signal) => {}
            _ => {
                best_by_ssid.insert(ssid.to_owned(), candidate);
            }
        }
    }

    let mut networks: Vec<WifiNetwork> = best_by_ssid.into_values().collect();
    networks.sort_by(|a, b| {
        b.in_use
            .cmp(&a.in_use)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    networks
}

fn normalize_security(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "--" {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

pub fn query_status() -> WifiStatus {
    let radio_enabled = run_nmcli(&["-t", "-f", "WIFI", "g"])
        .map(|out| parse_radio_enabled(&out))
        .unwrap_or(false);

    if !radio_enabled {
        return WifiStatus::default();
    }

    let list_out = run_nmcli(&[
        "-t",
        "-f",
        "ACTIVE,SSID,SIGNAL,SECURITY,DEVICE",
        "dev",
        "wifi",
        "list",
        "--rescan",
        "no",
    ]);

    match list_out.ok().and_then(|out| parse_active_status(&out)) {
        Some(status) => status,
        None => WifiStatus {
            radio_enabled: true,
            ..WifiStatus::default()
        },
    }
}

pub fn list_saved_profiles() -> HashSet<String> {
    run_nmcli(&["-t", "-f", "NAME,TYPE", "con", "show"])
        .map(|out| parse_saved_wifi_profiles(&out))
        .unwrap_or_default()
}

pub fn list_networks(force_rescan: bool) -> Result<Vec<WifiNetwork>, String> {
    let saved = list_saved_profiles();
    let rescan = if force_rescan { "yes" } else { "no" };
    let output = run_nmcli(&[
        "-t",
        "-f",
        "ACTIVE,SSID,SIGNAL,SECURITY,DEVICE",
        "dev",
        "wifi",
        "list",
        "--rescan",
        rescan,
    ])?;
    Ok(parse_wifi_list(&output, &saved))
}

pub fn toggle_radio(enabled: bool) -> Result<(), String> {
    let state = if enabled { "on" } else { "off" };
    run_nmcli(&["radio", "wifi", state]).map(|_| ())
}

pub fn connect_network(ssid: &str, password: Option<&str>) -> Result<(), String> {
    if let Some(pw) = password {
        return run_nmcli(&["dev", "wifi", "connect", ssid, "password", pw]).map(|_| ());
    }

    let saved = list_saved_profiles();
    if saved.contains(ssid) {
        run_nmcli(&["con", "up", "id", ssid]).map(|_| ())
    } else {
        run_nmcli(&["dev", "wifi", "connect", ssid]).map(|_| ())
    }
}

pub fn disconnect_device(device: &str) -> Result<(), String> {
    run_nmcli(&["dev", "disconnect", device]).map(|_| ())
}

pub fn forget_network(ssid: &str) -> Result<(), String> {
    run_nmcli(&["con", "delete", "id", ssid]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_escaped_colons_and_backslashes() {
        assert_eq!(
            split_nmcli_escaped(r"yes:Home\:5G\\Net:88:WPA2:wlan0"),
            vec!["yes", "Home:5G\\Net", "88", "WPA2", "wlan0"]
        );
        assert_eq!(
            split_nmcli_escaped("no:Cafe::--:wlan0"),
            vec!["no", "Cafe", "", "--", "wlan0"]
        );
    }

    #[test]
    fn deduplicates_ssids_and_sorts_by_active_saved_signal() {
        let output = "\
no:MeshNet:40:WPA2:wlan0
no:MeshNet:78:WPA2:wlan0
yes:Office\\:WiFi:65:WPA2:wlan0
no:GuestOpen:90:--:wlan0
no:HomeSaved:55:WPA2:wlan0
no::99:WPA2:wlan0
";
        let saved = HashSet::from(["HomeSaved".to_owned(), "Office:WiFi".to_owned()]);
        let nets = parse_wifi_list(output, &saved);

        assert_eq!(nets.len(), 4);
        assert_eq!(nets[0].ssid, "Office:WiFi");
        assert!(nets[0].in_use);
        assert_eq!(nets[1].ssid, "HomeSaved");
        assert!(nets[1].saved);
        assert_eq!(nets[2].ssid, "GuestOpen");
        assert!(!nets[2].is_secured());
        assert_eq!(nets[3].ssid, "MeshNet");
        assert_eq!(nets[3].signal, 78);
    }

    #[test]
    fn parses_saved_wifi_profiles_only() {
        let output = "\
Home\\:5G:802-11-wireless
Wired connection 1:802-3-ethernet
Office:802-11-wireless
lo:loopback
";
        let saved = parse_saved_wifi_profiles(output);
        assert!(saved.contains("Home:5G"));
        assert!(saved.contains("Office"));
        assert!(!saved.contains("Wired connection 1"));
    }

    #[test]
    fn parses_active_status_and_radio() {
        assert!(parse_radio_enabled("enabled\n"));
        assert!(!parse_radio_enabled("disabled\n"));

        let output = "\
no:Other:70:WPA2:wlan0
yes:Home\\:5G:85:WPA2:wlan0
";
        let status = parse_active_status(output).unwrap();
        assert!(status.radio_enabled);
        assert_eq!(status.connected_ssid.as_deref(), Some("Home:5G"));
        assert_eq!(status.signal, Some(85));
        assert_eq!(status.security.as_deref(), Some("WPA2"));
        assert_eq!(status.device.as_deref(), Some("wlan0"));
    }
}
