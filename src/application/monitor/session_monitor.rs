use std::path::PathBuf;
use std::sync::Arc;

use super::base_branch_resolver::BaseBranchResolver;
use super::diff_base_resolver::DiffBaseResolver;
use crate::application::Pending;
use crate::application::ServiceError;
use crate::application::ServicePorts;
use crate::application::ports::{Clock, HostProbe, Multiplexer, StartPoint, Workspace};
use crate::application::reconciliation::Reconciliation;
use crate::application::repo_merge::RepoMerge;
use crate::application::session_reconciler::SessionReconciler;
use crate::domain::{
    BaseBranch, Branch, Config, DiffStat, KeyBindings, Session, SessionObservation, SessionSize,
};

pub struct SessionMonitor {
    multiplexer: Arc<dyn Multiplexer>,
    diff_workspace: Arc<dyn Workspace>,
    host: Arc<dyn HostProbe>,
    clock: Arc<dyn Clock>,
}

impl SessionMonitor {
    pub fn new(ports: &ServicePorts) -> Self {
        Self {
            multiplexer: ports.tmux().multiplexer(),
            diff_workspace: ports.repos().diff_workspace(),
            host: ports.repos().host(),
            clock: ports.state().clock(),
        }
    }

    pub fn observe_all(&self) -> Result<Vec<SessionObservation>, ServiceError> {
        Ok(self.multiplexer.observe_all()?)
    }

    pub fn observe_all_with_permission_prompts(
        &self,
    ) -> Result<Vec<SessionObservation>, ServiceError> {
        let observations = self.observe_all()?;
        Ok(observations
            .into_iter()
            .map(|observation| self.with_permission_prompt(observation))
            .collect())
    }

    fn with_permission_prompt(&self, observation: SessionObservation) -> SessionObservation {
        if !observation.shows_a_live_agent() {
            return observation;
        }
        match self.multiplexer.permission_prompt(observation.tmux_name()) {
            Ok(Some(permission_prompt)) => observation.with_permission_prompt(permission_prompt),
            Ok(None) => observation,
            Err(error) => {
                log::warn!(
                    "could not look for a permission prompt in {}: {error}",
                    observation.tmux_name()
                );
                observation
            }
        }
    }

    pub fn start_observing(&self) -> Pending<Vec<SessionObservation>> {
        let multiplexer = Arc::clone(&self.multiplexer);
        Pending::start(move || Ok(multiplexer.observe_all()?))
    }

    pub fn reconcile(
        &self,
        entries: &[Session],
        config: &Config,
        observations: Vec<SessionObservation>,
    ) -> Reconciliation {
        let now = self.clock.now_epoch_seconds();
        let reconciler = SessionReconciler::new(config, self.host.as_ref(), now);
        reconciler.reconcile(entries, observations)
    }

    pub fn diff_stat(
        &self,
        session: &Session,
        sessions: &[Session],
        config: &Config,
    ) -> Result<DiffStat, ServiceError> {
        self.diff_measurement(session, sessions, config).measure()
    }

    pub fn start_diff(
        &self,
        session: &Session,
        sessions: &[Session],
        config: &Config,
    ) -> Pending<DiffStat> {
        let measurement = self.diff_measurement(session, sessions, config);
        Pending::start(move || measurement.measure())
    }

    pub fn start_preview(&self, tmux_name: &str) -> Pending<String> {
        let multiplexer = Arc::clone(&self.multiplexer);
        let tmux_name = tmux_name.to_string();
        Pending::start(move || Ok(multiplexer.capture_pane(&tmux_name)?))
    }

    pub fn start_fitted_preview(&self, tmux_name: &str, size: SessionSize) -> Pending<String> {
        let multiplexer = Arc::clone(&self.multiplexer);
        let tmux_name = tmux_name.to_string();
        Pending::start(move || {
            if let Err(error) = multiplexer.fit_agent_window(&tmux_name, size) {
                log::warn!("{error}");
            }
            Ok(multiplexer.capture_pane(&tmux_name)?)
        })
    }

