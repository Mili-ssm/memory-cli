//! The commands that administer a store, as the Python module `memory_cli/commands/admin.py`: `mem history commit`
//! (`history_commit`), `mem history merge-file` (`history_merge_file`), `mem init` (`init`), `mem install-command` (`install_command`), `mem lifetimes` (`lifetimes`) and `mem projects list|add|remove` (`projects`), `mem projects link` (`projects_link`) `mem projects unlink` (`projects_unlink`) and `mem terms` (`terms`).

pub(crate) mod history_commit;
pub(crate) mod history_merge_file;
pub(crate) mod init;
pub(crate) mod install_command;
pub(crate) mod lifetimes;
pub(crate) mod projects;
pub(crate) mod projects_link;
pub(crate) mod projects_unlink;
pub(crate) mod terms;
