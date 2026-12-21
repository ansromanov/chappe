//! Whether a run is headless: a short-lived run that never leaves (#271).

use crate::Env;

impl Env {
    /// Whether this is a headless run that never leaves (#271): `CHAPPE_EPHEMERAL` decides when
    /// set (`1`/`true`/`yes` or `0`/`false`/`no`); else `claude -p`
    /// (`CLAUDE_CODE_ENTRYPOINT=sdk-cli`), or a CI job (`CI`, `GITHUB_ACTIONS`, `GITLAB_CI`).
    /// Other SDK entrypoints (`sdk-ts`, `sdk-py`) can be interactive apps, so they are not
    /// guessed: such a launcher sets `CHAPPE_EPHEMERAL=1`.
    pub(crate) fn headless(&self) -> bool {
        let flag = |name: &str| {
            self.get(name)
                .map(|v| v.trim().to_ascii_lowercase())
                .map(|v| !matches!(v.as_str(), "0" | "false" | "no" | "off"))
        };
        if let Some(set) = flag("CHAPPE_EPHEMERAL") {
            return set;
        }
        self.get("CLAUDE_CODE_ENTRYPOINT")
            .is_some_and(|e| e == "sdk-cli")
            || ["CI", "GITHUB_ACTIONS", "GITLAB_CI"]
                .iter()
                .any(|name| flag(name) == Some(true))
    }
}

#[cfg(test)]
mod tests;
