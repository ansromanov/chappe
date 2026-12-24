//! `chappe usage`, `stats`, `review` (the usage statistics of the service, read-only) and
//! `statusline` (keeps the limits Claude Code gives its status line for the host daemon).

use std::io::{Read as _, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

use crate::client::{Client, Reply};
use crate::{Env, handle_of, table};

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) command: String,
    pub(crate) path: String,
    pub(crate) json: bool,
}

const GROUPS: [&str; 8] = [
    "account", "tool", "machine", "project", "session", "subagent", "model", "day",
];

/// The flags of a command as the path to read; `handle` is what `--session me` means.
pub(crate) fn parse(args: &[String], handle: Option<&str>) -> Result<Request, String> {
    let command = args.first().map(String::as_str).unwrap_or_default();
    let allowed: &[&str] = match command {
        "usage" => &["by", "since", "project", "session"],
        "stats" => &["since", "project", "session"],
        "review" => &["since"],
        _ => return Err(format!("unknown command {command:?}")),
    };
    let mut values: [(&str, Option<String>); 4] = [
        ("by", (command == "usage").then(|| "session".into())),
        ("since", Some("7d".into())),
        ("project", None),
        ("session", None),
    ];
    let mut json = false;
    let mut rest = args.iter().skip(1);
    while let Some(flag) = rest.next() {
        if flag == "--json" {
            json = true;
            continue;
        }
        let slot = flag
            .strip_prefix("--")
            .filter(|f| allowed.contains(f))
            .and_then(|f| values.iter_mut().find(|v| v.0 == f))
            .ok_or_else(|| format!("{command} does not take {flag:?}"))?;
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let value = match (slot.0, value.as_str()) {
            ("session", "me") => handle
                .ok_or("--session me: this session has no handle; register first")?
                .to_string(),
            ("by", by) if !GROUPS.contains(&by) => {
                return Err(format!("--by: one of {}", GROUPS.join(", ")));
            }
            (_, v) => v.to_string(),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if value.is_empty() || !value.chars().all(plain) {
            return Err(format!("{flag}: letters, digits, dot, dash and underscore"));
        }
        slot.1 = Some(value);
    }
    let query: Vec<String> = values
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={v}")))
        .collect();
    Ok(Request {
        command: command.into(),
        path: format!("/v1/{command}?{}", query.join("&")),
        json,
    })
}

/// `950`, `1.5k`, `2.0M`, `1.2G`.
fn short(v: &Value) -> String {
    let n = v.as_i64().unwrap_or(0);
    match n {
        ..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}G", n as f64 / 1e9),
    }
}

