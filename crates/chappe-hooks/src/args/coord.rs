//! `lease`, `quiet` and `watch`: the commands that take words before their flags.

use super::{Command, flags, no_more, take};

/// `lease`: what to do, and with what.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Lease {
    /// `use`, `exclusive`, `release` or `list`.
    pub action: String,
    pub resource: Option<String>,
    pub held_for: Option<String>,
    pub wait: Option<String>,
    pub project: Option<String>,
    pub handle: Option<String>,
}

/// `quiet`: `host:NAME` asks; `ready` and `busy` answer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Quiet {
    pub word: String,
    pub id: Option<i64>,
    pub by: Option<String>,
    pub busy_for: Option<String>,
    pub why: Option<String>,
    pub handle: Option<String>,
}

/// The commands that take words before their flags.
pub(super) fn parse_coord(command: &str, rest: &[String]) -> Result<Command, String> {
    // For a lease `--wait` takes a time; for `ask` it is a switch.
    let rest: Vec<String> = rest
        .iter()
        .map(|a| match a.as_str() {
            "--wait" => "--wait-for".to_string(),
            a => a.replacen("--wait=", "--wait-for=", 1),
        })
        .collect();
    let split = rest
        .iter()
        .position(|a| a.starts_with("--"))
        .unwrap_or(rest.len());
    let (words, rest) = rest.split_at(split);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut pairs = flags(rest)?;
    let handle = take(&mut pairs, "handle")?;
    let number = |n: &str| {
        n.trim_start_matches('#')
            .parse::<i64>()
            .map_err(|_| "quiet: the number of the request".to_string())
    };
    let parsed = match (command, words.as_slice()) {
        ("lease", [action @ ("use" | "exclusive" | "release"), resource]) => {
            Command::Lease(Lease {
                action: action.to_string(),
                resource: Some(resource.to_string()),
                held_for: take(&mut pairs, "for")?,
                wait: take(&mut pairs, "wait-for")?,
                project: None,
                handle,
            })
        }
        ("lease", ["list"]) => Command::Lease(Lease {
            action: "list".into(),
            project: take(&mut pairs, "project")?,
            ..Lease::default()
        }),
        ("quiet", [word @ ("ready" | "busy"), id @ ..]) if id.len() < 2 => Command::Quiet(Quiet {
            word: word.to_string(),
            id: id.first().map(|n| number(n)).transpose()?,
            busy_for: take(&mut pairs, "for")?,
            handle,
            ..Quiet::default()
        }),
        ("quiet", [host]) if host.starts_with("host:") => Command::Quiet(Quiet {
            word: host.to_string(),
            by: take(&mut pairs, "by")?,
            why: take(&mut pairs, "why")?,
            handle,
            ..Quiet::default()
        }),
        ("watch", [pull]) => Command::Watch {
            pull: pull.to_string(),
            handle,
        },
        ("lease", _) => {
            return Err("usage: lease use|exclusive|release RESOURCE, or lease list".into());
        }
        ("quiet", _) => {
            return Err(
                "usage: quiet host:NAME --by 15m --why TEXT, or quiet ready|busy [NUMBER]".into(),
            );
        }
        _ => return Err("usage: watch OWNER/REPO#N".into()),
    };
    no_more(pairs)?;
    Ok(parsed)
}
