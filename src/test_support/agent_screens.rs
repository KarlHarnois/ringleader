pub struct AgentScreens;

impl AgentScreens {
    pub const CLAUDE_BASH_PERMISSION: &'static str =
        include_str!("../../tests/fixtures/screens/claude-bash-permission.txt");
    pub const CLAUDE_WRITE_PERMISSION: &'static str =
        include_str!("../../tests/fixtures/screens/claude-write-permission.txt");
    pub const CLAUDE_QUESTION: &'static str =
        include_str!("../../tests/fixtures/screens/claude-question.txt");
    pub const CLAUDE_TRUST: &'static str =
        include_str!("../../tests/fixtures/screens/claude-trust.txt");
    pub const CLAUDE_WAITING: &'static str =
        include_str!("../../tests/fixtures/screens/claude-waiting.txt");
}
