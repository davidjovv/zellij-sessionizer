use crate::commands::{build_fzf_command, build_scan_command, ShellCommand};
use crate::config::Config;
use crate::entries::{
    build_entries, format_fzf_lines, parse_selection_id, ActiveSession, CandidateEntry, EntryKind,
};

pub const SCAN_ROLE: &str = "scan";
pub const PICKER_ROLE: &str = "fzf-picker";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    PermissionsResult {
        granted: bool,
    },
    SessionUpdate {
        active: Vec<ActiveSession>,
        exited: Vec<String>,
    },
    OpenRequested,
    DirectLaunch,
    ScanFinished {
        request_id: u64,
        stdout: String,
    },
    SelectionReceived {
        token: String,
        payload: String,
    },
    PickerPaneOpened {
        pane_id: u32,
    },
    PickerOpenFailed,
    PaneClosed {
        pane_id: u32,
    },
    CommandPaneExited {
        pane_id: u32,
        exit_code: Option<i32>,
        role: Option<String>,
        token: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    HideSelf,
    RunScan {
        command: ShellCommand,
        request_id: u64,
    },
    OpenFzfPane {
        command: ShellCommand,
        token: String,
    },
    ClosePane {
        pane_id: u32,
    },
    SwitchSession {
        name: String,
    },
    SwitchSessionWithCwd {
        name: String,
        cwd: String,
    },
    LogError {
        message: String,
    },
}

#[derive(Debug, Clone)]
enum Phase {
    AwaitingPermissions,
    Idle,
    Scanning {
        request_id: u64,
        scan_paths: Option<Vec<String>>,
    },
    PickerOpen {
        pane_id: Option<u32>,
        token: String,
        entries: Vec<CandidateEntry>,
    },
}

#[derive(Debug, Clone)]
pub struct SessionizerState {
    config: Config,
    phase: Phase,
    has_session_update: bool,
    active_sessions: Vec<ActiveSession>,
    exited_sessions: Vec<String>,
    pending_open: bool,
    direct_launch: bool,
    next_request_id: u64,
    next_token: u64,
    last_closed_pane_id: Option<u32>,
}

