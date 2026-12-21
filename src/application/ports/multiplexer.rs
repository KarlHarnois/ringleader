use std::path::{Path, PathBuf};

use thiserror::Error;

use super::agent_launch::AgentLaunch;
use crate::domain::{
    KeyBindings, PermissionPrompt, SessionMetadata, SessionObservation, SessionSize,
};

pub trait Multiplexer: Send + Sync {
    fn socket(&self) -> PathBuf;
    fn create_session(&self, spec: &SessionSpec) -> Result<PathBuf, MultiplexerError>;
    fn kill_session(&self, tmux_name: &str) -> Result<(), MultiplexerError>;
    fn pane_pids(&self, tmux_name: &str) -> Result<Vec<u32>, MultiplexerError>;
    fn caller_session(&self) -> Result<Option<String>, MultiplexerError>;
    fn caller_in_own_pane(&self) -> Result<bool, MultiplexerError>;
    fn caller_in_other_tmux(&self) -> bool;
    fn observe_all(&self) -> Result<Vec<SessionObservation>, MultiplexerError>;
    fn attach(&self, target: &AttachTarget) -> Result<(), MultiplexerError>;
    fn switch_client(&self, client: &str, target: &AttachTarget) -> Result<(), MultiplexerError>;
    fn client_view(&self, client: &str) -> Result<Option<ClientView>, MultiplexerError>;
    fn detach_client(&self, client: &str) -> Result<(), MultiplexerError>;
    fn record_return_request(&self, request: &ReturnRequest) -> Result<(), MultiplexerError>;
    fn return_request(&self) -> Result<Option<ReturnRequest>, MultiplexerError>;
    fn clear_return_request(&self) -> Result<(), MultiplexerError>;
    fn capture_pane(&self, tmux_name: &str) -> Result<String, MultiplexerError>;
    fn fit_agent_window(&self, tmux_name: &str, size: SessionSize) -> Result<(), MultiplexerError>;
    fn rename_session(
        &self,
        old: &str,
        new: &str,
        metadata: &SessionMetadata,
    ) -> Result<(), MultiplexerError>;
    fn respawn_agent(&self, tmux_name: &str, launch: &AgentLaunch) -> Result<(), MultiplexerError>;
    fn type_when_ready(&self, tmux_name: &str, lines: &[String]) -> Result<(), MultiplexerError>;
    fn type_if_ready(&self, tmux_name: &str, lines: &[String]) -> Result<(), MultiplexerError>;
    fn submit_when_ready(&self, tmux_name: &str, prompt: &str) -> Result<(), MultiplexerError>;
    fn agent_at_prompt(&self, tmux_name: &str) -> Result<bool, MultiplexerError>;
    fn permission_prompt(
        &self,
        tmux_name: &str,
    ) -> Result<Option<PermissionPrompt>, MultiplexerError>;
    fn ensure_shell_window(
        &self,
        tmux_name: &str,
        worktree: &Path,
        shell: &str,
    ) -> Result<String, MultiplexerError>;
    fn server_state(&self) -> Result<Option<ServerState>, MultiplexerError>;
    fn server_config(
        &self,
        key_bindings: &KeyBindings,
    ) -> Result<Option<ServerConfig>, MultiplexerError>;
    fn socket_lost(&self) -> bool;
    fn restore_socket(&self) -> Result<bool, MultiplexerError>;
    fn apply_config(&self, key_bindings: &KeyBindings) -> Result<(), MultiplexerError>;
    fn version(&self) -> Result<String, MultiplexerError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSpec {
    tmux_name: String,
    metadata: SessionMetadata,
    launch: AgentLaunch,
    size: SessionSize,
    removed_env_names: Vec<String>,
    key_bindings: KeyBindings,
}

impl SessionSpec {
    pub fn new(tmux_name: &str, metadata: SessionMetadata, launch: AgentLaunch) -> Self {
        Self {
            tmux_name: tmux_name.to_string(),
            metadata,
            launch,
            size: SessionSize::default(),
            removed_env_names: Vec::new(),
            key_bindings: KeyBindings::default(),
        }
    }