    pub fn server_key_bindings(&self) -> Option<KeyBindings> {
        let running = self
            .multiplexer
            .server_config(&KeyBindings::default())
            .ok()??;
        running.key_bindings().cloned()
    }

    fn diff_measurement(
        &self,
        session: &Session,
        sessions: &[Session],
        config: &Config,
    ) -> DiffMeasurement {
        let repos = RepoMerge::new(self.host.as_ref());
        DiffMeasurement {
            workspace: Arc::clone(&self.diff_workspace),
            worktree: session.worktree_path().to_path_buf(),
            recorded: StartPoint::from_base_commit(session.base_commit()),
            requested: session.requested_base_branch().cloned(),
            configured: repos
                .configured_base_branch(session, config.repos())
                .cloned(),
            session_branches: repos.session_branches_in(session.repo_path(), sessions),
        }
    }
}

struct DiffMeasurement {
    workspace: Arc<dyn Workspace>,
    worktree: PathBuf,
    recorded: StartPoint,
    requested: Option<BaseBranch>,
    configured: Option<BaseBranch>,
    session_branches: Vec<Branch>,
}

impl DiffMeasurement {
    fn measure(self) -> Result<DiffStat, ServiceError> {
        let workspace = self.workspace.as_ref();
        let base_branch = BaseBranchResolver::new(workspace).resolve(
            &self.worktree,
            self.requested.as_ref(),
            self.configured.as_ref(),
        )?;
        let measured_from = DiffBaseResolver::new(workspace)
            .skipping(self.session_branches)
            .resolve(&self.worktree, &self.recorded, base_branch)?;
        Ok(workspace.diff_stat(&self.worktree, &measured_from)?)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::application::ports::{MultiplexerError, StartPoint};
    use crate::domain::{
        BaseBranch, BaseBranchLadder, Branch, Config, DiffStat, PermissionPrompt, Repo, RepoName,
        Session, SessionObservation, SessionSize, SessionState, SessionSummary,
    };
    use crate::test_support::{FakeMultiplexer, FakeWorkspace, LogCapture, ServiceFixture};

    struct MonitorFixture;

    impl MonitorFixture {
        const SESSION: &'static str = "alpha";
        const BASE_BRANCH: &'static str = "develop";
        const SYMLINKED_REPO: &'static str = "/links/example-project";
        const OTHER_REPO: &'static str = "/repos/other-project";

        fn fixture_with_repo_at(repo_path: &str) -> ServiceFixture {
            let session = ServiceFixture::session(Self::SESSION);
            ServiceFixture::new()
                .with_sessions(&[session])
                .with_config(Self::config_with_repo_at(repo_path))
        }

        fn config_with_repo_at(repo_path: &str) -> Config {
            let repo = Repo::explicit(
                RepoName::parse("pinned").unwrap(),
                Path::new(repo_path),
                BaseBranch::new(Self::BASE_BRANCH),
            );
            ServiceFixture::config().with_repos(vec![repo])
        }

        fn measure(fixture: &ServiceFixture) {
            fixture.service().diff_stats(&[Self::SESSION.to_string()]);
        }

        fn measure_in_the_background(fixture: &ServiceFixture) {
            let measurement = fixture.service().start_diff(Self::SESSION).unwrap();
            measurement.wait_unless(|| false);
        }

        fn branch_lookups(fixture: &ServiceFixture) -> Vec<Vec<Branch>> {
            Self::measure(fixture);
            Self::recorded_branch_lookups(fixture)
        }

        fn background_branch_lookups(fixture: &ServiceFixture) -> Vec<Vec<Branch>> {
            Self::measure_in_the_background(fixture);
            Self::recorded_branch_lookups(fixture)
        }

        fn recorded_branch_lookups(fixture: &ServiceFixture) -> Vec<Vec<Branch>> {
            let requests = fixture.workspace().branch_tip_requests();
            requests.into_iter().map(|(_, branches)| branches).collect()
        }

        fn configured_lookups() -> Vec<Vec<Branch>> {
            let base_branch = BaseBranch::new(Self::BASE_BRANCH).unwrap();
            vec![base_branch.branches_and_origin_copy()]
        }
    }

    #[test]
    fn a_window_that_cannot_be_fitted_is_still_captured() {
        let multiplexer = FakeMultiplexer::new()
            .with_capture("ringleader-alpha", "agent output")
            .failing(
                "fit_agent_window",
                MultiplexerError::WindowNotFitted {
                    tmux_name: "ringleader-alpha".to_string(),
                },
            );
        let fixture = ServiceFixture::new().with_multiplexer(multiplexer);

        let preview = fixture
            .service()
            .start_fitted_preview("ringleader-alpha", SessionSize::new(46, 22));

        let captured = preview.wait_unless(|| false).unwrap().unwrap();
        assert_eq!(captured, "agent output");
    }

    #[test]
    fn the_base_branch_configured_for_the_session_repo_reaches_the_diff() {
        let fixture = MonitorFixture::fixture_with_repo_at(ServiceFixture::REPO);

        assert_eq!(
            MonitorFixture::branch_lookups(&fixture),
            MonitorFixture::configured_lookups()
        );
    }

    #[test]
    fn the_background_diff_uses_the_configured_base_branch_too() {
        let fixture = MonitorFixture::fixture_with_repo_at(ServiceFixture::REPO);

        assert_eq!(
            MonitorFixture::background_branch_lookups(&fixture),
            MonitorFixture::configured_lookups()
        );
    }

    #[test]
    fn a_repo_configured_through_a_symlink_still_gives_its_base_branch() {
        let host = ServiceFixture::host_for(&[]).with_canonical(
            Path::new(MonitorFixture::SYMLINKED_REPO),
            Path::new(ServiceFixture::REPO),
        );
        let fixture =
            MonitorFixture::fixture_with_repo_at(MonitorFixture::SYMLINKED_REPO).with_host(host);

        assert_eq!(
            MonitorFixture::branch_lookups(&fixture),
            MonitorFixture::configured_lookups()
        );
    }

    #[test]
    fn a_base_branch_configured_for_another_repo_is_not_used() {
        let fixture = MonitorFixture::fixture_with_repo_at(MonitorFixture::OTHER_REPO);

        assert_eq!(
            MonitorFixture::branch_lookups(&fixture),
            [BaseBranchLadder::new(None).diff_lookups()]
        );
    }

    #[test]
    fn the_diff_is_measured_through_the_diff_poll_workspace() {
        let worktree = ServiceFixture::worktree_path(MonitorFixture::SESSION);
        let diff = DiffStat::from_changes([], 4);
        let fixture = MonitorFixture::fixture_with_repo_at(ServiceFixture::REPO)
            .with_diff_workspace(FakeWorkspace::default().with_diff(&worktree, diff));

        let measured = fixture
            .service()
            .diff_stats(&[MonitorFixture::SESSION.to_string()]);

        assert_eq!(measured[0].1, Ok(diff));
    }

    #[test]
    fn the_diff_measures_from_the_merge_base_it_finds() {
        let merge_base = "6666666666666666666666666666666666666666";
        let worktree = ServiceFixture::worktree_path(MonitorFixture::SESSION);
        let fixture = MonitorFixture::fixture_with_repo_at(ServiceFixture::REPO)
            .with_workspace(FakeWorkspace::default().with_merge_bases(&worktree, &[merge_base]));

        MonitorFixture::measure(&fixture);

        assert_eq!(
            fixture.workspace().diff_bases(),
            [StartPoint::Commit(merge_base.to_string())]
        );
    }

    #[test]
    fn another_sessions_branch_named_main_is_not_measured_with() {
        let master_tip = "8888888888888888888888888888888888888888";
        let session = ServiceFixture::session(MonitorFixture::SESSION);
        let worktree = ServiceFixture::worktree_path(MonitorFixture::SESSION);
        let workspace = FakeWorkspace::default()
            .with_branch_tip(
                &worktree,
                Branch::Local("main".to_string()),
                FakeWorkspace::DEFAULT_START,
            )
            .with_branch_tip(&worktree, Branch::Local("master".to_string()), master_tip);
        let fixture = ServiceFixture::new()
            .with_sessions(&[session.clone(), ServiceFixture::session("main")])
            .with_workspace(workspace);

        MonitorFixture::measure(&fixture);

        assert_eq!(
            fixture.workspace().merge_base_requests(),
            [vec![
                session.base_commit().to_string(),
                master_tip.to_string()
            ]]
        );
    }

    #[test]
    fn a_requested_base_branch_wins_over_the_configured_one() {
        let session = ServiceFixture::session_based_on(MonitorFixture::SESSION, "release");
        let worktree = session.worktree_path().to_path_buf();
        let release_tip = (
            Branch::Local("release".to_string()),
            FakeWorkspace::DEFAULT_START,
        );
        let fixture = ServiceFixture::new()
            .with_sessions(&[session])
            .with_workspace(FakeWorkspace::default().with_branch_tips(&worktree, &[release_tip]))
            .with_config(MonitorFixture::config_with_repo_at(ServiceFixture::REPO));
        let release = BaseBranch::new("release").unwrap();

        assert_eq!(
            MonitorFixture::branch_lookups(&fixture).last(),
            Some(&release.branches_and_origin_copy())
        );
    }

    #[test]
    fn a_requested_base_branch_that_no_longer_exists_gives_way_to_the_configured_one() {
        let session = ServiceFixture::session_based_on(MonitorFixture::SESSION, "part1");
        let fixture = ServiceFixture::new()
            .with_sessions(&[session])
            .with_config(MonitorFixture::config_with_repo_at(ServiceFixture::REPO));

        assert_eq!(
            MonitorFixture::branch_lookups(&fixture).last(),
            MonitorFixture::configured_lookups().last()
        );
    }

    struct PromptFixture;

    impl PromptFixture {
        const LINE: &'static str = "Do you want to proceed?";

        fn with(observe: fn(&Session) -> SessionObservation) -> ServiceFixture {
            let session = ServiceFixture::session("fix-auth");
            let multiplexer = FakeMultiplexer::new()
                .with_live(observe(&session))
                .with_permission_prompt(session.tmux_name(), Self::LINE);
            ServiceFixture::new()
                .with_sessions(std::slice::from_ref(&session))
                .with_multiplexer(multiplexer)
        }

        fn only_row(fixture: &ServiceFixture) -> SessionSummary {
            let rows = fixture.service().observe_with_permission_prompts().unwrap();
            rows.into_iter().next().unwrap()
        }

        fn asked(fixture: &ServiceFixture) -> bool {
            let calls = fixture.multiplexer().calls();
            calls
                .iter()
                .any(|call| call.starts_with("permission_prompt"))
        }
    }

    #[test]
    fn a_live_agent_on_a_permission_prompt_awaits_permission_with_its_line() {
        let fixture = PromptFixture::with(ServiceFixture::waiting);

        let row = PromptFixture::only_row(&fixture);

        assert_eq!(row.state(), SessionState::AwaitingPermission);
        assert_eq!(
            row.permission_prompt().map(PermissionPrompt::line),
            Some(PromptFixture::LINE)
        );
    }

    #[test]
    fn an_exited_agent_is_never_asked_for_a_permission_prompt() {
        let fixture = PromptFixture::with(ServiceFixture::exited);

        PromptFixture::only_row(&fixture);

        assert!(!PromptFixture::asked(&fixture));
    }

    #[test]
    fn a_failed_permission_prompt_lookup_leaves_the_session_waiting_and_logs_it() {
        let session = ServiceFixture::session("fix-auth");
        let multiplexer = FakeMultiplexer::new()
            .with_live(ServiceFixture::waiting(&session))
            .failing(
                "permission_prompt",
                MultiplexerError::NoAgentPane {
                    tmux_name: "ringleader-fix-auth".to_string(),
                },
            );
        let fixture = ServiceFixture::new()
            .with_sessions(std::slice::from_ref(&session))
            .with_multiplexer(multiplexer);
        let logs = LogCapture::installed();
        let before = logs.count_containing("could not look for a permission prompt");

        let row = PromptFixture::only_row(&fixture);

        assert_eq!(row.state(), SessionState::Waiting);
        assert!(logs.count_containing("could not look for a permission prompt") > before);
    }
}
