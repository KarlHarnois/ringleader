use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;

use crate::domain::Agent;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessEnvironment {
    variables: Vec<(OsString, OsString)>,
    terminal: Option<OsString>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "main captures the environment and the terminal of standard input through this snapshot"
)]
impl ProcessEnvironment {
    const TERMINAL_NAME_LIMIT: usize = 256;
    const TMUX_PROGRAM: &'static str = "RINGLEADER_TMUX";
    const GIT_PROGRAM: &'static str = "RINGLEADER_GIT";
    const SHELL: &'static str = "SHELL";
    const FALLBACK_SHELL: &'static str = "sh";
    const TERMINAL_EMULATOR: &'static str = "TERMINAL";
    const DISPLAYS: [&'static str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];
    const TMUX_VARIABLES: [&'static str; 2] = ["TMUX", "TMUX_PANE"];

    pub fn capture() -> Self {
        Self::new(
            std::env::vars_os().collect(),
            Self::standard_input_terminal(),
        )
    }

    pub fn split_program_paths(&self) -> (ProgramPaths, Self) {
        let program = |variable: &str, fallback: &str| {
            self.get(variable)
                .map(OsStr::to_os_string)
                .unwrap_or_else(|| OsString::from(fallback))
        };
        let paths = ProgramPaths {
            tmux: program(Self::TMUX_PROGRAM, "tmux"),
            git: program(Self::GIT_PROGRAM, "git"),
        };
        let remaining = self.without(&[
            Self::TMUX_PROGRAM.to_string(),
            Self::GIT_PROGRAM.to_string(),
        ]);
        (paths, remaining)
    }

    pub fn new(variables: Vec<(OsString, OsString)>, terminal: Option<OsString>) -> Self {
        Self {
            variables,
            terminal,
        }
    }

    pub fn get(&self, name: &str) -> Option<&OsStr> {
        self.variables
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_os_str())
    }

    #[cfg(test)]
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn without(&self, names: &[String]) -> Self {
        self.retaining(|name| !names.iter().any(|removed| name == removed.as_str()))
    }

    pub fn outside_tmux(&self) -> Self {
        self.without(&Self::TMUX_VARIABLES.map(String::from))
    }

    pub fn baseline(&self) -> Self {
        self.retaining(|name| Agent::is_baseline_variable(&name.to_string_lossy()))
    }

    fn retaining(&self, keeps: impl Fn(&OsString) -> bool) -> Self {
        Self {
            variables: self
                .variables
                .iter()
                .filter(|(name, _)| keeps(name))
                .cloned()
                .collect(),
            terminal: self.terminal.clone(),
        }
    }

    pub fn variables(&self) -> &[(OsString, OsString)] {
        &self.variables
    }

    pub fn terminal(&self) -> Option<&OsStr> {
        self.terminal.as_deref()
    }

    pub fn shell(&self) -> String {
        self.get(Self::SHELL)
            .map(|shell| shell.to_string_lossy().into_owned())
            .unwrap_or_else(|| Self::FALLBACK_SHELL.to_string())
    }

    pub fn shell_variable(&self) -> Option<(OsString, OsString)> {
        let shell = self.get(Self::SHELL)?;
        Some((OsString::from(Self::SHELL), shell.to_os_string()))
    }

    pub fn terminal_emulator(&self) -> Option<&OsStr> {
        self.non_empty(Self::TERMINAL_EMULATOR)
    }

    pub fn terminal_emulator_variable() -> &'static str {
        Self::TERMINAL_EMULATOR
    }

    pub fn no_display_reason() -> String {
        format!("{} are unset or empty", Self::DISPLAYS.join(" and "))
    }

    pub fn has_graphical_display(&self) -> bool {
        Self::DISPLAYS
            .iter()
            .any(|display| self.non_empty(display).is_some())
    }

    fn non_empty(&self, name: &str) -> Option<&OsStr> {
        self.get(name).filter(|value| !value.is_empty())
    }

    fn standard_input_terminal() -> Option<OsString> {
        let mut buffer = vec![0_u8; Self::TERMINAL_NAME_LIMIT];
        // SAFETY: ttyname_r writes at most buffer.len() bytes, including the terminating
        // NUL, into a buffer this function owns, and reads only descriptor 0.
        let status = unsafe { libc::ttyname_r(0, buffer.as_mut_ptr().cast(), buffer.len()) };
        (status == 0).then_some(buffer).and_then(Self::before_nul)
    }

