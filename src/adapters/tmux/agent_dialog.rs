use crate::domain::TerminalText;

pub struct AgentDialog {
    footer: &'static str,
    selected_option: &'static str,
    first_option: &'static str,
    top_border: char,
}

impl AgentDialog {
    const ALL: [AgentDialog; 1] = [Self::CLAUDE_CODE];
    const CLAUDE_CODE: AgentDialog = AgentDialog {
        footer: "Esc to cancel",
        selected_option: "❯ ",
        first_option: "1. ",
        top_border: '─',
    };
    const QUESTION_MARK: char = '?';

    pub fn question_on(screen: &str) -> Option<String> {
        let plain = TerminalText::new(screen).plain();
        let lines: Vec<&str> = plain
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        Self::ALL
            .iter()
            .find_map(|dialog| dialog.question(&lines))
            .map(str::to_string)
    }

    fn question<'a>(&self, lines: &[&'a str]) -> Option<&'a str> {
        let (last, above) = lines.split_last()?;
        if !last.contains(self.footer) {
            return None;
        }
        let selected = above
            .iter()
            .rposition(|line| line.starts_with(self.selected_option))?;
        let options_start = self.options_start(&above[..=selected]);
        let dialog_top = above[..options_start]
            .iter()
            .rposition(|line| self.is_top_border(line))
            .map_or(0, |border| border + 1);
        let asked = above[dialog_top..options_start]
            .iter()
            .rfind(|line| line.contains(Self::QUESTION_MARK));
        Some(asked.map_or_else(|| self.unmarked(above[selected]), |line| *line))
    }

    fn options_start(&self, through_selected: &[&str]) -> usize {
        let selected = through_selected.len() - 1;
        through_selected
            .iter()
            .rposition(|line| self.is_first_option(line))
            .unwrap_or(selected)
    }

    fn is_first_option(&self, line: &str) -> bool {
        self.unmarked(line).starts_with(self.first_option)
    }

    fn unmarked<'a>(&self, line: &'a str) -> &'a str {
        line.strip_prefix(self.selected_option).unwrap_or(line)
    }

    fn is_top_border(&self, line: &str) -> bool {
        line.chars().all(|character| character == self.top_border)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AgentScreens;

    impl AgentScreens {
        const CLAUDE_BASH_PERMISSION: &'static str =
            include_str!("../../../tests/fixtures/screens/claude-bash-permission.txt");
        const CLAUDE_WRITE_PERMISSION: &'static str =
            include_str!("../../../tests/fixtures/screens/claude-write-permission.txt");
        const CLAUDE_QUESTION: &'static str =
            include_str!("../../../tests/fixtures/screens/claude-question.txt");
        const CLAUDE_TRUST: &'static str =
            include_str!("../../../tests/fixtures/screens/claude-trust.txt");
        const CLAUDE_WAITING: &'static str =
            include_str!("../../../tests/fixtures/screens/claude-waiting.txt");
    }

    #[test]
    fn a_claude_bash_permission_prompt_shows_its_question() {
        assert_eq!(
            AgentDialog::question_on(AgentScreens::CLAUDE_BASH_PERMISSION).as_deref(),
            Some("Do you want to proceed?")
        );
    }

    #[test]
    fn a_claude_file_write_permission_prompt_shows_its_question() {
        assert_eq!(
            AgentDialog::question_on(AgentScreens::CLAUDE_WRITE_PERMISSION).as_deref(),
            Some("Do you want to create notes.md?")
        );
    }

    #[test]
    fn a_claude_question_to_the_user_is_a_prompt_because_an_enter_would_answer_it() {
        assert_eq!(
            AgentDialog::question_on(AgentScreens::CLAUDE_QUESTION).as_deref(),
            Some("Do you prefer tabs or spaces for indentation?")
        );
    }

    #[test]
    fn a_question_keeps_its_line_when_the_selection_moves_below_a_separator() {
        let moved = AgentScreens::CLAUDE_QUESTION
            .replace("❯ 1. Tabs", "  1. Tabs")
            .replace("  4. Chat about this", "❯ 4. Chat about this");

        assert_eq!(
            AgentDialog::question_on(&moved).as_deref(),
            Some("Do you prefer tabs or spaces for indentation?")
        );
    }

    #[test]
    fn an_option_that_asks_is_never_taken_for_the_question() {
        let moved = AgentScreens::CLAUDE_WRITE_PERMISSION
            .replace("❯ 1. Yes", "  1. Yes?")
            .replace("  3. No", "❯ 3. No");

        assert_eq!(
            AgentDialog::question_on(&moved).as_deref(),
            Some("Do you want to create notes.md?")
        );
    }

    #[test]
    fn the_claude_folder_trust_dialog_is_a_prompt_because_an_enter_would_exit_the_agent() {
        let line = AgentDialog::question_on(AgentScreens::CLAUDE_TRUST).unwrap();

        assert!(line.starts_with("Quick safety check: Is this a project you created"));
    }

    #[test]
    fn an_ordinary_claude_input_prompt_is_no_dialog() {
        assert_eq!(AgentDialog::question_on(AgentScreens::CLAUDE_WAITING), None);
    }

    #[test]
    fn a_dialog_without_a_question_shows_its_selected_option() {
        let screen = "────\n Pick a model\n ❯ 1. Default\n   2. Fast\n Esc to cancel\n";

        assert_eq!(
            AgentDialog::question_on(screen).as_deref(),
            Some("1. Default")
        );
    }

    #[test]
    fn a_blank_screen_is_no_dialog() {
        assert_eq!(AgentDialog::question_on(""), None);
    }
}
