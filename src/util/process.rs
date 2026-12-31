use std::os::unix::process::CommandExt;
use std::process::Command;

/// Configures a long-lived child monitor command on Linux so the kernel sends `SIGTERM`
/// automatically if `shellie` exits unexpectedly (`Ctrl+C`, `SIGABRT`, or `SIGKILL`).
pub fn set_parent_death_signal(cmd: &mut Command) {
    // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGTERM)` is async-signal-safe and mutates only
    // the spawned child process's death-signal attribute before `exec`.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}