    fn before_nul(mut buffer: Vec<u8>) -> Option<OsString> {
        let end = buffer.iter().position(|byte| *byte == 0)?;
        buffer.truncate(end);
        Some(OsString::from_vec(buffer))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPaths {
    tmux: OsString,
    git: OsString,
}

impl ProgramPaths {
    pub fn tmux(&self) -> &OsStr {
        &self.tmux
    }

    pub fn git(&self) -> &OsStr {
        &self.git
    }

    pub fn assignments(&self) -> [OsString; 2] {
        self.variables()
            .map(|(variable, program)| Self::assignment(variable, program))
    }

    pub fn variables(&self) -> [(&'static str, &OsStr); 2] {
        [
            (ProcessEnvironment::TMUX_PROGRAM, &self.tmux),
            (ProcessEnvironment::GIT_PROGRAM, &self.git),
        ]
    }

    fn assignment(variable: &str, program: &OsStr) -> OsString {
        let mut assignment = OsString::from(format!("{variable}="));
        assignment.push(program);
        assignment
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvironmentFixture;

    impl EnvironmentFixture {
        fn with(pairs: &[(&str, &str)]) -> ProcessEnvironment {
            let variables = pairs
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value)))
                .collect();
            ProcessEnvironment::new(variables, None)
        }
    }

    #[test]
    fn set_program_paths_are_used_and_removed_from_the_snapshot() {
        let environment = EnvironmentFixture::with(&[
            ("RINGLEADER_TMUX", "/nix/store/example-tmux/bin/tmux"),
            ("RINGLEADER_GIT", "/nix/store/example-git/bin/git"),
            ("PATH", "/bin"),
        ]);

        let (paths, remaining) = environment.split_program_paths();

        assert_eq!(paths.tmux(), "/nix/store/example-tmux/bin/tmux");
        assert_eq!(paths.git(), "/nix/store/example-git/bin/git");
        assert!(!remaining.contains("RINGLEADER_TMUX"));
        assert!(!remaining.contains("RINGLEADER_GIT"));
    }

    #[test]
    fn the_program_paths_assign_the_variables_they_were_split_from() {
        let environment = EnvironmentFixture::with(&[
            ("RINGLEADER_TMUX", "/nix/store/example-tmux/bin/tmux"),
            ("RINGLEADER_GIT", "/nix/store/example-git/bin/git"),
        ]);

        let (paths, _) = environment.split_program_paths();

        assert_eq!(
            paths.assignments(),
            [
                "RINGLEADER_TMUX=/nix/store/example-tmux/bin/tmux",
                "RINGLEADER_GIT=/nix/store/example-git/bin/git",
            ]
        );
    }

    #[test]
    fn unset_program_paths_fall_back_to_the_search_path() {
        let environment = EnvironmentFixture::with(&[("PATH", "/bin")]);

        let (paths, _) = environment.split_program_paths();

        assert_eq!(
            (paths.tmux(), paths.git()),
            (OsStr::new("tmux"), OsStr::new("git"))
        );
    }

    #[test]
    fn the_baseline_keeps_only_the_variables_every_agent_gets() {
        let environment = EnvironmentFixture::with(&[
            ("PATH", "/bin"),
            ("XDG_CONFIG_HOME", "/home/example/.config"),
            ("DIRENV_CONFIG", "/home/example/.config/direnv-work"),
        ]);

        let baseline = environment.baseline();

        assert_eq!(baseline.get("PATH"), Some(OsStr::new("/bin")));
        assert!(baseline.contains("XDG_CONFIG_HOME"));
        assert!(!baseline.contains("DIRENV_CONFIG"));
    }

    #[test]
    fn the_shell_comes_from_the_shell_variable() {
        let environment = EnvironmentFixture::with(&[("SHELL", "/bin/example-shell")]);

        assert_eq!(environment.shell(), "/bin/example-shell");
    }

    #[test]
    fn without_a_shell_variable_the_shell_is_sh() {
        let environment = EnvironmentFixture::with(&[("PATH", "/bin")]);

        assert_eq!(environment.shell(), "sh");
    }

    #[test]
    fn the_shell_variable_pairs_its_name_with_its_value() {
        let environment = EnvironmentFixture::with(&[("SHELL", "/bin/example-shell")]);

        assert_eq!(
            environment.shell_variable(),
            Some(("SHELL".into(), "/bin/example-shell".into()))
        );
    }

    #[test]
    fn without_a_shell_variable_there_is_no_shell_variable() {
        let environment = EnvironmentFixture::with(&[("PATH", "/bin")]);

        assert_eq!(environment.shell_variable(), None);
    }

    #[test]
    fn without_removes_the_named_variables() {
        let environment = EnvironmentFixture::with(&[("API_KEY", "secret"), ("PATH", "/bin")]);

        let filtered = environment.without(&["API_KEY".to_string()]);

        assert!(!filtered.contains("API_KEY"));
        assert_eq!(filtered.get("PATH"), Some(OsStr::new("/bin")));
    }

    #[test]
    fn the_terminal_variable_names_the_terminal_emulator() {
        let environment = EnvironmentFixture::with(&[("TERMINAL", "example-terminal")]);

        assert_eq!(
            environment.terminal_emulator(),
            Some(OsStr::new("example-terminal"))
        );
    }

    #[test]
    fn an_empty_terminal_variable_names_no_terminal_emulator() {
        let environment = EnvironmentFixture::with(&[("TERMINAL", "")]);

        assert_eq!(environment.terminal_emulator(), None);
    }

    #[test]
    fn a_wayland_or_an_x11_display_is_a_graphical_display() {
        let wayland = EnvironmentFixture::with(&[("WAYLAND_DISPLAY", "wayland-1")]);
        let x11 = EnvironmentFixture::with(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", ":0")]);

        assert!(wayland.has_graphical_display());
        assert!(x11.has_graphical_display());
    }

    #[test]
    fn empty_or_unset_display_variables_are_no_graphical_display() {
        let empty = EnvironmentFixture::with(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", "")]);
        let unset = EnvironmentFixture::with(&[("PATH", "/bin")]);

        assert!(!empty.has_graphical_display());
        assert!(!unset.has_graphical_display());
    }

    #[test]
    fn outside_tmux_drops_only_the_tmux_variables() {
        let environment = EnvironmentFixture::with(&[
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
            ("TMUX_PANE", "%3"),
            ("PATH", "/bin"),
        ]);

        let outside = environment.outside_tmux();

        assert_eq!(
            outside.variables(),
            [(OsString::from("PATH"), OsString::from("/bin"))]
        );
    }
}
