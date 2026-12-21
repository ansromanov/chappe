//! The `PATH` of the agent process that runs the doctor: a session started outside
//! a terminal has a short `PATH`, so `chappe` must be found there too (#269).

use super::*;

/// Reports whether `name` is found on the agent's `PATH`, and how to fix it when only
/// a hook finds it (`elsewhere`).
pub(super) fn check(
    report: &mut Report<'_>,
    name: &str,
    path: &str,
    found: Option<&Path>,
    elsewhere: Option<&Path>,
    windows: bool,
) {
    let label = format!("{name} (PATH of an agent)");
    if let Some(found) = found {
        report.line(Level::Ok, &label, &found.display().to_string());
        return;
    }
    let at = elsewhere.map_or(String::new(), |p| format!("; found at {}", p.display()));
    let fix = if windows {
        "Add its directory to your user PATH and start the agent again".to_string()
    } else if let Some(found) = elsewhere {
        format!(
            "Link it into a directory of that PATH, for example `ln -s {} /usr/local/bin/{name}` (the installer does this when it can)",
            found.display()
        )
    } else {
        format!(
            "Link it into a directory of that PATH (the installer does this when it can), for example `ln -s ~/.local/bin/{name} /usr/local/bin/{name}`"
        )
    };
    report.line(
        Level::Warn,
        &label,
        &format!("not found with PATH={path}{at}. {fix}"),
    );
}