    pub fn sized(self, size: SessionSize) -> Self {
        Self { size, ..self }
    }

    pub fn removing_env_names(self, names: &[String]) -> Self {
        Self {
            removed_env_names: names.to_vec(),
            ..self
        }
    }

    pub fn with_key_bindings(self, key_bindings: &KeyBindings) -> Self {
        Self {
            key_bindings: key_bindings.clone(),
            ..self
        }
    }

    pub fn tmux_name(&self) -> &str {
        &self.tmux_name
    }

    pub fn metadata(&self) -> &SessionMetadata {
        &self.metadata
    }

    pub fn launch(&self) -> &AgentLaunch {
        &self.launch
    }

    pub fn worktree(&self) -> &Path {
        self.metadata.worktree_path()
    }

    pub fn size(&self) -> SessionSize {
        self.size
    }

    pub fn removed_env_names(&self) -> &[String] {
        &self.removed_env_names
    }

    pub fn key_bindings(&self) -> &KeyBindings {
        &self.key_bindings
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerState {
    version: String,
    sessions: usize,
}

impl ServerState {
    pub fn new(version: &str, sessions: usize) -> Self {
        Self {
            version: version.to_string(),
            sessions,
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn sessions(&self) -> usize {
        self.sessions
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    current: bool,
    key_bindings: Option<KeyBindings>,
}

impl ServerConfig {
    pub fn new(current: bool, key_bindings: Option<&KeyBindings>) -> Self {
        Self {
            current,
            key_bindings: key_bindings.cloned(),
        }
    }

    pub fn is_current(&self) -> bool {
        self.current
    }

    pub fn key_bindings(&self) -> Option<&KeyBindings> {
        self.key_bindings.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachTarget {
    Agent(String),
    Shell(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientView {
    tmux_name: String,
    shows_shell: bool,
}

impl ClientView {
    pub fn showing_agent(tmux_name: &str) -> Self {
        Self {
            tmux_name: tmux_name.to_string(),
            shows_shell: false,
        }
    }

    pub fn showing_shell(tmux_name: &str) -> Self {
        Self {
            tmux_name: tmux_name.to_string(),
            shows_shell: true,
        }
    }

    pub fn tmux_name(&self) -> &str {
        &self.tmux_name
    }

    pub fn shows_shell(&self) -> bool {
        self.shows_shell
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnRequest {
    Delete(String),
    NewSession(Option<PathBuf>),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MultiplexerError {
    #[error("tmux {subcommand} failed: {detail}")]
    Failed { subcommand: String, detail: String },
    #[error("tmux {subcommand} timed out after {seconds} seconds")]
    TimedOut { subcommand: String, seconds: u64 },
    #[error(
        "the tmux server at {socket} binds no key to detach-client, so its sessions could not be left; check {config}"
    )]
    NoReturnBinding { socket: String, config: String },
    #[error(
        "Ringleader's tmux server runs without its socket {socket}, and recreating it failed: {detail}"
    )]
    SocketNotRestored { socket: String, detail: String },
    #[error("cannot prepare {path} for Ringleader's tmux server: {detail}")]
    ServerFiles { path: PathBuf, detail: String },
    #[error("cannot find the agent pane of tmux session {tmux_name}")]
    NoAgentPane { tmux_name: String },
    #[error("cannot fit the agent window of tmux session {tmux_name} to the preview")]
    WindowNotFitted { tmux_name: String },
    #[error("the agent in tmux session {tmux_name} is not at its prompt")]
    AgentNotReady { tmux_name: String },
    #[error("cannot write the agent handoff file: {detail}")]
    Handoff { detail: String },
}

impl MultiplexerError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, MultiplexerError::TimedOut { .. })
    }
}
