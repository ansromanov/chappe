//! How the daemon finds the command of a tool.
//!
//! The command that wakes a session and the `binary_found` of the setup report go
//! through the same [`resolve`], so the report says "found" only for a command the
//! daemon can start.
//!
//! On Windows the standard library searches the `PATH` for `name.exe` only, while a
//! tool installed by npm is a `name.cmd` shim (with `name.ps1` and an extensionless
//! shell script next to it). The daemon therefore looks the name up itself, as
//! `cmd.exe` does: each directory of `PATH`, each extension of `PATHEXT` that a
//! process can be started from (`.com`, `.exe`, `.bat`, `.cmd`). The standard library
//! starts a resolved `.cmd` through `cmd.exe /c` with its arguments escaped for it.

use std::path::{Path, PathBuf};

/// What `PATHEXT` is when it is not set.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";
/// The extensions `CreateProcess` (with the standard library's batch handling) can start.
const RUNNABLE: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];

fn runnable_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    RUNNABLE.iter().any(|ext| lower.ends_with(ext))
}

/// The files `program` may be, in order: as written when it has a runnable extension,
/// else with each runnable extension of `PATHEXT` added.
fn windows_names(program: &str, pathext: Option<&str>) -> Vec<String> {
    if runnable_extension(program) {
        return vec![program.to_string()];
    }
    pathext
        .unwrap_or(DEFAULT_PATHEXT)
        .split(';')
        // Lower case, as the shims are named; Windows file names ignore case anyway.
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| RUNNABLE.contains(&ext.as_str()))
        .map(|ext| format!("{program}{ext}"))
        .collect()
}

/// The file a program name stands for, decided from the values of `PATH` and `PATHEXT`
/// and a test of whether a file is there (and runnable); no other look at the machine.
/// A name with a directory in it is not searched for. `windows` picks the rules of
/// Windows (`;`-separated `PATH`, extensions from `PATHEXT`) or of a POSIX shell.
pub fn resolve_command(
    program: &str,
    path_env: Option<&str>,
    pathext: Option<&str>,
    windows: bool,
    is_file: impl Fn(&str) -> bool,
) -> Option<String> {
    if !windows {
        if program.contains('/') {
            return is_file(program).then(|| program.to_string());
        }
        return path_env?
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| format!("{}/{program}", d.trim_end_matches('/')))
            .find(|c| is_file(c));
    }
    let names = windows_names(program, pathext);
    if program.contains(['/', '\\', ':']) {
        return names.into_iter().find(|c| is_file(c));
    }
    path_env?
        .split(';')
        .map(|d| d.trim().trim_matches('"'))
        .filter(|d| !d.is_empty())
        .flat_map(|dir| {
            let sep = if dir.ends_with(['\\', '/']) { "" } else { "\\" };
            names.iter().map(move |n| format!("{dir}{sep}{n}"))
        })
        .find(|c| is_file(c))
}

/// Whether a file is there and may be run.
pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The file `program` stands for on this machine, with the daemon's own `PATH` and `PATHEXT`.
pub fn resolve(program: &str) -> Option<PathBuf> {
    let var = |k| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
    resolve_command(
        program,
        var("PATH").as_deref(),
        var("PATHEXT").as_deref(),
        cfg!(windows),
        |p| is_executable(Path::new(p)),
    )
    .map(PathBuf::from)
}

#[cfg(test)]
mod tests;
