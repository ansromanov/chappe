//! Whether a run is headless: a short-lived run that never leaves (#271).

use crate::Env;

impl Env {
    /// Whether this is a headless run that never leaves (#271): `CHAPPE_EPHEMERAL` decides when
    /// set (`1`/`true`/`yes` or `0`/`false`/`no`); else a CI job (`CI`, `GITHUB_ACTIONS`,
    /// `GITLAB_CI`), or `claude -p` (`CLAUDE_CODE_ENTRYPOINT=sdk-cli`). A session served by
    /// `claude remote-control` has that entrypoint too and is told by the arguments of its own
    /// process (#329). Other SDK entrypoints (`sdk-ts`, `sdk-py`) can be interactive apps, so
    /// they are not guessed: such a launcher sets `CHAPPE_EPHEMERAL=1`.
    pub(crate) fn headless(&self) -> bool {
        self.headless_with(process_args)
    }

    fn headless_with(&self, args_of: impl Fn(u32) -> Option<Vec<String>>) -> bool {
        let flag = |name: &str| {
            self.get(name)
                .map(|v| v.trim().to_ascii_lowercase())
                .map(|v| !matches!(v.as_str(), "0" | "false" | "no" | "off"))
        };
        if let Some(set) = flag("CHAPPE_EPHEMERAL") {
            return set;
        }
        if ["CI", "GITHUB_ACTIONS", "GITLAB_CI"]
            .iter()
            .any(|name| flag(name) == Some(true))
        {
            return true;
        }
        if self.get("CLAUDE_CODE_ENTRYPOINT") != Some("sdk-cli") {
            return false;
        }
        // `CLAUDE_PID` is the Claude process that runs this hook: a nested run sets its own,
        // while the variables that name Remote Control are inherited.
        !self
            .get("CLAUDE_PID")
            .and_then(|pid| pid.parse().ok())
            .and_then(args_of)
            .is_some_and(|args| served_by_remote_control(&args))
    }
}

/// Whether these arguments are those of a long-lived session driven over the network:
/// `--sdk-url <url>` with the stream input format.
fn served_by_remote_control(args: &[String]) -> bool {
    let has = |name: &str, value: fn(&str) -> bool| {
        args.iter().enumerate().any(|(i, arg)| {
            let arg = arg.trim_matches('"');
            match arg.split_once('=') {
                Some((n, v)) => n == name && value(v.trim_matches('"')),
                None => arg == name && args.get(i + 1).is_some_and(|v| value(v.trim_matches('"'))),
            }
        })
    };
    has("--sdk-url", |v| v.contains("://")) && has("--input-format", |v| v == "stream-json")
}

/// The arguments of the process `pid`; `None` when they cannot be read.
#[cfg(target_os = "linux")]
pub(crate) fn process_args(pid: u32) -> Option<Vec<String>> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = line
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

/// The arguments of the process `pid`, split at spaces: macOS and Windows give one line.
#[cfg(not(target_os = "linux"))]
pub(crate) fn process_args(pid: u32) -> Option<Vec<String>> {
    #[cfg(windows)]
    let mut command = {
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine"
            ));
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = std::process::Command::new("ps");
        c.args(["-ww", "-o", "args=", "-p", &pid.to_string()]);
        c
    };
    let out = command.stderr(std::process::Stdio::null()).output().ok()?;
    let args: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    (out.status.success() && !args.is_empty()).then_some(args)
}

#[cfg(test)]
mod tests;