/// A count the log of the tool may not tell.
fn known(v: &Value) -> String {
    match v.is_null() {
        true => "no data".into(),
        false => short(v),
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn money(cents: &Value, currency: &str) -> String {
    cents.as_i64().map_or_else(
        || "-".into(),
        |c| format!("{:.2} {currency}", c as f64 / 100.0),
    )
}

fn rows_table(key: &str, rows: &[Value], total: Option<&Value>, currency: &str) -> String {
    let mut cells = vec![
        [
            key,
            "INPUT",
            "CACHE-READ",
            "CACHE-WRITE",
            "OF-IT-1H",
            "OUTPUT",
            "SUBAGENTS",
            "ANSWERS",
            "DIRECT",
            "SUBAGENT-MSGS",
            "CHAPPE",
            "WEIGHTED",
            "LIST-USD",
            "SHARE",
        ]
        .map(String::from)
        .to_vec(),
    ];
    let total = total.map(|t| {
        let mut t = t.clone();
        t["key"] = json!("total");
        t
    });
    for r in rows.iter().chain(&total) {
        let assumed = if r["weight_assumed"] == true { "*" } else { "" };
        cells.push(vec![
            text(&r["key"]).to_string(),
            short(&r["input"]),
            short(&r["cache_read"]),
            short(&r["cache_write"]),
            short(&r["cache_write_1h"]),
            short(&r["output"]),
            short(&r["subagent_tokens"]),
            short(&r["calls"]),
            known(&r["direct"]),
            known(&r["direct_subagent"]),
            short(&r["bus"]),
            format!("{:.2}{assumed}", r["weighted"].as_f64().unwrap_or(0.0)),
            r["list_price"]
                .as_f64()
                .map_or_else(|| "-".into(), |p| format!("{p:.2}")),
            money(&r["share_cents"], currency),
        ]);
    }
    table(&cells)
}

fn usage_text(v: &Value) -> String {
    let currency = text(&v["currency"]);
    let key = text(&v["by"]).to_uppercase();
    let mut out = rows_table(&key, list(&v["rows"]), Some(&v["total"]), currency);
    for u in list(&v["unused"]) {
        let account = text(&u["account"]);
        let cents = money(&u["cents"], currency);
        out.push_str(&format!("paid, not used: {account} {cents}\n"));
    }
    for l in list(&v["limits"]) {
        out.push_str(&format!(
            "limit: {} {} {} {} %\n",
            text(&l["account"]),
            text(&l["tool"]),
            text(&l["window"]),
            l["used_percent"].as_f64().unwrap_or(0.0)
        ));
    }
    out
}

fn stats_text(v: &Value) -> String {
    let mut out = String::from("Answers by project (the worst rate first)\n");
    let mut cells = vec![
        ["PROJECT", "ASKS", "ANSWERED", "RATE", "LATE", "EXPIRED"]
            .map(String::from)
            .to_vec(),
    ];
    for p in list(&v["projects"]) {
        cells.push(vec![
            text(&p["project"]).into(),
            short(&p["asks"]),
            short(&p["answered"]),
            format!("{} %", p["answer_percent"]),
            short(&p["late"]),
            short(&p["expired"]),
        ]);
    }
    out.push_str(&table(&cells));
    out.push_str("\nUsage by session (the most expensive first)\n");
    out.push_str(&usage_text(&v["usage"]));
    out.push_str("\nUsage by day\n");
    let currency = text(&v["usage"]["currency"]);
    out.push_str(&rows_table("DAY", list(&v["days"]), None, currency));
    out.push_str("\nMessages through chappe\n");
    let mut cells = vec![["PROJECT", "KIND", "COUNT"].map(String::from).to_vec()];
    for m in list(&v["messages"]["messages"]) {
        let project = text(&m["project"]).into();
        cells.push(vec![project, text(&m["kind"]).into(), short(&m["count"])]);
    }
    out.push_str(&table(&cells));
    for r in list(&v["messages"]["rejections"]) {
        out.push_str(&format!("refused: {} {}\n", text(&r[0]), r[1]));
    }
    for w in list(&v["wakes"]) {
        out.push_str(&format!(
            "wakes: {} {} {}\n",
            text(&w["machine"]),
            text(&w["outcome"]),
            w["count"]
        ));
    }
    for h in list(&v["webhooks"]) {
        out.push_str(&format!(
            "webhooks: {} {} ok {} failed {}\n",
            text(&h["repo"]),
            text(&h["forge"]),
            h["ok"],
            h["failed"]
        ));
    }
    out
}

fn review_text(v: &Value) -> String {
    let findings = list(&v["findings"]);
    if findings.is_empty() {
        return "no findings\n".into();
    }
    findings
        .iter()
        .map(|f| {
            format!(
                "{}  {}: {} (limit: {})\n    {}\n",
                text(&f["rule"]),
                text(&f["subject"]),
                text(&f["value"]),
                text(&f["limit"]),
                text(&f["advice"])
            )
        })
        .collect()
}

/// The answer of the service as text; `None` when it is not what this client reads.
pub(crate) fn render(command: &str, body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v["version"].as_i64()?;
    Some(match command {
        "usage" => usage_text(&v),
        "stats" => stats_text(&v),
        _ => review_text(&v),
    })
}

/// The limits in the status line input of Claude Code
/// (<https://code.claude.com/docs/en/statusline>, `rate_limits`), and nothing else of it.
pub(crate) fn limits_of(input: &str, config_dir: &str, now: i64) -> Option<Value> {
    let v: Value = serde_json::from_str(input).ok()?;
    let mut found = Map::new();
    for window in ["five_hour", "seven_day"] {
        let w = &v["rate_limits"][window];
        if let (Some(used), Some(resets_at)) =
            (w["used_percentage"].as_f64(), w["resets_at"].as_i64())
        {
            let value = json!({"used_percentage": used, "resets_at": resets_at});
            found.insert(window.into(), value);
        }
    }
    if found.is_empty() {
        return None;
    }
    found.insert("config_dir".into(), json!(config_dir));
    found.insert("observed_at".into(), json!(now));
    Some(Value::Object(found))
}

/// Writes the limits where the host daemon reads them: one file per config directory.
fn keep_limits(env: &Env, input: &str) -> Option<String> {
    let home = env.home().map(PathBuf::from);
    let dir = env
        .get("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".claude")))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let found = limits_of(input, dir.to_str()?, now)?;
    let limits = env
        .get("XDG_STATE_HOME")
        .or_else(|| env.get("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/state")))?
        .join("chappe/limits");
    let name: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    std::fs::create_dir_all(&limits).ok()?;
    let part = limits.join(format!("{name}.part"));
    std::fs::write(&part, found.to_string()).ok()?;
    std::fs::rename(part, limits.join(format!("{name}.json"))).ok()?;
    let percent = |w: &str, label: &str| {
        found[w]["used_percentage"]
            .as_f64()
            .map(|p| format!("{label} {p:.0}%"))
    };
    let shown = [percent("five_hour", "5h"), percent("seven_day", "7d")];
    Some(shown.into_iter().flatten().collect::<Vec<_>>().join(" "))
}

/// Never fails: a status line that errs would hide the user's own.
fn statusline(args: &[String], env: &Env, out: &mut dyn Write) -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let shown = keep_limits(env, &input);
    let command = match args.iter().position(|a| a == "--") {
        Some(at) => &args[at + 1..],
        None => &[],
    };
    let Some((program, rest)) = command.split_first() else {
        let _ = writeln!(out, "{}", shown.unwrap_or_default());
        return 0;
    };
    // One argument with spaces is a shell line, as the settings of Claude Code give it.
    let mut run = if rest.is_empty() && program.contains(' ') {
        let mut sh = Command::new("sh");
        sh.args(["-c", program]);
        sh
    } else {
        let mut direct = Command::new(program);
        direct.args(rest);
        direct
    };
    let child = run.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
    if let Ok(mut child) = child {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        if let Ok(done) = child.wait_with_output() {
            let _ = out.write_all(&done.stdout);
        }
    }
    0
}

/// Runs `args` when it is a command of this module.
pub(crate) fn dispatch(
    args: &[String],
    env: &Env,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Option<i32> {
    match args.first().map(String::as_str)? {
        "statusline" => Some(statusline(args, env, out)),
        "usage" | "stats" | "review" => Some(run(args, env, out, err)),
        _ => None,
    }
}

fn run(args: &[String], env: &Env, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let handle = handle_of(None, env).ok();
    let request = match parse(args, handle.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            return 2;
        }
    };
    let client = match env
        .token()
        .and_then(|token| Ok(Client::new(&env.url()?, token)))
    {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            return 1;
        }
    };
    let problem = match client.get(&request.path) {
        Reply::Ok(body) if request.json => {
            let _ = writeln!(out, "{body}");
            return 0;
        }
        Reply::Ok(body) => match render(&request.command, &body) {
            Some(text) => {
                let _ = write!(out, "{text}");
                return 0;
            }
            None => "the service answered something this client does not read".into(),
        },
        Reply::Refused { status: 404, .. } => "the service is older than this command".into(),
        Reply::Refused { status, reason } => format!("refused ({status}): {reason}"),
        Reply::Down(why) => format!("the service cannot be reached: {why}"),
    };
    let _ = writeln!(err, "chappe: {problem}");
    1
}
