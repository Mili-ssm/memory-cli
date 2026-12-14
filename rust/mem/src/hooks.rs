//! The commands the hosts run at session events: `mem hook <event>`, `mem session-index`, `mem compact-log` and `mem signal`. As
//! `memory_cli/commands/hooks.py`, whose `cmd_session_index` sits beside the hook handlers; `session_index` stays
//! with them because `--hook` hands over to the hook machinery.

pub(crate) mod compact_log;
pub(crate) mod hook;
pub(crate) mod session_index;
pub(crate) mod signal;
