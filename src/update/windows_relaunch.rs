use std::fs::{File, OpenOptions, rename};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use base64::Engine as _;

const HELPER: &str = include_str!("windows_relaunch.ps1");

pub(super) fn install_and_schedule(root: &Path, version: &str) -> io::Result<()> {
    let home = crate::mods::app_dir();
    std::fs::create_dir_all(&home)?;
    let mut log = OpenOptions::new().create(true).write(true).truncate(true).open(home.join("update-relaunch.log"))?;
    let mut helper = update_helper(root, version, &log)?;
    let old = super::beside(root, ".old");
    let staged = super::beside(root, ".new");

    if let Err(error) = super::swap(root) {
        let _ = writeln!(log, "Swap failed: {error}");
        return Err(error);
    }
    let _ = writeln!(log, "Swap complete: {} -> {}; {} -> {}", root.display(), old.display(), staged.display(), root.display());

    match helper.spawn() {
        Ok(_) => {
            super::finish_swap(root, false);
            Ok(())
        }
        Err(error) => {
            let _ = writeln!(log, "Could not start the relaunch helper: {error}");
            // The old App is still running. Keep the staged receipt valid so
            // the user can retry after fixing the launch error.
            let restored = rename(root, &staged).and_then(|()| {
                if let Err(rollback) = rename(&old, root) {
                    if let Err(put_back) = rename(&staged, root) {
                        let _ = writeln!(log, "Could not put the updated files back: {put_back}");
                    }
                    return Err(rollback);
                }
                Ok(())
            });
            if let Err(rollback) = restored {
                let _ = writeln!(log, "Could not restore the previous installation: {rollback}");
                return Err(io::Error::other(format!("could not start the relaunch helper ({error}) or restore the previous installation ({rollback})")));
            }
            let _ = writeln!(log, "Restored the previous installation");
            Err(io::Error::other(format!("could not start the relaunch helper: {error}")))
        }
    }
}

fn update_helper(root: &Path, version: &str, log: &File) -> io::Result<Command> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(
        HELPER.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
    );
    let mut command = powershell();
    command
        .args(["-EncodedCommand", &encoded])
        .env("HERDR_UPDATE_OLD_PID", std::process::id().to_string())
        .env("HERDR_UPDATE_ROOT", root)
        .env("HERDR_APP_UPDATE_EXPECTED", version)
        .env("HERDR_UPDATE_PREVIOUS_VERSION", super::VERSION)
        .env_remove("HERDR_UPDATE_TEST_FAILURES")
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    // Exercise the real Start-Process error path against an isolated dev feed.
    #[cfg(debug_assertions)]
    if std::env::var_os("HERDR_RELEASES_URL").is_some()
        && let Ok(failures) = std::env::var("HERDR_UPDATE_TEST_FAILURES")
    {
        command.env("HERDR_UPDATE_TEST_FAILURES", failures);
    }
    Ok(command)
}

pub(super) fn restart() -> bool {
    let Some(exe) = super::relaunch_exe(super::root(), None) else { return false };
    let exe = exe.to_string_lossy().replace('\'', "''");
    let script = format!("Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Process '{exe}'", std::process::id());
    let spawned = powershell()
        .args(["-Command", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!("update: cannot reopen the app: {error}");
            false
        }
    }
}

fn powershell() -> Command {
    let program = std::env::var_os("SystemRoot").map_or_else(
        || "powershell.exe".into(),
        |root| Path::new(&root).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    );
    let mut command = crate::spawn::command(program);
    command.args(["-NoProfile", "-NonInteractive"]).stdin(Stdio::null());
    command
}
