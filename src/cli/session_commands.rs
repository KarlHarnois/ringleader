use std::collections::HashMap;
use std::path::PathBuf;

use super::create_reply::CreateReply;
use super::delete_reply::DeleteReply;
use super::list_report::ListReport;
use super::prompt_text::PromptText;
use super::rename_reply::RenameReply;
use super::repo_argument::RepoArgument;
use super::restart_reply::RestartReply;
use super::send_reply::SendReply;
use super::stop_reply::StopReply;
use super::{
    CliExit, CliSession, CommandStop, DeleteArgs, NewArgs, RenameArgs, RestartArgs, SendArgs,
    StopArgs,
};
use crate::application::{
    CreateRequest, DeleteConfirmation, DeleteImpact, HandOff, ServiceError, SessionService,
};
use crate::domain::{AgentMode, BaseBranch, Checkout, Repo, RepoGroup};

pub struct SessionCommands<'a> {
    service: &'a mut SessionService,
    session: &'a mut CliSession,
}

impl<'a> SessionCommands<'a> {
    const UNKNOWN_REPO: &'static str = "<repo>";

    pub fn new(service: &'a mut SessionService, session: &'a mut CliSession) -> Self {
        Self { service, session }
    }

    pub fn list(&mut self) -> Result<u8, CommandStop> {
        let rows = self.service.observe_with_permission_prompts()?;
        let names: Vec<String> = rows
            .iter()
            .filter(|row| row.session().is_some())
            .map(|row| row.name().to_string())
            .collect();
        let diffs: HashMap<String, _> = self
            .service
            .diff_stats(&names)
            .into_iter()
            .filter_map(|(name, diff)| Some((name, diff.ok()?)))
            .collect();
        let report = ListReport::new(&rows, &diffs);
        self.session.output().reply(&report)?;
        Ok(0)
    }

