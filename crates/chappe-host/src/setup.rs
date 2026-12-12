//! The daemon's report of its own machine's setup, sent once a minute with the `running`
//! report (ADR 0005 of the service): its version and system, the tools it serves and whether
//! it finds their commands, and a few checks of the kind `chappe doctor` makes, each from a
//! closed list of names. It never holds a token or the contents of a file, and no path: the
//! texts are fixed sentences.
//!
//! What it looks at goes through [`Probe`], so the checks are tested with a fake.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// What the checks may look at on the machine.
pub trait Probe {
    /// Whether `program` runs: a path to an executable file, or a name found on the `PATH`
    /// of the daemon.
    fn find_program(&self, program: &str) -> bool;
    /// The text of a file, when it can be read.
    fn read(&self, path: &Path) -> Option<String>;
    fn exists(&self, path: &Path) -> bool;
    /// The permission bits of a file; `None` where there are none (Windows) or it cannot be read.
    fn mode(&self, path: &Path) -> Option<u32>;
}

/// The facts of the daemon's own settings the report needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// The tools the daemon serves, each with the command it runs.
    pub tools: Vec<(String, String)>,
    /// The file the host token was read from; `None` when it came from the environment.
    pub host_token_file: Option<PathBuf>,
    /// The directory of `chappe`'s settings (`~/.config/chappe`), where the agent tokens are.
    pub config_dir: Option<PathBuf>,
    /// The settings of Claude Code (`~/.claude/settings.json`).
    pub claude_settings: Option<PathBuf>,
}

fn check(name: &str, ok: Option<bool>, detail: &str) -> Value {
    json!({"name": name, "ok": ok, "detail": detail})
}

fn host_token_file(inputs: &Inputs, probe: &dyn Probe) -> Value {
    let Some(file) = &inputs.host_token_file else {
        return check(
            "host_token_file",
            None,
            "the token comes from the environment",
        );
    };
    match probe.mode(file) {
        Some(mode) if mode & 0o077 == 0 => check(
            "host_token_file",
            Some(true),
            &format!("mode {:o}", mode & 0o777),
        ),
        Some(mode) => check(
            "host_token_file",
            Some(false),
            &format!("readable by others (mode {:o}): make it 0600", mode & 0o777),
        ),
        None => check("host_token_file", None, "the mode cannot be told here"),
    }
}

fn hooks_on_path(probe: &dyn Probe) -> Value {
    if probe.find_program("chappe") {
        check(
            "hooks_on_path",
            Some(true),
            "chappe is on the PATH of the daemon",
        )
    } else {
        check(
            "hooks_on_path",
            Some(false),
            "chappe is not on the PATH of the daemon: hooks of sessions not started from a terminal fail the same way",
        )
    }
}

fn wait_hook(inputs: &Inputs, probe: &dyn Probe) -> Value {
    let text = inputs
        .claude_settings
        .as_deref()
        .and_then(|p| probe.read(p));
    match text {
        None => check("wait_hook", None, "no Claude Code settings"),
        Some(t) if t.contains("hook claude Wait") => check("wait_hook", Some(true), "configured"),
        Some(_) => check(
            "wait_hook",
            Some(false),
            "no chappe hook claude Wait in the Claude Code settings: idle sessions in a terminal are not woken",
        ),
    }
}

fn token_files(inputs: &Inputs, probe: &dyn Probe) -> Value {
    let Some(dir) = &inputs.config_dir else {
        return check("token_files", None, "no place to look");
    };
    let shared = probe.exists(&dir.join("token"));
    let per_tool: Vec<&str> = inputs
        .tools
        .iter()
        .map(|(t, _)| t.as_str())
        .filter(|t| probe.exists(&dir.join(format!("token.{t}"))))
        .collect();
    let mut found = Vec::new();
    if shared {
        found.push("a shared token".to_string());
    }
    if !per_tool.is_empty() {
        found.push(format!("tokens for {}", per_tool.join(", ")));
    }
    if found.is_empty() {
        check(
            "token_files",
            Some(false),
            "no agent token: sessions here cannot join",
        )
    } else {
        check("token_files", Some(true), &found.join("; "))
    }
}

/// The report, as the `host` field of the claim.
pub fn report(inputs: &Inputs, probe: &dyn Probe) -> Value {
    let mut tools = serde_json::Map::new();
    for (tool, program) in &inputs.tools {
        tools.insert(
            tool.clone(),
            json!({"binary_found": probe.find_program(program)}),
        );
    }
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "served_tools": inputs.tools.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        "tools": tools,
        "checks": [
            host_token_file(inputs, probe),
            hooks_on_path(probe),
            wait_hook(inputs, probe),
            token_files(inputs, probe),
        ],
    })
}

/// The machine itself.
pub struct RealProbe;

fn is_executable(path: &Path) -> bool {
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

impl Probe for RealProbe {
    fn find_program(&self, program: &str) -> bool {
        let path = Path::new(program);
        if path.components().count() > 1 {
            return is_executable(path);
        }
        let names: Vec<String> = if cfg!(windows) && path.extension().is_none() {
            [".exe", ".cmd", ".bat"]
                .iter()
                .map(|ext| format!("{program}{ext}"))
                .collect()
        } else {
            vec![program.to_string()]
        };
        std::env::var_os("PATH").is_some_and(|p| {
            std::env::split_paths(&p).any(|dir| names.iter().any(|n| is_executable(&dir.join(n))))
        })
    }

    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn mode(&self, path: &Path) -> Option<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path).ok().map(|m| m.permissions().mode())
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }
}

#[cfg(test)]
mod tests;
