//! The commands the hosts run at session events: `mem hook <event>` and `mem session-index`. As
//! `memory_cli/commands/hooks.py`, whose `cmd_session_index` sits beside the hook handlers; `session_index` stays
//! with them because `--hook` hands over to the hook machinery.

pub(crate) mod hook;
pub(crate) mod session_index;