    pub fn create(
        &mut self,
        args: &NewArgs,
        prompt: Option<PromptText>,
    ) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        let repo = RepoArgument::new(&args.repo).resolve(self.service, self.session)?;
        let request = Self::create_request(args, repo, prompt);
        self.session.stop_if_signaled()?;
        let outcome = self.service.create_session(&request)?;
        let reply = CreateReply::new(outcome);
        self.session.output().reply(&reply)?;
        Ok(0)
    }

    fn create_request(args: &NewArgs, repo: Repo, prompt: Option<PromptText>) -> CreateRequest {
        let mut request = CreateRequest::new(&args.name, repo)
            .with_checkout(Self::checkout(args))
            .with_mode(Self::mode(args));
        if let Some(prompt) = prompt {
            request = request.with_prompt(prompt.text());
        }
        if let Some(agent) = &args.agent {
            request = request.with_agent(agent);
        }
        if let Some(base) = args.base_branch.as_deref().and_then(BaseBranch::new) {
            request = request.with_base_branch(base);
        }
        request
    }

    fn mode(args: &NewArgs) -> AgentMode {
        if args.plan {
            AgentMode::Plan
        } else {
            AgentMode::Build
        }
    }

    fn checkout(args: &NewArgs) -> Checkout {
        if args.main_checkout {
            Checkout::Main
        } else {
            Checkout::NewWorktree
        }
    }

    pub fn delete(&mut self, args: &DeleteArgs) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        let confirmation = Self::delete_confirmation(args);
        self.session.stop_if_signaled()?;
        let confirmations: Vec<(String, DeleteConfirmation)> = args
            .names
            .iter()
            .map(|name| (name.clone(), confirmation.clone()))
            .collect();
        let session = &*self.session;
        let report = self
            .service
            .delete_sessions(&confirmations, || session.is_signaled());
        let exit = Self::failure_code(report.failures());
        let reply = DeleteReply::new(report);
        self.session.output().reply(&reply)?;
        Ok(exit)
    }

    fn delete_confirmation(args: &DeleteArgs) -> DeleteConfirmation {
        let confirmation = match &args.if_impact {
            Some(impact) => DeleteConfirmation::confirmed(impact.clone()),
            None if args.force => DeleteConfirmation::force(),
            None => DeleteConfirmation::confirmed(DeleteImpact::default()),
        };
        match args.forget {
            true => confirmation.forgetting(),
            false => confirmation,
        }
    }

    pub fn attach(&mut self, name: &str) -> Result<u8, CommandStop> {
        self.service.attach(name)?;
        if let Some(hand_off) = self.take_hand_off() {
            self.session.output().line(&Self::hand_off_hint(&hand_off));
        }
        Ok(0)
    }

    fn hand_off_hint(hand_off: &HandOff) -> String {
        match hand_off {
            HandOff::Delete(name) => format!("run ringleader delete {name}"),
            HandOff::NewSession(repo) => format!(
                "run ringleader new --name <name> --repo {}",
                Self::shown_repo(repo.as_ref())
            ),
        }
    }

    fn shown_repo(repo: Option<&PathBuf>) -> String {
        repo.map_or_else(
            || Self::UNKNOWN_REPO.to_string(),
            |repo| repo.display().to_string(),
        )
    }

    fn take_hand_off(&mut self) -> Option<HandOff> {
        let requested = self.service.requested_hand_off();
        if let Err(error) = self.service.clear_return_request() {
            log::warn!("could not clear the return request: {error}");
        }
        requested
            .inspect_err(|error| log::warn!("could not read the return request: {error}"))
            .ok()
            .flatten()
    }

    pub fn send(&mut self, args: &SendArgs, prompt: Option<PromptText>) -> Result<u8, CommandStop> {
        let text = prompt.as_ref().map(PromptText::text).unwrap_or_default();
        self.service.send_prompt(&args.name, text)?;
        let reply = SendReply::new(&args.name);
        self.session.output().reply(&reply)?;
        Ok(0)
    }

    pub fn rename(&mut self, args: &RenameArgs) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        self.session.stop_if_signaled()?;
        let renamed = self.service.rename_session(&args.old, &args.new)?;
        let reply = RenameReply::new(&args.old, renamed);
        self.session.output().reply(&reply)?;
        Ok(0)
    }

    pub fn restart_named_or_all(&mut self, args: &RestartArgs) -> Result<u8, CommandStop> {
        match args.all {
            true => self.restart_all(),
            false => self.restart(&args.names),
        }
    }

    pub fn restart(&mut self, names: &[String]) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        self.session.stop_if_signaled()?;
        let session = &*self.session;
        let report = self
            .service
            .restart_sessions(names, || session.is_signaled());
        let exit = Self::failure_code(report.failures());
        let reply = RestartReply::new(report);
        self.session.output().reply(&reply)?;
        Ok(exit)
    }

    pub fn stop_named_or_repo(&mut self, args: &StopArgs) -> Result<u8, CommandStop> {
        match &args.repo {
            Some(repo) => self.stop_repo(repo),
            None => self.stop(&args.names),
        }
    }

    pub fn stop(&mut self, names: &[String]) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        self.session.stop_if_signaled()?;
        let session = &*self.session;
        let report = self.service.stop_sessions(names, || session.is_signaled());
        let exit = Self::failure_code(report.failures());
        let reply = StopReply::of_names(report);
        self.session.output().reply(&reply)?;
        Ok(exit)
    }

    pub fn stop_repo(&mut self, repo: &str) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        let repo = RepoArgument::new(repo).resolve(self.service, self.session)?;
        self.session.stop_if_signaled()?;
        let session = &*self.session;
        let report = self
            .service
            .stop_repo(&RepoGroup::of_repo(&repo), || session.is_signaled())?;
        let exit = Self::failure_code(report.failures());
        let reply = StopReply::of_repo(report);
        self.session.output().reply(&reply)?;
        Ok(exit)
    }

    pub fn restart_all(&mut self) -> Result<u8, CommandStop> {
        self.service.observe_and_record()?;
        self.session.stop_if_signaled()?;
        let session = &*self.session;
        let report = self.service.restart_all(|| session.is_signaled())?;
        let exit = Self::failure_code(report.failures());
        let reply = RestartReply::new(report);
        self.session.output().reply(&reply)?;
        Ok(exit)
    }

    fn failure_code<'e>(mut failures: impl Iterator<Item = (&'e str, &'e ServiceError)>) -> u8 {
        failures
            .next()
            .map_or(0, |(_, error)| CliExit::exit_code(error.failure_kind()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use signal_hook::consts::{SIGHUP, SIGINT};

    use crate::application::ServiceError;
    use crate::application::ports::{
        AttachTarget, ConfigError, DirtyState, MultiplexerError, PromptFileError, RegistryError,
        ReturnRequest,
    };
    use crate::cli::CliExit;
    use crate::domain::{BuildVersion, Repo, RepoName, Session};
    use crate::test_support::{
        CapturedWriter, CliHarness, FakeCliInput, FakeLock, FakeMultiplexer, FakePromptFiles,
        FakeRepoScanner, FakeScratchSpace, FakeSessionRegistry, ServiceFixture,
    };

    struct CommandFixture;

    impl CommandFixture {
        fn session() -> Session {
            ServiceFixture::session("fix-auth")
        }

        fn live_with_delete_request() -> ServiceFixture {
            let session = Self::session();
            let request = ReturnRequest::Delete(session.tmux_name().to_string());
            Self::live().with_multiplexer(
                FakeMultiplexer::new()
                    .with_live(ServiceFixture::waiting(&session))
                    .with_return_request(request),
            )
        }

        fn live_with_new_session_request(repo: Option<PathBuf>) -> ServiceFixture {
            let session = Self::session();
            Self::live().with_multiplexer(
                FakeMultiplexer::new()
                    .with_live(ServiceFixture::waiting(&session))
                    .with_return_request(ReturnRequest::NewSession(repo)),
            )
        }

        fn holding_one_retired() -> ServiceFixture {
            Self::live().with_scratch_space(FakeScratchSpace::holding_one_retired())
        }

        fn at_permission_prompt(line: &str) -> ServiceFixture {
            let session = Self::session();
            Self::live().with_multiplexer(
                FakeMultiplexer::new()
                    .with_live(ServiceFixture::waiting(&session))
                    .with_permission_prompt(session.tmux_name(), line),
            )
        }

        fn submitted(harness: &CliHarness) -> Vec<String> {
            harness
                .fixture()
                .multiplexer()
                .submitted_when_ready("ringleader-fix-auth")
        }

        fn live() -> ServiceFixture {
            let session = Self::session();
            ServiceFixture::new()
                .with_sessions(std::slice::from_ref(&session))
                .with_workspace(ServiceFixture::workspace_for(&[&session]))
                .with_host(ServiceFixture::host_for(&[&session]))
                .with_multiplexer(
                    FakeMultiplexer::new().with_live(ServiceFixture::waiting(&session)),
                )
        }

        fn repo(name: &str, path: &str) -> Repo {
            Repo::discovered(RepoName::parse(name).unwrap(), Path::new(path))
        }

        fn renamed_by_hand() -> ServiceFixture {
            let entry = Self::session();
            let renamed = crate::domain::SessionObservation::new(
                crate::domain::TmuxAddress::new("ringleader-fix-login", entry.socket_path()),
                ServiceFixture::CREATED_AT,
            )
            .with_agent_pane(crate::domain::AgentPane::live(0))
            .with_metadata(entry.metadata().with_branch("fix-login"));
            ServiceFixture::new()
                .with_sessions(std::slice::from_ref(&entry))
                .with_multiplexer(FakeMultiplexer::new().with_live(renamed))
        }

        fn stopped(names: &[&str], with_worktrees: &[&str]) -> ServiceFixture {
            let sessions: Vec<Session> = names
                .iter()
                .map(|name| ServiceFixture::session(name))
                .collect();
            let present: Vec<&Session> = sessions
                .iter()
                .filter(|session| with_worktrees.contains(&session.name().as_str()))
                .collect();
            ServiceFixture::new()
                .with_sessions(&sessions)
                .with_workspace(ServiceFixture::workspace_for(&present))
                .with_host(ServiceFixture::host_for(&present))
        }

        fn broken_config() -> ConfigError {
            ConfigError::Parse {
                path: PathBuf::from(ServiceFixture::REPO),
                detail: "expected `=`".to_string(),
            }
        }
    }

    struct PromptFixture;

    impl PromptFixture {
        const PATH: &'static str = "/prompts/task.txt";

        fn large() -> String {
            let mut prompt = "fix the \"login\" \\ backslash\n".repeat(4_000);
            prompt.push_str("done");
            prompt
        }

        fn live_with_prompt_files(prompt_files: FakePromptFiles) -> CliHarness {
            CliHarness::new(CommandFixture::live()).with_prompt_files(prompt_files)
        }

        fn live_with_standard_input(text: &str) -> CliHarness {
            CliHarness::new(CommandFixture::live()).with_input(FakeCliInput::holding(text))
        }

        fn created_prompt(harness: &CliHarness) -> String {
            harness
                .fixture()
                .multiplexer()
                .launches()
                .pop()
                .unwrap()
                .argv()[1]
                .clone()
        }

        fn submitted(harness: &CliHarness) -> Vec<String> {
            harness
                .fixture()
                .multiplexer()
                .submitted_when_ready("ringleader-fix-auth")
        }
    }

    #[test]
    fn send_submits_the_prompt_to_the_agent_of_a_waiting_session() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["send", "fix-auth", "review the diff\nthen commit"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(
            harness
                .fixture()
                .multiplexer()
                .submitted_when_ready("ringleader-fix-auth"),
            ["review the diff\nthen commit"]
        );
        assert!(harness.stdout().contains("sent the prompt to fix-auth"));
    }

    #[test]
    fn send_to_an_unknown_session_exits_two() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&["send", "fix-auth", "review the diff"]);

        assert_eq!(exit, CliExit::Code(CliExit::NOT_FOUND));
    }

    #[test]
    fn send_to_a_stopped_session_exits_three_and_submits_nothing() {
        let harness = CliHarness::new(CommandFixture::stopped(&["fix-auth"], &["fix-auth"]));

        let exit = harness.run(&["send", "fix-auth", "review the diff"]);

        assert_eq!(exit, CliExit::Code(CliExit::CONFLICT));
        assert!(
            harness
                .stderr()
                .contains("restart it before sending it a prompt")
        );
        assert!(
            harness
                .fixture()
                .multiplexer()
                .submitted_when_ready("ringleader-fix-auth")
                .is_empty()
        );
    }

    #[test]
    fn send_of_a_blank_prompt_exits_one_and_submits_nothing() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["send", "fix-auth", "  \n "]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(
            harness
                .fixture()
                .multiplexer()
                .submitted_when_ready("ringleader-fix-auth")
                .is_empty()
        );
    }

    #[test]
    fn send_to_an_agent_that_never_reaches_its_prompt_exits_three_and_names_the_draft() {
        let session = CommandFixture::session();
        let multiplexer = FakeMultiplexer::new()
            .with_live(ServiceFixture::waiting(&session))
            .failing(
                "submit_when_ready",
                MultiplexerError::AgentNotReady {
                    tmux_name: session.tmux_name().to_string(),
                },
            );
        let harness = CliHarness::new(
            ServiceFixture::new()
                .with_sessions(std::slice::from_ref(&session))
                .with_multiplexer(multiplexer),
        );

        let exit = harness.run(&["send", "fix-auth", "review the diff"]);

        assert_eq!(exit, CliExit::Code(CliExit::CONFLICT));
        assert!(
            harness
                .stderr()
                .contains("send or clear its draft, or leave copy mode before sending")
        );
    }

    #[test]
    fn send_to_an_agent_on_a_permission_prompt_exits_three_and_submits_nothing() {
        let harness = CliHarness::new(CommandFixture::at_permission_prompt(
            "Do you want to proceed?",
        ));

        let exit = harness.run(&["send", "fix-auth", "review the diff"]);

        assert_eq!(exit, CliExit::Code(CliExit::CONFLICT));
        assert!(CommandFixture::submitted(&harness).is_empty());
    }

    #[test]
    fn send_to_an_agent_on_a_permission_prompt_names_the_prompt() {
        let harness = CliHarness::new(CommandFixture::at_permission_prompt(
            "Do you want to proceed?",
        ));

        harness.run(&["send", "fix-auth", "review the diff"]);

        assert!(harness.stderr().contains(
            "session fix-auth waits on a permission prompt or another dialog, \"Do you want to proceed?\""
        ));
    }

    #[test]
    fn send_takes_no_lock() {
        let harness = CliHarness::new(CommandFixture::live());

        harness.run(&["send", "fix-auth", "review the diff"]);

        assert!(harness.lock_acquisitions().is_empty());
    }

    #[test]
    fn send_accepts_a_prompt_that_starts_with_a_dash() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["send", "fix-auth", "--help me find the bug"]);

        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn list_prints_one_line_per_session() {
        let harness = CliHarness::new(CommandFixture::live());

        assert_eq!(harness.run(&["list"]), CliExit::Code(0));
        assert!(harness.stdout().starts_with("waiting   fix-auth"));
    }

    #[test]
    fn list_shows_an_agent_on_a_permission_prompt_as_prompt() {
        let harness = CliHarness::new(CommandFixture::at_permission_prompt(
            "Do you want to create notes.md?",
        ));

        harness.run(&["list"]);

        assert!(harness.stdout().starts_with("prompt    fix-auth"));
    }

    #[test]
    fn list_json_gives_the_permission_prompt_line() {
        let harness = CliHarness::new(CommandFixture::at_permission_prompt(
            "Do you want to create notes.md?",
        ));

        harness.run(&["list", "--json"]);

        let json: serde_json::Value = serde_json::from_str(&harness.stdout()).unwrap();
        let row = &json["result"]["sessions"][0];
        assert_eq!(row["state"], "prompt");
        assert_eq!(row["prompt"], "Do you want to create notes.md?");
    }

    struct ListJsonFixture;

    impl ListJsonFixture {
        fn two_sessions() -> ServiceFixture {
            let stranger = ServiceFixture::session("mystery");
            CommandFixture::live().with_multiplexer(
                FakeMultiplexer::new()
                    .with_live(ServiceFixture::waiting(&CommandFixture::session()))
                    .with_live(ServiceFixture::waiting(&stranger).without_metadata()),
            )
        }
    }

    #[test]
    fn list_json_uses_stable_state_strings_and_a_null_diff_for_unmanaged_rows() {
        let harness = CliHarness::new(ListJsonFixture::two_sessions());

        harness.run(&["list", "--json"]);

        let json: serde_json::Value = serde_json::from_str(&harness.stdout()).unwrap();
        let rows = json["result"]["sessions"].as_array().unwrap();
        assert_eq!(rows[0]["state"], "waiting");
        assert_eq!(rows[0]["diff"]["files"], 0);
        assert_eq!(rows[1]["state"], "unmanaged");
        assert!(rows[1]["diff"].is_null());
    }

    #[test]
    fn list_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(ListJsonFixture::two_sessions());

        harness.run(&["list", "--json"]);

        let expected = include_str!("../../tests/fixtures/contract/list.json")
            .replace("<build>", BuildVersion::CURRENT.text());
        assert_eq!(harness.stdout(), expected);
    }

    #[test]
    fn list_json_failure_prints_the_pinned_envelope() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.finish_failure(
            &["list", "--json"],
            ServiceError::Failed("example failure".to_string()),
        );

        let expected = include_str!("../../tests/fixtures/contract/failure.json")
            .replace("<build>", BuildVersion::CURRENT.text());
        assert_eq!(harness.stdout(), expected);
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
    }

    #[test]
    fn list_failure_without_json_prints_the_unchanged_text() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.finish_failure(
            &["list"],
            ServiceError::Failed("example failure".to_string()),
        );

        assert_eq!(harness.stdout(), "");
        assert_eq!(harness.stderr(), "ringleader: example failure\n");
        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
    }

    #[test]
    fn list_json_before_the_command_fails_prints_the_failure_envelope() {
        let harness = CliHarness::new(
            CommandFixture::live().with_broken_config(CommandFixture::broken_config()),
        );

        let exit = harness.run(&["list", "--json"]);

        let json: serde_json::Value = serde_json::from_str(harness.stdout().trim()).unwrap();
        assert_eq!(json["error"]["code"], "failed");
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
    }

    #[test]
    fn a_text_failure_with_a_signal_prints_the_error_line() {
        let harness = CliHarness::new(ServiceFixture::new());
        harness.signals().raise(SIGINT);

        let exit = harness.finish_failure(
            &["list"],
            ServiceError::Failed("example failure".to_string()),
        );

        assert!(harness.stderr().contains("ringleader: example failure"));
        assert!(matches!(exit, CliExit::Interrupted { signal: SIGINT, .. }));
    }

    #[test]
    fn a_json_failure_with_a_signal_prints_no_envelope() {
        let harness = CliHarness::new(ServiceFixture::new());
        harness.signals().raise(SIGINT);

        let exit = harness.finish_failure(
            &["list", "--json"],
            ServiceError::Failed("example failure".to_string()),
        );

        assert_eq!(harness.stdout(), "");
        assert!(matches!(exit, CliExit::Interrupted { signal: SIGINT, .. }));
    }

    #[test]
    fn list_never_writes_the_registry() {
        let adoptable = ServiceFixture::session("fix-auth");
        let fixture = ServiceFixture::new().with_multiplexer(
            FakeMultiplexer::new().with_live(ServiceFixture::waiting(&adoptable)),
        );
        let harness = CliHarness::new(fixture);

        harness.run(&["list"]);

        assert_eq!(harness.fixture().registry().save_count(), 0);
    }

    #[test]
    fn list_into_a_broken_pipe_stops_and_exits_zero() {
        let harness =
            CliHarness::new(CommandFixture::live()).with_stdout(CapturedWriter::broken_pipe());

        assert_eq!(harness.run(&["list"]), CliExit::Code(0));
    }

    #[test]
    fn a_corrupt_registry_makes_list_exit_one_and_changes_nothing() {
        let registry = FakeSessionRegistry::empty().failing_load(RegistryError::Corrupt {
            path: PathBuf::from("/state/ringleader/sessions.json"),
            detail: "expected value".to_string(),
        });
        let harness = CliHarness::new(ServiceFixture::new().with_registry(registry));

        assert_eq!(harness.run(&["list"]), CliExit::Code(1));
        assert!(!harness.fixture().registry().was_moved_aside());
    }

    #[test]
    fn a_changing_command_moves_a_corrupt_registry_aside() {
        let registry = FakeSessionRegistry::empty().failing_load(RegistryError::Corrupt {
            path: PathBuf::from("/state/ringleader/sessions.json"),
            detail: "expected value".to_string(),
        });
        let harness = CliHarness::new(ServiceFixture::new().with_registry(registry));

        harness.run(&["restart", "anything"]);

        assert!(harness.fixture().registry().was_moved_aside());
    }

    #[test]
    fn list_recreates_a_lost_server_socket_and_says_so() {
        let harness = CliHarness::new(
            ServiceFixture::new().with_multiplexer(FakeMultiplexer::new().with_lost_socket()),
        );

        assert_eq!(harness.run(&["list"]), CliExit::Code(0));
        assert!(
            harness
                .stderr()
                .contains("recreated the socket of Ringleader's tmux server")
        );
    }

    #[test]
    fn an_unparsable_config_makes_list_and_attach_exit_one_without_tmux() {
        let harness = CliHarness::new(
            CommandFixture::live().with_broken_config(CommandFixture::broken_config()),
        );

        assert_eq!(harness.run(&["list"]), CliExit::Code(1));
        assert_eq!(harness.run(&["attach", "fix-auth"]), CliExit::Code(1));
        assert!(harness.fixture().multiplexer().calls().is_empty());
    }

    #[test]
    fn new_creates_a_session_in_a_repo_named_by_the_scan() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&["new", "--name", "Fix Auth", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(harness.stdout().starts_with("created fix-auth"));
    }

    #[test]
    fn new_with_main_checkout_creates_the_session_in_the_repo_on_its_checked_out_branch() {
        let fixture =
            ServiceFixture::new().with_workspace(ServiceFixture::main_checkout_workspace());
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--main-checkout",
        ]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(harness.stdout().starts_with(&format!(
            "created fix-auth in {} on branch main",
            ServiceFixture::REPO
        )));
    }

    #[test]
    fn deleting_a_session_in_the_main_checkout_prints_what_it_kept_without_a_loss_warning() {
        let session = ServiceFixture::main_checkout_session("fix-auth");
        let fixture = ServiceFixture::new()
            .with_sessions(std::slice::from_ref(&session))
            .with_workspace(ServiceFixture::main_checkout_workspace())
            .with_host(ServiceFixture::host_for(&[&session]))
            .with_multiplexer(FakeMultiplexer::new().with_live(ServiceFixture::waiting(&session)));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["delete", "fix-auth"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(harness.stdout().contains("kept the main checkout"));
        assert!(harness.stderr().is_empty(), "{}", harness.stderr());
    }

    #[test]
    fn new_with_a_not_allowed_envrc_warns_on_stderr_and_exits_zero() {
        let fixture = ServiceFixture::new()
            .with_directory_environment(ServiceFixture::not_allowed_envrc("fix-auth"));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["new", "--name", "fix-auth", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(
            harness.stderr().contains("is not allowed"),
            "{}",
            harness.stderr()
        );
        assert!(harness.stdout().starts_with("created fix-auth"));
    }

    #[test]
    fn restart_with_a_not_allowed_envrc_warns_on_stderr_and_exits_zero() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live()
            .with_multiplexer(FakeMultiplexer::new().with_live(ServiceFixture::exited(&session)))
            .with_directory_environment(ServiceFixture::not_allowed_envrc("fix-auth"));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["restart", "fix-auth"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(
            harness.stderr().contains("is not allowed"),
            "{}",
            harness.stderr()
        );
        assert_eq!(harness.stdout(), "restarted fix-auth\n");
    }

    #[test]
    fn new_reapplies_a_drifted_server_config_before_creating_the_session() {
        let fixture = ServiceFixture::new()
            .with_multiplexer(FakeMultiplexer::new().with_drifted_config("M-x"));
        let harness = CliHarness::new(fixture);

        harness.run(&["new", "--name", "fix-auth", "--repo", "example-project"]);

        let calls = harness.fixture().multiplexer().calls();
        let position = |prefix: &str| calls.iter().position(|call| call.starts_with(prefix));
        assert!(position("apply_config").unwrap() < position("create_session").unwrap());
    }

    #[test]
    fn new_without_agents_exits_one_naming_the_config_path() {
        let fixture =
            ServiceFixture::new().with_config(ServiceFixture::config().with_agents(vec![]));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["new", "--name", "x", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(1));
        assert!(
            harness
                .stderr()
                .contains("no agents configured in /config/ringleader/config.toml")
        );
    }

    #[test]
    fn new_with_a_prompt_for_an_agent_without_a_placeholder_exits_one_before_git() {
        let agent = crate::domain::Agent::new("claude", "claude");
        let fixture =
            ServiceFixture::new().with_config(ServiceFixture::config().with_agents(vec![agent]));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&[
            "new",
            "--name",
            "x",
            "--repo",
            "example-project",
            "--prompt",
            "go",
        ]);

        assert_eq!(exit, CliExit::Code(1));
        assert!(
            harness
                .fixture()
                .workspace()
                .state_changing_calls()
                .is_empty()
        );
    }

    #[test]
    fn new_with_plan_launches_the_agent_with_its_plan_args() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--plan",
        ]);

        let launch = harness.fixture().multiplexer().launches().pop().unwrap();
        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(launch.argv(), ["claude", "--permission-mode", "plan"]);
    }

    #[test]
    fn new_without_plan_launches_the_agent_in_build_mode() {
        let harness = CliHarness::new(ServiceFixture::new());

        harness.run(&["new", "--name", "fix-auth", "--repo", "example-project"]);

        let launch = harness.fixture().multiplexer().launches().pop().unwrap();
        assert_eq!(launch.argv(), ["claude"]);
    }

    #[test]
    fn new_with_plan_for_an_agent_without_plan_args_exits_one_before_git() {
        let agent = crate::domain::Agent::new("claude", "claude");
        let fixture =
            ServiceFixture::new().with_config(ServiceFixture::config().with_agents(vec![agent]));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--plan",
        ]);

        assert_eq!(exit, CliExit::Code(1));
        assert!(harness.stderr().contains("it has no plan_args"));
        assert!(
            harness
                .fixture()
                .workspace()
                .state_changing_calls()
                .is_empty()
        );
    }

    #[test]
    fn a_repo_name_matching_two_repos_exits_one_and_lists_both_paths() {
        let scanner = FakeRepoScanner::finding(vec![
            CommandFixture::repo("example-project", "/work/one/example-project"),
            CommandFixture::repo("example-project", "/work/two/example-project"),
        ]);
        let harness = CliHarness::new(ServiceFixture::new().with_scanner(scanner));

        let exit = harness.run(&["new", "--name", "x", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(1));
        assert!(
            harness
                .stderr()
                .contains("/work/one/example-project, /work/two/example-project")
        );
    }

    #[test]
    fn a_repo_value_naming_a_repo_and_a_relative_directory_picks_the_repo() {
        let scanner = FakeRepoScanner::finding(vec![CommandFixture::repo("tools", "/work/tools")]);
        let fixture = ServiceFixture::new().with_scanner(scanner).with_host(
            ServiceFixture::host_for(&[]).with_directory(Path::new("/repos/example-project/tools")),
        );
        let harness = CliHarness::new(fixture);

        harness.run(&["new", "--name", "x", "--repo", "tools"]);

        let spec = harness.fixture().multiplexer().specs().pop().unwrap();
        assert_eq!(spec.metadata().repo_path(), Path::new("/work/tools"));
    }

    #[test]
    fn a_path_repo_value_is_validated_and_matched_to_its_explicit_override() {
        let pinned = Repo::explicit(
            RepoName::parse("pinned").unwrap(),
            Path::new(ServiceFixture::REPO),
            None,
        );
        let fixture = ServiceFixture::new()
            .with_config(ServiceFixture::config().with_repos(vec![pinned]))
            .with_scanner(FakeRepoScanner::finding(Vec::new()));
        let harness = CliHarness::new(fixture);

        harness.run(&["new", "--name", "x", "--repo", "."]);

        let spec = harness.fixture().multiplexer().specs().pop().unwrap();
        assert_eq!(spec.metadata().repo_name().as_str(), "pinned");
    }

    #[test]
    fn an_interrupt_while_the_scan_blocks_ends_new_without_creating() {
        let fixture =
            ServiceFixture::new().with_scanner(FakeRepoScanner::finding(Vec::new()).blocked());
        let harness = CliHarness::new(fixture);
        harness.signals().raise(SIGINT);

        let exit = harness.run(&["new", "--name", "x", "--repo", "example-project"]);

        harness.fixture().scanner().release();
        assert!(matches!(exit, CliExit::Interrupted { signal: SIGINT, .. }));
        assert!(harness.fixture().multiplexer().specs().is_empty());
    }

    #[test]
    fn a_signal_raised_before_acting_ends_the_command_without_running_it() {
        let harness = CliHarness::new(CommandFixture::live());
        harness.signals().raise(SIGINT);

        let exit = harness.run(&["delete", "fix-auth", "--force"]);

        assert!(matches!(exit, CliExit::Interrupted { signal: SIGINT, .. }));
        assert_eq!(
            harness.fixture().multiplexer().live_names(),
            ["ringleader-fix-auth"]
        );
    }

    #[test]
    fn a_hangup_during_the_use_case_lets_it_finish_and_reports_the_signal() {
        let fixture = CommandFixture::live();
        let multiplexer = fixture.shared_multiplexer();
        let harness = CliHarness::new(fixture);
        let signals = harness.signals().clone();
        multiplexer.add_call_hook("kill_session", move || signals.raise(SIGHUP));

        let exit = harness.run(&["delete", "fix-auth", "--force"]);

        assert_eq!(
            exit,
            CliExit::Interrupted {
                signal: SIGHUP,
                code: 0
            }
        );
        assert!(harness.fixture().registry().sessions().is_empty());
        assert!(harness.stderr().contains("finished before stopping"));
    }

    #[test]
    fn a_delete_that_would_lose_work_exits_three_and_names_the_loss() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live().with_workspace(
            ServiceFixture::workspace_for(&[&session])
                .with_dirty(session.worktree_path(), DirtyState::present(2, Vec::new())),
        );
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["delete", "fix-auth"]);

        assert_eq!(exit, CliExit::Code(3));
        assert!(
            harness
                .stderr()
                .contains("2 uncommitted files will be lost")
        );
        assert!(harness.stderr().contains(".env"));
    }

    #[test]
    fn a_refused_delete_into_a_broken_pipe_still_exits_three() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live().with_workspace(
            ServiceFixture::workspace_for(&[&session])
                .with_dirty(session.worktree_path(), DirtyState::present(2, Vec::new())),
        );
        let harness = CliHarness::new(fixture).with_stdout(CapturedWriter::broken_pipe());

        assert_eq!(harness.run(&["delete", "fix-auth"]), CliExit::Code(3));
    }

    #[test]
    fn a_forced_delete_warns_on_stderr_and_prints_the_tip() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live().with_workspace(
            ServiceFixture::workspace_for(&[&session])
                .with_dirty(session.worktree_path(), DirtyState::present(2, Vec::new())),
        );
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["delete", "fix-auth", "--force"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(
            harness
                .stderr()
                .contains("warning: 2 uncommitted files will be lost")
        );
        assert!(harness.stdout().contains(ServiceFixture::TIP));
    }

    #[test]
    fn a_delete_that_leaves_a_stray_session_warns_on_stderr() {
        let recorded = Path::new(ServiceFixture::OTHER_RUNTIME_SOCKET);
        let session = CommandFixture::session().on_socket(recorded);
        let fixture = ServiceFixture::new()
            .with_sessions(std::slice::from_ref(&session))
            .with_workspace(ServiceFixture::workspace_for(&[&session]))
            .with_host(ServiceFixture::host_for(&[&session]).with_tmux_server_on(recorded));
        let harness = CliHarness::new(fixture);

        let exit = harness.run(&["delete", "fix-auth", "--force"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(harness.stderr().contains(&format!(
            "warning: the tmux server at {} still runs",
            recorded.display()
        )));
        assert!(!harness.stdout().contains("kill-session"));
    }

    #[test]
    fn delete_forget_reports_what_it_left_on_disk() {
        let harness = CliHarness::new(CommandFixture::live());

        harness.run(&["delete", "fix-auth", "--forget", "--force"]);

        assert!(harness.stdout().contains("left the worktree"));
    }

    #[test]
    fn a_delete_purges_the_retired_scratch_directories() {
        let harness = CliHarness::new(CommandFixture::holding_one_retired());

        harness.run(&["delete", "fix-auth", "--force"]);

        assert_eq!(harness.fixture().scratch_space().purged().len(), 1);
    }

    #[test]
    fn every_changing_command_purges_as_the_tui_does_after_each_change() {
        let harness = CliHarness::new(CommandFixture::holding_one_retired());

        harness.run(&["stop", "fix-auth"]);

        assert_eq!(harness.fixture().scratch_space().purged().len(), 1);
    }

    #[test]
    fn a_command_that_changes_nothing_purges_nothing() {
        let harness = CliHarness::new(CommandFixture::holding_one_retired());

        harness.run(&["list"]);

        assert!(harness.fixture().scratch_space().purged().is_empty());
    }

    #[test]
    fn unknown_names_exit_two_and_unmanaged_sessions_exit_three() {
        let stranger = ServiceFixture::session("mystery");
        let fixture = ServiceFixture::new().with_multiplexer(
            FakeMultiplexer::new().with_live(ServiceFixture::waiting(&stranger).without_metadata()),
        );
        let harness = CliHarness::new(fixture);

        for command in [["restart", "nope"], ["delete", "nope"]] {
            assert_eq!(harness.run(&command), CliExit::Code(2));
        }
        assert_eq!(harness.run(&["rename", "nope", "other"]), CliExit::Code(2));
        for command in [["restart", "mystery"], ["delete", "mystery"]] {
            assert_eq!(harness.run(&command), CliExit::Code(3));
        }
        assert_eq!(
            harness.run(&["rename", "mystery", "other"]),
            CliExit::Code(3)
        );
    }

    #[test]
    fn restart_all_prints_each_restarted_session_and_exits_zero() {
        let harness = CliHarness::new(CommandFixture::stopped(
            &["alpha", "bravo"],
            &["alpha", "bravo"],
        ));

        let exit = harness.run(&["restart", "--all"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(harness.stdout(), "restarted alpha\nrestarted bravo\n");
    }

    #[test]
    fn restart_all_names_each_failure_and_exits_with_its_code() {
        let harness = CliHarness::new(CommandFixture::stopped(&["alpha", "bravo"], &["bravo"]));

        let exit = harness.run(&["restart", "--all"]);

        assert_eq!(exit, CliExit::Code(1));
        assert!(
            harness.stderr().contains("ringleader: alpha: worktree "),
            "{}",
            harness.stderr()
        );
        assert_eq!(harness.stdout(), "restarted bravo\n");
    }

    #[test]
    fn restart_all_without_an_exited_or_stopped_session_says_so_and_exits_zero() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["restart", "--all"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(
            harness.stderr(),
            "no exited or stopped session to restart\n"
        );
    }

    #[test]
    fn restart_all_takes_the_write_lock_once() {
        let harness = CliHarness::new(CommandFixture::stopped(
            &["alpha", "bravo"],
            &["alpha", "bravo"],
        ));

        harness.run(&["restart", "--all"]);

        assert_eq!(harness.lock_acquisitions(), ["try"]);
    }

    #[test]
    fn restart_of_a_waiting_session_exits_three() {
        let harness = CliHarness::new(CommandFixture::live());

        assert_eq!(harness.run(&["restart", "fix-auth"]), CliExit::Code(3));
    }

    #[test]
    fn restart_of_a_session_whose_agent_is_gone_exits_one() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live()
            .with_config(ServiceFixture::config().with_agents(vec![]))
            .with_multiplexer(FakeMultiplexer::new().with_live(ServiceFixture::exited(&session)));
        let harness = CliHarness::new(fixture);

        assert_eq!(harness.run(&["restart", "fix-auth"]), CliExit::Code(1));
    }

    #[test]
    fn stop_prints_the_stopped_session() {
        let harness = CliHarness::new(CommandFixture::live());

        assert_eq!(harness.run(&["stop", "fix-auth"]), CliExit::Code(0));
        assert_eq!(harness.stdout(), "stopped fix-auth\n");
    }

    #[test]
    fn stop_of_a_stopped_session_exits_three() {
        let harness =
            CliHarness::new(CommandFixture::live().with_multiplexer(FakeMultiplexer::new()));

        assert_eq!(harness.run(&["stop", "fix-auth"]), CliExit::Code(3));
    }

    #[test]
    fn stop_with_a_repo_prints_each_stopped_session_of_that_repo() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["stop", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(harness.stdout(), "stopped fix-auth\n");
    }

    #[test]
    fn stop_of_several_sessions_keeps_going_past_a_refusal_and_exits_with_its_code() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["stop", "missing", "fix-auth"]);

        assert_eq!(exit, CliExit::Code(CliExit::NOT_FOUND));
        assert!(harness.stderr().starts_with("ringleader: missing: "));
        assert_eq!(harness.stdout(), "stopped fix-auth\n");
    }

    #[test]
    fn stop_with_a_repo_notes_a_skipped_working_session() {
        let session = CommandFixture::session();
        let harness =
            CliHarness::new(CommandFixture::live().with_multiplexer(
                FakeMultiplexer::new().with_live(ServiceFixture::working(&session)),
            ));

        let exit = harness.run(&["stop", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(
            harness.stderr().contains("skipped fix-auth, working"),
            "{}",
            harness.stderr()
        );
    }

    #[test]
    fn stop_with_a_repo_exits_with_the_code_of_a_refused_stop() {
        let harness = CliHarness::new(
            CommandFixture::live().with_multiplexer(
                FakeMultiplexer::new()
                    .with_live(ServiceFixture::waiting(&CommandFixture::session()))
                    .with_caller("ringleader-fix-auth"),
            ),
        );

        let exit = harness.run(&["stop", "--repo", "example-project"]);

        assert_eq!(exit, CliExit::Code(3));
        assert!(
            harness.stderr().contains("fix-auth: "),
            "{}",
            harness.stderr()
        );
    }

    #[test]
    fn restart_of_several_sessions_restarts_only_the_named_ones() {
        let harness = CliHarness::new(CommandFixture::stopped(
            &["alpha", "bravo", "charlie"],
            &["alpha", "bravo", "charlie"],
        ));

        let exit = harness.run(&["restart", "alpha", "charlie"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(harness.stdout(), "restarted alpha\nrestarted charlie\n");
    }

    #[test]
    fn delete_of_several_sessions_deletes_each() {
        let harness = CliHarness::new(CommandFixture::stopped(
            &["alpha", "bravo"],
            &["alpha", "bravo"],
        ));

        let exit = harness.run(&["delete", "alpha", "bravo"]);

        assert_eq!(exit, CliExit::Code(0));
        assert!(harness.fixture().registry().sessions().is_empty());
    }

    #[test]
    fn rename_prints_the_new_name() {
        let harness = CliHarness::new(CommandFixture::live());

        assert_eq!(
            harness.run(&["rename", "fix-auth", "fix-login"]),
            CliExit::Code(0)
        );
        assert_eq!(harness.stdout(), "renamed fix-auth to fix-login\n");
    }

    #[test]
    fn a_changing_command_records_a_pending_rekey_before_it_acts() {
        let harness = CliHarness::new(CommandFixture::renamed_by_hand());

        harness.run(&["restart", "unrelated"]);

        assert_eq!(
            harness.fixture().registry().sessions()[0].name().as_str(),
            "fix-login"
        );
    }

    #[test]
    fn new_records_a_pending_rekey_even_when_its_repo_is_unknown() {
        let harness = CliHarness::new(CommandFixture::renamed_by_hand());

        harness.run(&["new", "--name", "other", "--repo", "no-such-repo"]);

        assert_eq!(
            harness.fixture().registry().sessions()[0].name().as_str(),
            "fix-login"
        );
    }

    #[test]
    fn attach_targets_the_agent_pane_as_the_tui_does() {
        let harness = CliHarness::new(CommandFixture::live());

        assert_eq!(harness.run(&["attach", "fix-auth"]), CliExit::Code(0));
        assert_eq!(
            harness.fixture().multiplexer().attached(),
            [AttachTarget::Agent("ringleader-fix-auth".to_string())]
        );
    }

    #[test]
    fn attach_names_the_delete_command_for_a_delete_requested_from_the_session_menu() {
        let harness = CliHarness::new(CommandFixture::live_with_delete_request());

        harness.run(&["attach", "fix-auth"]);

        assert_eq!(harness.stdout(), "run ringleader delete fix-auth\n");
    }

    #[test]
    fn attach_names_the_new_command_in_the_repo_of_a_new_session_requested_from_the_session_menu() {
        let repo = PathBuf::from(ServiceFixture::REPO);
        let harness = CliHarness::new(CommandFixture::live_with_new_session_request(Some(repo)));

        harness.run(&["attach", "fix-auth"]);

        assert_eq!(
            harness.stdout(),
            format!(
                "run ringleader new --name <name> --repo {}\n",
                ServiceFixture::REPO
            )
        );
    }

    #[test]
    fn attach_leaves_the_repo_to_fill_in_for_a_new_session_requested_from_a_session_without_one() {
        let harness = CliHarness::new(CommandFixture::live_with_new_session_request(None));

        harness.run(&["attach", "fix-auth"]);

        assert_eq!(
            harness.stdout(),
            "run ringleader new --name <name> --repo <repo>\n"
        );
    }

    #[test]
    fn attach_clears_the_new_session_request_it_finds() {
        let harness = CliHarness::new(CommandFixture::live_with_new_session_request(None));

        harness.run(&["attach", "fix-auth"]);

        assert_eq!(
            harness.fixture().multiplexer().recorded_return_request(),
            None
        );
    }

    #[test]
    fn attach_clears_the_return_request_it_finds() {
        let harness = CliHarness::new(CommandFixture::live_with_delete_request());

        harness.run(&["attach", "fix-auth"]);

        assert_eq!(
            harness.fixture().multiplexer().recorded_return_request(),
            None
        );
    }

    #[test]
    fn attach_from_a_pane_of_the_own_server_exits_three() {
        let session = CommandFixture::session();
        let fixture = CommandFixture::live().with_multiplexer(
            FakeMultiplexer::new()
                .with_live(ServiceFixture::waiting(&session))
                .called_from_own_pane(),
        );
        let harness = CliHarness::new(fixture);

        assert_eq!(harness.run(&["attach", "fix-auth"]), CliExit::Code(3));
        assert!(
            harness
                .stderr()
                .contains("run Ringleader from another terminal")
        );
    }

    #[test]
    fn new_reads_a_large_prompt_unchanged_from_standard_input() {
        let prompt = PromptFixture::large();
        let harness =
            CliHarness::new(ServiceFixture::new()).with_input(FakeCliInput::holding(&prompt));

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            "-",
        ]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(PromptFixture::created_prompt(&harness), prompt);
    }

    #[test]
    fn new_reads_a_large_prompt_unchanged_from_a_file() {
        let prompt = PromptFixture::large();
        let harness = CliHarness::new(ServiceFixture::new())
            .with_prompt_files(FakePromptFiles::default().holding(PromptFixture::PATH, &prompt));

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            PromptFixture::PATH,
        ]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(PromptFixture::created_prompt(&harness), prompt);
    }

    #[test]
    fn send_reads_a_large_prompt_unchanged_from_standard_input() {
        let prompt = PromptFixture::large();
        let harness = PromptFixture::live_with_standard_input(&prompt);

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", "-"]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(PromptFixture::submitted(&harness), vec![prompt]);
    }

    #[test]
    fn send_reads_a_large_prompt_unchanged_from_a_file() {
        let prompt = PromptFixture::large();
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, &prompt),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(0));
        assert_eq!(PromptFixture::submitted(&harness), vec![prompt]);
    }

    #[test]
    fn a_prompt_file_drops_its_trailing_line_ends() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, "fix the login\n\n"),
        );

        harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(PromptFixture::submitted(&harness), ["fix the login"]);
    }

    #[test]
    fn a_prompt_file_that_holds_no_text_exits_one_and_names_the_flag() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, ""),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: {} holds no prompt",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn a_standard_input_that_holds_no_text_exits_one_and_names_the_flag() {
        let harness = PromptFixture::live_with_standard_input("");

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", "-"]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(
            harness
                .stderr()
                .contains("--prompt-file: standard input holds no prompt")
        );
    }

    #[test]
    fn a_prompt_file_of_only_line_ends_holds_no_prompt() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, "\n\r\n\n"),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: {} holds no prompt",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn a_standard_input_of_only_line_ends_holds_no_prompt() {
        let harness = PromptFixture::live_with_standard_input("\n\r\n\n");

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", "-"]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(
            harness
                .stderr()
                .contains("--prompt-file: standard input holds no prompt")
        );
    }

    #[test]
    fn new_refuses_a_prompt_file_of_only_spaces() {
        let harness = CliHarness::new(ServiceFixture::new())
            .with_prompt_files(FakePromptFiles::default().holding(PromptFixture::PATH, "  \n"));

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            PromptFixture::PATH,
        ]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: {} holds no prompt",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn send_refuses_a_prompt_file_of_only_spaces() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, "  \n"),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: {} holds no prompt",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn new_refuses_a_standard_input_of_only_a_tab() {
        let harness =
            CliHarness::new(ServiceFixture::new()).with_input(FakeCliInput::holding("\t\n"));

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            "-",
        ]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(
            harness
                .stderr()
                .contains("--prompt-file: standard input holds no prompt")
        );
    }

    #[test]
    fn a_prompt_file_keeps_its_leading_spaces() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().holding(PromptFixture::PATH, "  fix the login"),
        );

        harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(PromptFixture::submitted(&harness), ["  fix the login"]);
    }

    #[test]
    fn a_prompt_file_path_with_no_file_exits_one_and_names_the_path() {
        let harness = PromptFixture::live_with_prompt_files(FakePromptFiles::default());

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: no file at {}",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn a_prompt_file_that_cannot_be_read_exits_one_and_names_the_path() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().failing(PromptFixture::PATH, PromptFileError::Unreadable),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: cannot read {}",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn a_prompt_file_that_is_not_text_exits_one_and_names_the_path() {
        let harness = PromptFixture::live_with_prompt_files(
            FakePromptFiles::default().failing(PromptFixture::PATH, PromptFileError::NotText),
        );

        let exit = harness.run(&["send", "fix-auth", "--prompt-file", PromptFixture::PATH]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: {} is not UTF-8 text",
            PromptFixture::PATH
        )));
    }

    #[test]
    fn new_with_a_missing_prompt_file_fails_before_the_write_lock() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            PromptFixture::PATH,
        ]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.stderr().contains(&format!(
            "--prompt-file: no file at {}",
            PromptFixture::PATH
        )));
        assert!(harness.lock_acquisitions().is_empty());
    }

    #[test]
    fn new_reads_standard_input_to_its_end_before_the_write_lock() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let input = FakeCliInput::holding("fix the login").recording(Arc::clone(&log));
        let lock = FakeLock::free().recording(Arc::clone(&log));
        let harness = CliHarness::new(ServiceFixture::new())
            .with_input(input)
            .with_lock(lock);

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--prompt-file",
            "-",
        ]);

        assert_eq!(exit, CliExit::Code(0));
        let events = log.lock().unwrap();
        let position = |event: &str| events.iter().position(|item| item == event);
        assert!(
            matches!(
                (
                    position(FakeCliInput::READ_TO_END),
                    position("acquire try")
                ),
                (Some(read), Some(acquire)) if read < acquire
            ),
            "{events:?}"
        );
    }

    struct ChangeJsonFixture;

    impl ChangeJsonFixture {
        fn envelope(harness: &CliHarness) -> serde_json::Value {
            serde_json::from_str(&harness.stdout()).unwrap()
        }

        fn pinned(text: &'static str) -> String {
            text.replace("<build>", BuildVersion::CURRENT.text())
        }

        fn exited(names: &[&str]) -> ServiceFixture {
            let sessions: Vec<Session> = names
                .iter()
                .map(|name| ServiceFixture::session(name))
                .collect();
            let present: Vec<&Session> = sessions.iter().collect();
            let multiplexer = present
                .iter()
                .fold(FakeMultiplexer::new(), |multiplexer, session| {
                    multiplexer.with_live(ServiceFixture::exited(session))
                });
            ServiceFixture::new()
                .with_sessions(&sessions)
                .with_workspace(ServiceFixture::workspace_for(&present))
                .with_host(ServiceFixture::host_for(&present))
                .with_multiplexer(multiplexer)
        }

        fn run_stop_with_a_missing_name() -> (CliHarness, CliExit) {
            let harness = CliHarness::new(CommandFixture::live());
            let exit = harness.run(&["stop", "fix-auth", "missing", "--json"]);
            (harness, exit)
        }

        fn run_restart_with_a_warning() -> (CliHarness, CliExit) {
            let fixture = Self::exited(&["alpha", "bravo"])
                .with_directory_environment(ServiceFixture::not_allowed_envrc("alpha"));
            let harness = CliHarness::new(fixture);
            let exit = harness.run(&["restart", "alpha", "bravo", "--json"]);
            (harness, exit)
        }

        fn with_dirty(files: u64) -> ServiceFixture {
            let session = CommandFixture::session();
            CommandFixture::live().with_workspace(
                ServiceFixture::workspace_for(&[&session]).with_dirty(
                    session.worktree_path(),
                    DirtyState::present(files, Vec::new()),
                ),
            )
        }

        fn refused_impact(harness: &CliHarness) -> String {
            let json = Self::envelope(harness);
            json["result"]["results"][0]["error"]["impact"].to_string()
        }

        fn stop_repo_with_a_working_session() -> (CliHarness, CliExit) {
            let session = CommandFixture::session();
            let harness = CliHarness::new(CommandFixture::live().with_multiplexer(
                FakeMultiplexer::new().with_live(ServiceFixture::working(&session)),
            ));
            let exit = harness.run(&["stop", "--repo", "example-project", "--json"]);
            (harness, exit)
        }
    }

    #[test]
    fn new_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&[
            "new",
            "--name",
            "fix-auth",
            "--repo",
            "example-project",
            "--json",
        ]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/new.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn send_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["send", "fix-auth", "review the diff", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/send.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn rename_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["rename", "fix-auth", "fix-login", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/rename.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn stop_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["stop", "fix-auth", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/stop.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn restart_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(ChangeJsonFixture::exited(&["fix-auth"]));

        let exit = harness.run(&["restart", "fix-auth", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/restart.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn stop_json_reports_a_stopped_name_and_a_failed_name() {
        let (harness, _) = ChangeJsonFixture::run_stop_with_a_missing_name();

        let json = ChangeJsonFixture::envelope(&harness);
        let results = json["result"]["results"].as_array().unwrap();
        assert_eq!(results[0]["name"], "fix-auth");
        assert_eq!(results[0]["result"], "stopped");
        assert_eq!(results[1]["name"], "missing");
        assert_eq!(results[1]["error"]["code"], "not-found");
        assert!(results[1]["result"].is_null());
    }

    #[test]
    fn stop_json_exits_with_the_first_failure() {
        let (_, exit) = ChangeJsonFixture::run_stop_with_a_missing_name();

        assert_eq!(exit, CliExit::Code(CliExit::NOT_FOUND));
    }

    #[test]
    fn stop_json_prints_no_standard_error() {
        let (harness, _) = ChangeJsonFixture::run_stop_with_a_missing_name();

        assert_eq!(harness.stderr(), "");
    }

    #[test]
    fn restart_json_keeps_a_warning_in_the_result() {
        let (harness, _) = ChangeJsonFixture::run_restart_with_a_warning();

        let json = ChangeJsonFixture::envelope(&harness);
        let results = json["result"]["results"].as_array().unwrap();
        assert_eq!(results[0]["name"], "alpha");
        assert!(results[0]["warning"].is_string());
        assert_eq!(results[1]["name"], "bravo");
        assert!(results[1]["warning"].is_null());
    }

    #[test]
    fn restart_json_exits_zero() {
        let (_, exit) = ChangeJsonFixture::run_restart_with_a_warning();

        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn restart_json_prints_no_standard_error() {
        let (harness, _) = ChangeJsonFixture::run_restart_with_a_warning();

        assert_eq!(harness.stderr(), "");
    }

    #[test]
    fn stop_repo_json_names_the_skipped_session() {
        let (harness, _) = ChangeJsonFixture::stop_repo_with_a_working_session();

        let json = ChangeJsonFixture::envelope(&harness);
        let skipped = json["result"]["skipped"].as_array().unwrap();
        assert_eq!(skipped[0]["name"], "fix-auth");
    }

    #[test]
    fn stop_repo_json_gives_the_skip_reason() {
        let (harness, _) = ChangeJsonFixture::stop_repo_with_a_working_session();

        let json = ChangeJsonFixture::envelope(&harness);
        let skipped = json["result"]["skipped"].as_array().unwrap();
        assert_eq!(skipped[0]["reason"], "working");
    }

    #[test]
    fn stop_repo_json_reports_no_stopped_result() {
        let (harness, _) = ChangeJsonFixture::stop_repo_with_a_working_session();

        let json = ChangeJsonFixture::envelope(&harness);
        assert_eq!(json["result"]["results"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn stop_repo_json_prints_no_standard_error() {
        let (harness, _) = ChangeJsonFixture::stop_repo_with_a_working_session();

        assert_eq!(harness.stderr(), "");
    }

    #[test]
    fn stop_repo_json_exits_zero() {
        let (_, exit) = ChangeJsonFixture::stop_repo_with_a_working_session();

        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn delete_json_matches_the_pinned_envelope() {
        let harness = CliHarness::new(CommandFixture::live());

        let exit = harness.run(&["delete", "fix-auth", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!("../../tests/fixtures/contract/delete.json"))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn delete_json_reports_a_refusal_of_a_dirty_worktree() {
        let harness = CliHarness::new(ChangeJsonFixture::with_dirty(2));

        let exit = harness.run(&["delete", "fix-auth", "--json"]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!(
                "../../tests/fixtures/contract/delete-refused.json"
            ))
        );
        assert_eq!(harness.stderr(), "");
        assert_eq!(exit, CliExit::Code(3));
    }

    #[test]
    fn a_refused_json_delete_keeps_the_session() {
        let harness = CliHarness::new(ChangeJsonFixture::with_dirty(2));

        harness.run(&["delete", "fix-auth", "--json"]);

        assert_eq!(harness.fixture().registry().sessions().len(), 1);
    }

    #[test]
    fn delete_json_with_the_seen_impact_of_a_refusal_deletes_the_session() {
        let refusal = CliHarness::new(ChangeJsonFixture::with_dirty(2));
        refusal.run(&["delete", "fix-auth", "--json"]);
        let seen = ChangeJsonFixture::refused_impact(&refusal);
        let harness = CliHarness::new(ChangeJsonFixture::with_dirty(2));

        let exit = harness.run(&["delete", "fix-auth", "--json", "--if-impact", &seen]);

        let json = ChangeJsonFixture::envelope(&harness);
        assert_eq!(json["result"]["results"][0]["result"], "deleted");
        assert!(harness.fixture().registry().sessions().is_empty());
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn delete_json_with_a_seen_impact_that_the_worktree_outgrew_prints_the_measured_impact() {
        let seen = r#"{"dirty_files":1,"unmerged_commits":0,"nested_repos":[],"processes":[],"working":false}"#;
        let harness = CliHarness::new(ChangeJsonFixture::with_dirty(2));

        let exit = harness.run(&["delete", "fix-auth", "--json", "--if-impact", seen]);

        assert_eq!(
            harness.stdout(),
            ChangeJsonFixture::pinned(include_str!(
                "../../tests/fixtures/contract/delete-refused.json"
            ))
        );
        assert_eq!(harness.fixture().registry().sessions().len(), 1);
        assert_eq!(exit, CliExit::Code(3));
    }

    #[test]
    fn delete_forget_json_reports_no_worktree_warning() {
        let harness = CliHarness::new(CommandFixture::live());

        harness.run(&["delete", "fix-auth", "--forget", "--json"]);

        let json = ChangeJsonFixture::envelope(&harness);
        let warnings = json["result"]["results"][0]["impact"]["warnings"]
            .as_array()
            .unwrap();
        assert!(warnings.is_empty());
    }

    #[test]
    fn delete_json_reports_one_result_for_each_name() {
        let harness = CliHarness::new(CommandFixture::stopped(
            &["alpha", "bravo"],
            &["alpha", "bravo"],
        ));

        let exit = harness.run(&["delete", "alpha", "bravo", "--json"]);

        let json = ChangeJsonFixture::envelope(&harness);
        let results = json["result"]["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["name"], "alpha");
        assert_eq!(results[1]["name"], "bravo");
        assert_eq!(exit, CliExit::Code(0));
    }

    #[test]
    fn delete_with_several_names_and_a_seen_impact_fails_before_the_write_lock() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&["delete", "alpha", "bravo", "--if-impact", "{}"]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.lock_acquisitions().is_empty());
    }

    #[test]
    fn delete_with_an_unparsable_seen_impact_fails_before_the_write_lock() {
        let harness = CliHarness::new(ServiceFixture::new());

        let exit = harness.run(&["delete", "alpha", "--if-impact", "not json"]);

        assert_eq!(exit, CliExit::Code(CliExit::FAILURE));
        assert!(harness.lock_acquisitions().is_empty());
    }
}
