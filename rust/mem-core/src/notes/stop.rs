//! Why the notes could not be listed.

use super::topics::{TopicsError, TopicsFailure};

/// Why the notes could not be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Python prints `mem: cannot <command>: <message>` and exits 1.
    Message(String),
    /// A case this port does not reproduce: the caller runs the Python engine.
    Unsupported,
}

impl From<TopicsFailure> for Stop {
    fn from(failure: TopicsFailure) -> Self {
        failure.error.into()
    }
}

impl From<TopicsError> for Stop {
    fn from(error: TopicsError) -> Self {
        match error {
            TopicsError::Message(message) => Self::Message(message),
            TopicsError::Unsupported => Self::Unsupported,
        }
    }
}
