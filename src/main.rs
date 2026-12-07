use std::collections::BTreeMap;
use std::path::PathBuf;

use zellij_sessionizer::commands::PIPE_SELECT_NAME;
use zellij_sessionizer::config::{Config, Dimension};
use zellij_sessionizer::entries::ActiveSession;
use zellij_sessionizer::state::{Action, AppEvent, SessionizerState, PICKER_ROLE, SCAN_ROLE};
use zellij_tile::prelude::*;

#[derive(Default)]
struct Plugin {
    state: Option<SessionizerState>,
    config: Option<Config>,
}

register_plugin!(Plugin);

impl Plugin {
    fn dispatch(&mut self, event: AppEvent) {
        let actions = match self.state.as_mut() {
            Some(state) => state.handle(event),
            None => Vec::new(),
        };
        self.execute_actions(actions);
    }

    fn execute_actions(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::HideSelf => hide_self(),
                Action::RunScan {
                    command,
                    request_id,
                } => {
                    let mut cmd_refs: Vec<&str> = Vec::with_capacity(1 + command.args.len());
                    cmd_refs.push(command.program.as_str());
                    cmd_refs.extend(command.args.iter().map(String::as_str));

                    let mut context = BTreeMap::new();
                    context.insert("role".to_string(), SCAN_ROLE.to_string());
                    context.insert("request_id".to_string(), request_id.to_string());

                    run_command(&cmd_refs, context);
                }
                Action::OpenFzfPane { command, token } => {
                    let cmd = CommandToRun::new_with_args(command.program, command.args);
                    let coords = self.config.as_ref().and_then(floating_coordinates);

                    let mut context = BTreeMap::new();
                    context.insert("role".to_string(), PICKER_ROLE.to_string());
                    context.insert("token".to_string(), token);

                    match open_command_pane_floating(cmd, coords, context) {
                        Some(PaneId::Terminal(pane_id)) => {
                            self.dispatch(AppEvent::PickerPaneOpened { pane_id });
                        }
                        _ => {
                            self.dispatch(AppEvent::PickerOpenFailed);
                        }
                    }
                }
                Action::ClosePane { pane_id } => close_terminal_pane(pane_id),
                Action::SwitchSession { name } => switch_session(Some(&name)),
                Action::SwitchSessionWithCwd { name, cwd } => {
                    switch_session_with_cwd(Some(&name), Some(PathBuf::from(cwd)));
                }
                Action::LogError { message } => {
                    eprintln!("[zellij-sessionizer] {message}");
                }
            }
        }
    }
}

fn floating_coordinates(config: &Config) -> Option<FloatingPaneCoordinates> {
    let (x, width) = axis_spec(config.floating_width);
    let (y, height) = axis_spec(config.floating_height);
    FloatingPaneCoordinates::new(x, y, Some(width), Some(height), None, None)
}

fn axis_spec(dim: Dimension) -> (Option<String>, String) {
    match dim {
        Dimension::Percent(pct) => {
            let offset = (100usize.saturating_sub(pct)) / 2;
            (Some(format!("{offset}%")), format!("{pct}%"))
        }
        Dimension::Fixed(cells) => (None, cells.to_string()),
    }
}

impl ZellijPlugin for Plugin {
    fn load(&mut self, configuration: BTreeMap<String, String>) {
        let initial_cwd = get_plugin_ids().initial_cwd;
        let config = Config::from_map(&configuration, Some(&initial_cwd));
        self.state = Some(SessionizerState::new(config.clone()));
        self.config = Some(config);

        request_permission(&[
            PermissionType::ReadApplicationState,
            PermissionType::ChangeApplicationState,
            PermissionType::RunCommands,
        ]);
        subscribe(&[
            EventType::PermissionRequestResult,
            EventType::SessionUpdate,
            EventType::RunCommandResult,
            EventType::CommandPaneExited,
            EventType::PaneClosed,
        ]);
    }

    fn pipe(&mut self, pipe_message: PipeMessage) -> bool {
        match pipe_message.name.as_str() {
            "open" => self.dispatch(AppEvent::OpenRequested),
            name if name == PIPE_SELECT_NAME => {
                if let (Some(token), Some(payload)) = (
                    pipe_message.args.get("token").cloned(),
                    pipe_message.payload,
                ) {
                    self.dispatch(AppEvent::SelectionReceived { token, payload });
                }
            }
            _ => {}
        }
        false
    }

    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::PermissionRequestResult(status) => {
                self.dispatch(AppEvent::PermissionsResult {
                    granted: status == PermissionStatus::Granted,
                });
            }
            Event::SessionUpdate(sessions, resurrectable) => {
                let active = sessions
                    .into_iter()
                    .map(|s| ActiveSession {
                        name: s.name,
                        tab_count: s.tabs.len(),
                        is_current: s.is_current_session,
                    })
                    .collect();
                let exited = resurrectable.into_iter().map(|(name, _)| name).collect();
                self.dispatch(AppEvent::SessionUpdate { active, exited });
            }
            Event::RunCommandResult(_exit_code, stdout, _stderr, context) => {
                if context.get("role").map(String::as_str) == Some(SCAN_ROLE) {
                    if let Some(request_id) = context
                        .get("request_id")
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        self.dispatch(AppEvent::ScanFinished {
                            request_id,
                            stdout: String::from_utf8_lossy(&stdout).into_owned(),
                        });
                    }
                }
            }
            Event::CommandPaneExited(pane_id, exit_code, context) => {
                self.dispatch(AppEvent::CommandPaneExited {
                    pane_id,
                    exit_code,
                    role: context.get("role").cloned(),
                    token: context.get("token").cloned(),
                });
            }
            Event::PaneClosed(PaneId::Terminal(pane_id)) => {
                self.dispatch(AppEvent::PaneClosed { pane_id });
            }
            _ => {}
        }
        false
    }

    fn render(&mut self, rows: usize, cols: usize) {
        if rows > 0 && cols > 0 {
            self.dispatch(AppEvent::DirectLaunch);
        }
    }
}