impl SessionizerState {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            phase: Phase::AwaitingPermissions,
            has_session_update: false,
            active_sessions: Vec::new(),
            exited_sessions: Vec::new(),
            pending_open: false,
            direct_launch: false,
            next_request_id: 0,
            next_token: 0,
            last_closed_pane_id: None,
        }
    }

    pub fn handle(&mut self, event: AppEvent) -> Vec<Action> {
        match event {
            AppEvent::PermissionsResult { granted } => self.on_permissions(granted),
            AppEvent::SessionUpdate { active, exited } => self.on_session_update(active, exited),
            AppEvent::OpenRequested => self.on_open_requested(false),
            AppEvent::DirectLaunch => self.on_open_requested(true),
            AppEvent::ScanFinished { request_id, stdout } => {
                self.on_scan_finished(request_id, &stdout)
            }
            AppEvent::SelectionReceived { token, payload } => {
                self.on_selection_received(&token, &payload)
            }
            AppEvent::PickerPaneOpened { pane_id } => {
                if let Phase::PickerOpen { pane_id: slot, .. } = &mut self.phase {
                    *slot = Some(pane_id);
                }
                Vec::new()
            }
            AppEvent::PickerOpenFailed => {
                if matches!(self.phase, Phase::PickerOpen { .. }) {
                    self.phase = Phase::Idle;
                    vec![Action::LogError {
                        message: "failed to open floating fzf pane".to_string(),
                    }]
                } else {
                    Vec::new()
                }
            }
            AppEvent::PaneClosed { pane_id } => {
                if matches!(
                    self.phase,
                    Phase::PickerOpen {
                        pane_id: Some(open_id),
                        ..
                    } if open_id == pane_id
                ) {
                    self.phase = Phase::Idle;
                    self.last_closed_pane_id = Some(pane_id);
                }
                Vec::new()
            }
            AppEvent::CommandPaneExited {
                pane_id,
                exit_code,
                role,
                token,
            } => self.on_command_pane_exited(pane_id, exit_code, role.as_deref(), token.as_deref()),
        }
    }

    fn on_permissions(&mut self, granted: bool) -> Vec<Action> {
        if !granted {
            let should_hide = std::mem::take(&mut self.direct_launch);
            self.pending_open = false;
            let mut actions = Vec::new();
            if should_hide {
                actions.push(Action::HideSelf);
            }
            actions.push(Action::LogError {
                message: "required Zellij permissions were denied".to_string(),
            });
            return actions;
        }

        if !matches!(self.phase, Phase::AwaitingPermissions) {
            return Vec::new();
        }

        self.phase = Phase::Idle;
        let mut actions = Vec::new();
        let should_hide = std::mem::take(&mut self.direct_launch);
        let should_open = std::mem::take(&mut self.pending_open) || should_hide;
        if should_hide {
            actions.push(Action::HideSelf);
        }
        if should_open {
            actions.push(self.start_scan());
        }
        actions
    }

    fn on_open_requested(&mut self, is_direct_launch: bool) -> Vec<Action> {
        match self.phase {
            Phase::AwaitingPermissions => {
                self.pending_open = true;
                if is_direct_launch {
                    self.direct_launch = true;
                }
                Vec::new()
            }
            Phase::Idle => {
                let mut actions = Vec::new();
                if is_direct_launch {
                    actions.push(Action::HideSelf);
                }
                actions.push(self.start_scan());
                actions
            }
            Phase::Scanning { .. } | Phase::PickerOpen { .. } => {
                if is_direct_launch {
                    vec![Action::HideSelf]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn start_scan(&mut self) -> Action {
        self.next_request_id += 1;
        let request_id = self.next_request_id;
        self.phase = Phase::Scanning {
            request_id,
            scan_paths: None,
        };
        Action::RunScan {
            command: build_scan_command(&self.config),
            request_id,
        }
    }

    fn on_session_update(&mut self, active: Vec<ActiveSession>, exited: Vec<String>) -> Vec<Action> {
        self.active_sessions = active;
        self.exited_sessions = exited;
        self.has_session_update = true;

        let ready_paths = match &mut self.phase {
            Phase::Scanning { scan_paths, .. } => scan_paths.take(),
            _ => None,
        };

        if let Some(paths) = ready_paths {
            vec![self.open_picker(paths)]
        } else {
            Vec::new()
        }
    }

    fn on_scan_finished(&mut self, request_id: u64, stdout: &str) -> Vec<Action> {
        let matches_active = matches!(
            self.phase,
            Phase::Scanning {
                request_id: active_id,
                ..
            } if active_id == request_id
        );
        if !matches_active {
            return Vec::new();
        }

        let paths: Vec<String> = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect();

        if self.has_session_update {
            vec![self.open_picker(paths)]
        } else {
            self.phase = Phase::Scanning {
                request_id,
                scan_paths: Some(paths),
            };
            Vec::new()
        }
    }

    fn open_picker(&mut self, discovered_paths: Vec<String>) -> Action {
        self.next_token += 1;
        let token = self.next_token.to_string();
        let entries = build_entries(
            &self.active_sessions,
            &self.exited_sessions,
            &discovered_paths,
        );
        let payload = format_fzf_lines(&entries);
        let command = build_fzf_command(&self.config, &payload, &token);
        self.phase = Phase::PickerOpen {
            pane_id: None,
            token: token.clone(),
            entries,
        };
        Action::OpenFzfPane { command, token }
    }

    fn on_selection_received(&mut self, token: &str, payload: &str) -> Vec<Action> {
        let token_matches = matches!(
            &self.phase,
            Phase::PickerOpen {
                token: active_token,
                ..
            } if active_token == token
        );
        if !token_matches {
            return Vec::new();
        }

        let prev = std::mem::replace(&mut self.phase, Phase::Idle);
        let Phase::PickerOpen {
            pane_id, entries, ..
        } = prev
        else {
            return Vec::new();
        };

        let mut actions = Vec::new();
        if let Some(id) = pane_id {
            self.last_closed_pane_id = Some(id);
            actions.push(Action::ClosePane { pane_id: id });
        }

        let Some(entry_id) = parse_selection_id(payload) else {
            return actions;
        };
        let Some(entry) = entries.into_iter().find(|e| e.id == entry_id) else {
            return actions;
        };

        match entry.kind {
            EntryKind::Active {
                is_current: true, ..
            } => {}
            EntryKind::Active {
                is_current: false, ..
            }
            | EntryKind::Exited => {
                actions.push(Action::SwitchSession {
                    name: entry.session_name,
                });
            }
            EntryKind::Repo { path } => {
                actions.push(Action::SwitchSessionWithCwd {
                    name: entry.session_name,
                    cwd: path,
                });
            }
        }

        actions
    }

    fn on_command_pane_exited(
        &mut self,
        pane_id: u32,
        exit_code: Option<i32>,
        role: Option<&str>,
        token: Option<&str>,
    ) -> Vec<Action> {
        let matches_open = match &self.phase {
            Phase::PickerOpen {
                pane_id: open_id,
                token: active_token,
                ..
            } => {
                *open_id == Some(pane_id)
                    || (role == Some(PICKER_ROLE) && token == Some(active_token.as_str()))
            }
            _ => false,
        };

        if matches_open {
            self.phase = Phase::Idle;
            let mut actions = Vec::new();
            if exit_code == Some(127) {
                actions.push(Action::LogError {
                    message: "fzf binary not found on PATH (exit code 127)".to_string(),
                });
            }
            if self.last_closed_pane_id != Some(pane_id) {
                self.last_closed_pane_id = Some(pane_id);
                actions.push(Action::ClosePane { pane_id });
            }
            return actions;
        }

        if role == Some(PICKER_ROLE) && self.last_closed_pane_id != Some(pane_id) {
            self.last_closed_pane_id = Some(pane_id);
            return vec![Action::ClosePane { pane_id }];
        }

        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn test_config() -> Config {
        let mut map = BTreeMap::new();
        map.insert("search_paths".into(), "/home/u/Projects".into());
        Config::from_map(&map, None)
    }

    fn sample_sessions() -> AppEvent {
        AppEvent::SessionUpdate {
            active: vec![
                ActiveSession {
                    name: "Projects".into(),
                    tab_count: 1,
                    is_current: true,
                },
                ActiveSession {
                    name: "backend".into(),
                    tab_count: 2,
                    is_current: false,
                },
            ],
            exited: vec!["old".into()],
        }
    }

    #[test]
    fn cold_start_buffers_open_until_permissions_sessions_and_scan_ready() {
        let mut st = SessionizerState::new(test_config());
        assert!(st.handle(AppEvent::OpenRequested).is_empty());

        let actions = st.handle(AppEvent::PermissionsResult { granted: true });
        assert!(matches!(
            actions.as_slice(),
            [Action::RunScan { request_id: 1, .. }]
        ));

        assert!(st
            .handle(AppEvent::ScanFinished {
                request_id: 1,
                stdout: "/home/u/Projects/client\n".into(),
            })
            .is_empty());

        let actions = st.handle(sample_sessions());
        assert!(matches!(actions.as_slice(), [Action::OpenFzfPane { token, .. }] if token == "1"));
    }

    #[test]
    fn direct_launch_hides_self_on_permission_grant_and_when_already_idle() {
        let mut st = SessionizerState::new(test_config());
        assert!(st.handle(AppEvent::DirectLaunch).is_empty());
        let actions = st.handle(AppEvent::PermissionsResult { granted: true });
        assert!(matches!(
            actions.as_slice(),
            [Action::HideSelf, Action::RunScan { request_id: 1, .. }]
        ));

        st.handle(sample_sessions());
        st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 7 });
        st.handle(AppEvent::CommandPaneExited {
            pane_id: 7,
            exit_code: Some(130),
            role: Some(PICKER_ROLE.into()),
            token: Some("1".into()),
        });
        let again = st.handle(AppEvent::DirectLaunch);
        assert!(matches!(
            again.as_slice(),
            [Action::HideSelf, Action::RunScan { request_id: 2, .. }]
        ));
    }

    #[test]
    fn selecting_repo_switches_with_cwd_and_closes_pane() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());
        let _ = st.handle(AppEvent::OpenRequested);
        let open_actions = st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: "/home/u/Projects/client\n".into(),
        });
        let token = match &open_actions[0] {
            Action::OpenFzfPane { token, .. } => token.clone(),
            other => panic!("expected OpenFzfPane, got {other:?}"),
        };
        st.handle(AppEvent::PickerPaneOpened { pane_id: 99 });

        assert!(st.handle(AppEvent::OpenRequested).is_empty());

        assert!(st
            .handle(AppEvent::SelectionReceived {
                token: "wrong".into(),
                payload: "3\t[repo] client".into(),
            })
            .is_empty());

        let actions = st.handle(AppEvent::SelectionReceived {
            token,
            payload: "3\t[repo] client".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [
                Action::ClosePane { pane_id: 99 },
                Action::SwitchSessionWithCwd { name, cwd }
            ] if name == "client" && cwd == "/home/u/Projects/client"
        ));
    }

    #[test]
    fn selecting_active_or_current_session_switches_or_noops() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());

        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 10 });
        let actions = st.handle(AppEvent::SelectionReceived {
            token: "1".into(),
            payload: "0\t[active] backend".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::ClosePane { pane_id: 10 }, Action::SwitchSession { name }] if name == "backend"
        ));

        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished {
            request_id: 2,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 11 });
        let actions = st.handle(AppEvent::SelectionReceived {
            token: "2".into(),
            payload: "1\t[current] Projects".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::ClosePane { pane_id: 11 }]
        ));
    }

    #[test]
    fn esc_cancel_and_missing_fzf_close_pane_and_return_to_idle() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());
        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 55 });

        let actions = st.handle(AppEvent::CommandPaneExited {
            pane_id: 55,
            exit_code: Some(130),
            role: Some(PICKER_ROLE.into()),
            token: Some("1".into()),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::ClosePane { pane_id: 55 }]
        ));

        let next = st.handle(AppEvent::OpenRequested);
        assert!(matches!(
            next.as_slice(),
            [Action::RunScan { request_id: 2, .. }]
        ));

        st.handle(AppEvent::ScanFinished {
            request_id: 2,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 56 });
        let actions = st.handle(AppEvent::CommandPaneExited {
            pane_id: 56,
            exit_code: Some(127),
            role: Some(PICKER_ROLE.into()),
            token: Some("2".into()),
        });
        assert!(matches!(
            actions.as_slice(),
            [Action::LogError { .. }, Action::ClosePane { pane_id: 56 }]
        ));
    }

    #[test]
    fn picker_open_failed_and_pane_closed_reset_to_idle() {
        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());

        st.handle(AppEvent::OpenRequested);
        st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: String::new(),
        });
        let failed = st.handle(AppEvent::PickerOpenFailed);
        assert!(matches!(failed.as_slice(), [Action::LogError { .. }]));

        let retry = st.handle(AppEvent::OpenRequested);
        assert!(matches!(
            retry.as_slice(),
            [Action::RunScan { request_id: 2, .. }]
        ));

        st.handle(AppEvent::ScanFinished {
            request_id: 2,
            stdout: String::new(),
        });
        st.handle(AppEvent::PickerPaneOpened { pane_id: 77 });
        let closed = st.handle(AppEvent::PaneClosed { pane_id: 77 });
        assert!(closed.is_empty());

        let reopen = st.handle(AppEvent::OpenRequested);
        assert!(matches!(
            reopen.as_slice(),
            [Action::RunScan { request_id: 3, .. }]
        ));
    }

    #[test]
    fn direct_launch_always_hides_self_when_busy_or_denied() {
        let mut denied = SessionizerState::new(test_config());
        assert!(denied.handle(AppEvent::DirectLaunch).is_empty());
        let actions = denied.handle(AppEvent::PermissionsResult { granted: false });
        assert!(matches!(
            actions.as_slice(),
            [Action::HideSelf, Action::LogError { .. }]
        ));

        let mut st = SessionizerState::new(test_config());
        st.handle(AppEvent::PermissionsResult { granted: true });
        st.handle(sample_sessions());
        st.handle(AppEvent::OpenRequested);
        assert_eq!(st.handle(AppEvent::DirectLaunch), vec![Action::HideSelf]);

        st.handle(AppEvent::ScanFinished {
            request_id: 1,
            stdout: String::new(),
        });
        assert_eq!(st.handle(AppEvent::DirectLaunch), vec![Action::HideSelf]);
    }
}
