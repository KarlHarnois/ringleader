#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPrompt {
    line: String,
}

impl PermissionPrompt {
    pub fn new(line: &str) -> Self {
        Self {
            line: line.to_string(),
        }
    }

    pub fn line(&self) -> &str {
        &self.line
    }
}
