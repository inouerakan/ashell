use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize)]
pub struct Workspace {
    pub id: u64,
    pub idx: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub is_urgent: bool,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub active_window_id: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Window {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub is_focused: bool,
}

#[derive(Debug, Clone)]
pub enum NiriEvent {
    WorkspacesChanged {
        workspaces: Vec<Workspace>,
    },
    WorkspaceUrgencyChanged {
        id: u64,
        urgent: bool,
    },
    WorkspaceActivated {
        id: u64,
        focused: bool,
    },
    WorkspaceActiveWindowChanged {
        workspace_id: u64,
        active_window_id: Option<u64>,
    },
    WindowsChanged {
        windows: Vec<Window>,
    },
    WindowOpenedOrChanged {
        window: Window,
    },
    WindowClosed {
        id: u64,
    },
    WindowFocusChanged {
        id: Option<u64>,
    },
}

#[derive(Debug, Clone)]
pub enum IpcMessage {
    Event(NiriEvent),
    Disconnected,
}

#[derive(Deserialize)]
struct WorkspacesChangedPayload {
    workspaces: Vec<Workspace>,
}

#[derive(Deserialize)]
struct WorkspaceUrgencyChangedPayload {
    id: u64,
    urgent: bool,
}

#[derive(Deserialize)]
struct WorkspaceActivatedPayload {
    id: u64,
    focused: bool,
}

#[derive(Deserialize)]
struct WorkspaceActiveWindowChangedPayload {
    workspace_id: u64,
    active_window_id: Option<u64>,
}

#[derive(Deserialize)]
struct WindowsChangedPayload {
    windows: Vec<Window>,
}

#[derive(Deserialize)]
struct WindowOpenedOrChangedPayload {
    window: Window,
}

#[derive(Deserialize)]
struct WindowClosedPayload {
    id: u64,
}

#[derive(Deserialize)]
struct WindowFocusChangedPayload {
    id: Option<u64>,
}

/// Parses one JSON line emitted by Niri's `EventStream`.
/// Unknown event variants are ignored so newer Niri versions remain compatible.
pub fn parse_event(line: &str) -> Result<Option<NiriEvent>, serde_json::Error> {
    let value: Value = serde_json::from_str(line)?;
    let Value::Object(map) = value else {
        return Ok(None);
    };
    let Some((variant, payload)) = map.into_iter().next() else {
        return Ok(None);
    };

    match variant.as_str() {
        "WorkspacesChanged" => {
            let p: WorkspacesChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WorkspacesChanged {
                workspaces: p.workspaces,
            }))
        }
        "WorkspaceUrgencyChanged" => {
            let p: WorkspaceUrgencyChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WorkspaceUrgencyChanged {
                id: p.id,
                urgent: p.urgent,
            }))
        }
        "WorkspaceActivated" => {
            let p: WorkspaceActivatedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WorkspaceActivated {
                id: p.id,
                focused: p.focused,
            }))
        }
        "WorkspaceActiveWindowChanged" => {
            let p: WorkspaceActiveWindowChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WorkspaceActiveWindowChanged {
                workspace_id: p.workspace_id,
                active_window_id: p.active_window_id,
            }))
        }
        "WindowsChanged" => {
            let p: WindowsChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WindowsChanged { windows: p.windows }))
        }
        "WindowOpenedOrChanged" => {
            let p: WindowOpenedOrChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WindowOpenedOrChanged { window: p.window }))
        }
        "WindowClosed" => {
            let p: WindowClosedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WindowClosed { id: p.id }))
        }
        "WindowFocusChanged" => {
            let p: WindowFocusChangedPayload = serde_json::from_value(payload)?;
            Ok(Some(NiriEvent::WindowFocusChanged { id: p.id }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_workspaces_changed() {
        let raw = r#"{"WorkspacesChanged":{"workspaces":[{"id":3,"idx":1,"name":"dev","output":"eDP-1","is_urgent":false,"is_active":true,"is_focused":true,"active_window_id":10}]}}"#;
        let event = parse_event(raw).unwrap().unwrap();
        match event {
            NiriEvent::WorkspacesChanged { workspaces } => {
                assert_eq!(workspaces.len(), 1);
                assert_eq!(workspaces[0].id, 3);
                assert_eq!(workspaces[0].idx, 1);
                assert_eq!(workspaces[0].name.as_deref(), Some("dev"));
                assert_eq!(workspaces[0].output.as_deref(), Some("eDP-1"));
                assert!(workspaces[0].is_focused);
                assert_eq!(workspaces[0].active_window_id, Some(10));
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn parses_window_focus_changed_null_and_id() {
        match parse_event(r#"{"WindowFocusChanged":{"id":null}}"#)
            .unwrap()
            .unwrap()
        {
            NiriEvent::WindowFocusChanged { id } => assert_eq!(id, None),
            other => panic!("unexpected event: {other:?}"),
        }

        match parse_event(r#"{"WindowFocusChanged":{"id":42}}"#)
            .unwrap()
            .unwrap()
        {
            NiriEvent::WindowFocusChanged { id } => assert_eq!(id, Some(42)),
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn ignores_unknown_event_variants() {
        assert!(
            parse_event(r#"{"OverviewOpenedOrClosed":{"is_open":true}}"#)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_event(r#"{"SomeFutureNiriEvent":{"foo":"bar"}}"#)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn parses_window_opened_or_changed_with_extra_fields() {
        let raw = r#"{"WindowOpenedOrChanged":{"window":{"id":14,"title":"Terminal","app_id":"foot","workspace_id":2,"is_focused":true,"is_floating":false,"layout":{"tile_size":[800.0,600.0]}}}}"#;
        match parse_event(raw).unwrap().unwrap() {
            NiriEvent::WindowOpenedOrChanged { window } => {
                assert_eq!(window.id, 14);
                assert_eq!(window.title.as_deref(), Some("Terminal"));
                assert_eq!(window.app_id.as_deref(), Some("foot"));
                assert!(window.is_focused);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
