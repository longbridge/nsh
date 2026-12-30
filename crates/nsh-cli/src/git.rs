//! Running Git.

use std::process::Command;

/// `git`, which finds the repository from the directory it runs in.
///
/// In a hook of a linked worktree or a submodule and in `git rebase --exec`,
/// `GIT_DIR` and the like name the repository the user works in, and they come
/// before the directory: fetching an nshm's clone there would replace the
/// user's branches. githooks(5) asks to clear them for another repository.
pub(crate) fn command() -> Command {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(name);
    }
    command
}
