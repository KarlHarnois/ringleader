use crate::domain::TerminalText;

pub struct AgentDialog {
    footer: &'static str,
    selected_option: &'static str,
    top_border: char,
}

impl AgentDialog {
    const ALL: [AgentDialog; 1] = [Self::CLAUDE_CODE];
    const CLAUDE_CODE: AgentDialog = AgentDialog {
        footer: "Esc to cancel",
        selected_option: "❯ ",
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
        let dialog_top = above[..selected]
            .iter()
            .rposition(|line| self.is_top_border(line))
            .map_or(0, |border| border + 1);
        let asked = above[dialog_top..selected]
            .iter()
            .rfind(|line| line.contains(Self::QUESTION_MARK));
        Some(asked.unwrap_or(&above[selected]))
    }

    fn is_top_border(&self, line: &str) -> bool {
        line.chars().all(|character| character == self.top_border)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::AgentScreens;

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
            Some("❯ 1. Default")
        );
    }

    #[test]
    fn a_blank_screen_is_no_dialog() {
        assert_eq!(AgentDialog::question_on(""), None);
    }
}
