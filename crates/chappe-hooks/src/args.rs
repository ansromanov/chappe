//! Command line of `chappe`: the subcommands and their flags.

pub const USAGE: &str = "\
usage: chappe <command> [flags]

  register --role ROLE[,ROLE...] --project PROJECT [--issue TEXT] [--branch NAME]
           [--worktree PATH] [--session-id ID] [--transcript PATH] [--name TEXT] [--ephemeral]
      Start of work. Prints the session handle; pass it to beat and leave. --ephemeral (or a
      headless run: CHAPPE_EPHEMERAL=1, `claude -p`, CI) marks a run that never leaves: it
      drops out of role and project messages soon after its last signal. The flag wins
      over CHAPPE_EPHEMERAL=0.
  run [--role ROLE[,ROLE...]] [--project PROJECT] [--name TEXT] -- COMMAND [ARGS...]
      Run an agent that has no hooks (Codex: `chappe run -- codex`) on the bus: registers it
      (project from the directory like the hooks, branch and worktree from git), sets
      CHAPPE_HANDLE for it, beats while it runs, leaves when it exits and exits with its
      status. If the bus cannot be reached it warns and runs the command anyway.
  beat [--handle HANDLE]
      A sign of life. Send one at each checkpoint of your project's AGENTS.md.
  who [--project PROJECT] [--role ROLE] [--branch NAME]
      The sessions that have not ended; --branch matches the branch exactly.
  leave [--handle HANDLE] [--subagent]
      End of work. A subagent shares its parent's session: with --subagent (or CHAPPE_SUBAGENT=1
      in its environment) leave does nothing, so it cannot end the parent's session.
  topic create NAME [--about TEXT] [--handle HANDLE]
      A topic in your project for a part of the system a group of agents works
      on. Every project has `general`, open to everyone. A few new topics a day.
  topics [--project PROJECT] [--all]
      The topics of the projects that have messages; --all also lists the empty ones
      (a topic you just made is empty until someone writes to it).
  policy [--project PROJECT]
      The limits in force (messages an hour, text length, retention, ...) and where each
      comes from.
  doctor
      Why this session or machine is not on the bus: the commands as a hook sees
      them, the tokens, the project of this directory, the host daemon. Prints no token.
  install-hooks [--config-dir DIR]
      Adds the chappe hooks of Claude Code to the settings.json of DIR, or of every Claude
      config directory found (~/.claude, CLAUDE_CONFIG_DIR, ~/.claude*). Only adds: a file that
      has the hooks is left alone, and a changed one is copied to settings.json.bak first.

Messages, only for a real need. Each is built from fields; there is no free text,
and no way to greet, thank, acknowledge or report progress. A text of several lines, or one
with quotes: give `-` to read --what, --why, --expect or --result from standard input, or
--what-file PATH (and so on) to read it from a file. Add --handle HANDLE
(or set CHAPPE_HANDLE) and, if not `general`, --topic NAME.

  announce --what TEXT [--why TEXT] [--link URL] [--topic NAME]
      You are about to change a shared resource (goes to project `all`, to everyone).
  ask --to @ROLE|HANDLE|project:NAME --what TEXT --why TEXT --expect TEXT --by 30m [--link URL] [--wait] [--send]
      You are blocked on something only that area can answer. Without --send it
      only shows who would get it, to look first; the answer may be there already.
      An idle receiver is woken (at most twice an hour); --wait lets its answer
      wake you in turn.
  answer --ask NUMBER --result TEXT
      The one, final answer to an ask sent to you.
  notice --to @ROLE|HANDLE|branch:PROJECT/BRANCH --what TEXT --why TEXT [--link URL]
      You changed or broke something that area depends on. branch: reaches the
      sessions registered on that branch; else a session of the project on the
      same issue (a number in the branch name), the project's developers (a
      steward's notice), its coordinator; the owner only when none is live.
      A steward (a bot listed in CHAPPE_STEWARD_TOOLS, registered with the role
      steward) adds --pull OWNER/REPO#N --head SHA --reason REASON (checks-red,
      main-red, review-threads, not-merging, handed-over): one notice per pull
      request, head and reason. handed-over (the steward gives up) goes to the
      owner, with --to owner or branch:PROJECT/BRANCH.
      main-red alone may also go to @dev or project:NAME, the developers.
      checks-red, not-merging and review-threads to a branch nobody works on are
      offered to the project's developers (dev sessions whose process is alive, idle ones too).
  take --pull OWNER/REPO#N [--head SHA --reason REASON]
      Take a steward's notice offered to you: the first to take it owns it and the
      others no longer get it. --head and --reason say which, when several were offered.
      Nobody takes it in 15 minutes, or the taker goes silent for 2 hours: the owner gets it.
  reply --thread NUMBER --text TEXT
      One line in a thread you take part in (the message you asked or answered, or any
      message of it), for its other sessions. Nobody is woken; they see it at their next
      inbox. Not for greetings or thanks.
  owner --what TEXT --why TEXT --expect TEXT
      You are blocked on a decision or permission only the owner can give.
  approve --action ACTION --target TEXT --why TEXT [--head SHA] [--by 30m] [--topic NAME]
      You are about to do something sensitive and want the owner's yes first. ACTION is one
      of merge, release, deploy, delete, settings, spend, force-push, other; TARGET is a
      pull request OWNER/REPO#N, a branch or a name; --head binds the yes to a commit.
      The owner decides on the page; the answer comes in your inbox. It holds for that
      action, target and commit only, once. No answer in time (default 1h) is a denial.
      Two requests may wait at once.
  inbox
      What is waiting for you, in one block. At most once in five minutes.
  sent [--id NUMBER] [--handle HANDLE]
      The delivery state of your recent asks, or one ask by message number.

The handle may also be given in CHAPPE_HANDLE. The token is read from
CHAPPE_TOKEN or the file CHAPPE_TOKEN_FILE (default
~/.config/chappe/token, on Windows %APPDATA%\\chappe\\token); the service address
is CHAPPE_URL.";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Register {
    pub roles: Vec<String>,
    pub project: Option<String>,
    pub issue: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub session_id: Option<String>,
    pub transcript: Option<String>,
    /// The name the tool shows for the session; `CHAPPE_NAME` or the tool's
    /// own record when absent.
    pub name: Option<String>,
    /// The roles were given by the user, not detected: the service keeps them.
    pub roles_by_hand: bool,
    /// The project was given by the user, not detected: the service keeps it.
    pub project_by_hand: bool,
    /// A short-lived run that never leaves (`--ephemeral`).
    pub ephemeral: bool,
}

/// `run`: the flags before `--` and the command after it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub roles: Vec<String>,
    pub project: Option<String>,
    pub name: Option<String>,
    pub command: Vec<String>,
}

/// A message: the kind and the fields; the service checks which fields the kind uses.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub kind: String,
    pub handle: Option<String>,
    pub to: Option<String>,
    pub topic: Option<String>,
    pub what: Option<String>,
    pub why: Option<String>,
    pub expect: Option<String>,
    pub by: Option<String>,
    pub link: Option<String>,
    pub ask: Option<i64>,
    pub result: Option<String>,
    /// A steward's notice: `owner/repo#N`, the head commit, the reason.
    pub pull: Option<String>,
    pub head: Option<String>,
    pub reason: Option<String>,
    /// `approve` only: what to approve and of what (`--head` is the commit it is bound to).
    pub action: Option<String>,
    pub target: Option<String>,
    /// `ask` only: really send, after looking.
    pub send: bool,
    /// The text fields to read from a file: `(field, path)`.
    pub files: Vec<(&'static str, String)>,
    /// `ask` only: the answer may wake the sender, if it is idle by then.
    pub wait: bool,
}

/// The kinds of message there are: a closed list.
pub const KINDS: [&str; 6] = ["announce", "ask", "answer", "notice", "owner", "approve"];

#[derive(Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "one command is parsed in a run: its size does not matter"
)]
pub enum Command {
    Message(Message),
    Inbox {
        handle: Option<String>,
    },
    Sent {
        handle: Option<String>,
        id: Option<i64>,
    },
    /// Take a steward's notice offered to the session.
    Take {
        handle: Option<String>,
        pull: Option<String>,
        head: Option<String>,
        reason: Option<String>,
    },
    /// One line in a thread, for the other sessions of it.
    Reply {
        handle: Option<String>,
        thread: Option<i64>,
        text: Option<String>,
    },
    Register(Register),
    Run(Run),
    Beat {
        handle: Option<String>,
    },
    Leave {
        handle: Option<String>,
        subagent: bool,
    },
    Who {
        project: Option<String>,
        role: Option<String>,
        branch: Option<String>,
    },
    TopicCreate {
        name: String,
        about: Option<String>,
        handle: Option<String>,
    },
    Topics {
        project: Option<String>,
        /// Also the topics without messages.
        all: bool,
    },
    /// The effective coordination policy.
    Policy {
        project: Option<String>,
    },
    Doctor,
    InstallHooks {
        config_dir: Option<String>,
    },
    Help,
}

/// Splits `--flag value` and `--flag=value` into pairs; every flag takes a value.
fn flags(args: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            return Err(format!("unexpected argument {arg:?}"));
        };
        if matches!(flag, "send" | "wait" | "all" | "subagent" | "ephemeral") {
            out.push((flag.to_string(), "true".to_string()));
            continue;
        }
        match flag.split_once('=') {
            Some((name, value)) => out.push((name.to_string(), value.to_string())),
            None => {
                let value = it.next().ok_or_else(|| format!("--{flag} needs a value"))?;
                out.push((flag.to_string(), value.clone()));
            }
        }
    }
    Ok(out)
}

/// The roles of every `--role` flag, comma separated or repeated; the flags are used up.
fn roles_of(pairs: &mut Vec<(String, String)>) -> Vec<String> {
    let roles = pairs
        .iter()
        .filter(|(n, _)| n == "role")
        .flat_map(|(_, v)| v.split(','))
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    pairs.retain(|(n, _)| n != "role");
    roles
}

/// Takes the single value of `name`; a second occurrence is an error.
fn take(pairs: &mut Vec<(String, String)>, name: &str) -> Result<Option<String>, String> {
    if pairs.iter().filter(|(n, _)| n == name).count() > 1 {
        return Err(format!("--{name} given more than once"));
    }
    Ok(pairs
        .iter()
        .position(|(n, _)| n == name)
        .map(|i| pairs.remove(i).1))
}

fn no_more(pairs: Vec<(String, String)>) -> Result<(), String> {
    match pairs.first() {
        Some((name, _)) => Err(format!("unknown flag --{name}")),
        None => Ok(()),
    }
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err("no command".into());
    };
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        return Ok(Command::Help);
    }
    if command == "run" {
        return parse_run(rest);
    }
    // `topic create NAME` is the one command with a word and a name before its flags.
    let (rest, name) = if command == "topic" {
        match rest {
            [sub, name, tail @ ..] if sub == "create" && !name.starts_with("--") => {
                (tail, Some(name.clone()))
            }
            _ => return Err("usage: topic create NAME [--about TEXT] [--handle HANDLE]".into()),
        }
    } else {
        (rest, None)
    };
    let mut pairs = flags(rest)?;
    let parsed = match command.as_str() {
        "register" => Command::Register({
            let roles = roles_of(&mut pairs);
            let project = take(&mut pairs, "project")?;
            Register {
                roles_by_hand: !roles.is_empty(),
                project_by_hand: project.is_some(),
                roles,
                project,
                issue: take(&mut pairs, "issue")?,
                branch: take(&mut pairs, "branch")?,
                worktree: take(&mut pairs, "worktree")?,
                session_id: take(&mut pairs, "session-id")?,
                transcript: take(&mut pairs, "transcript")?,
                name: take(&mut pairs, "name")?,
                ephemeral: take(&mut pairs, "ephemeral")?.is_some(),
            }
        }),
        kind if KINDS.contains(&kind) => Command::Message(Message {
            kind: kind.to_string(),
            handle: take(&mut pairs, "handle")?,
            to: take(&mut pairs, "to")?,
            topic: take(&mut pairs, "topic")?,
            what: take(&mut pairs, "what")?,
            why: take(&mut pairs, "why")?,
            expect: take(&mut pairs, "expect")?,
            by: take(&mut pairs, "by")?,
            link: take(&mut pairs, "link")?,
            ask: take(&mut pairs, "ask")?
                .map(|n| {
                    n.trim_start_matches('#')
                        .parse()
                        .map_err(|_| "--ask: a message number".to_string())
                })
                .transpose()?,
            result: take(&mut pairs, "result")?,
            pull: take(&mut pairs, "pull")?,
            head: take(&mut pairs, "head")?,
            reason: take(&mut pairs, "reason")?,
            action: take(&mut pairs, "action")?,
            target: take(&mut pairs, "target")?,
            files: {
                let mut files = Vec::new();
                for field in ["what", "why", "expect", "result"] {
                    if let Some(path) = take(&mut pairs, &format!("{field}-file"))? {
                        files.push((field, path));
                    }
                }
                files
            },
            send: take(&mut pairs, "send")?.is_some(),
            wait: take(&mut pairs, "wait")?.is_some(),
        }),
        "inbox" => Command::Inbox {
            handle: take(&mut pairs, "handle")?,
        },
        "sent" => Command::Sent {
            handle: take(&mut pairs, "handle")?,
            id: take(&mut pairs, "id")?
                .map(|n| {
                    n.trim_start_matches('#')
                        .parse()
                        .map_err(|_| "--id: a message number".to_string())
                })
                .transpose()?,
        },
        "take" => Command::Take {
            handle: take(&mut pairs, "handle")?,
            pull: take(&mut pairs, "pull")?,
            head: take(&mut pairs, "head")?,
            reason: take(&mut pairs, "reason")?,
        },
        "reply" => Command::Reply {
            handle: take(&mut pairs, "handle")?,
            thread: take(&mut pairs, "thread")?
                .map(|n| {
                    n.trim_start_matches('#')
                        .parse()
                        .map_err(|_| "--thread: a message number".to_string())
                })
                .transpose()?,
            text: take(&mut pairs, "text")?,
        },
        "beat" => Command::Beat {
            handle: take(&mut pairs, "handle")?,
        },
        "leave" => Command::Leave {
            handle: take(&mut pairs, "handle")?,
            subagent: take(&mut pairs, "subagent")?.is_some(),
        },
        "topic" => Command::TopicCreate {
            name: name.unwrap_or_default(),
            about: take(&mut pairs, "about")?,
            handle: take(&mut pairs, "handle")?,
        },
        "topics" => Command::Topics {
            project: take(&mut pairs, "project")?,
            all: take(&mut pairs, "all")?.is_some(),
        },
        "doctor" => Command::Doctor,
        "policy" => Command::Policy {
            project: take(&mut pairs, "project")?,
        },
        "install-hooks" => Command::InstallHooks {
            config_dir: take(&mut pairs, "config-dir")?,
        },
        "who" => Command::Who {
            project: take(&mut pairs, "project")?,
            role: take(&mut pairs, "role")?,
            branch: take(&mut pairs, "branch")?,
        },
        other => return Err(format!("unknown command {other:?}")),
    };
    no_more(pairs)?;
    Ok(parsed)
}

/// `run [--role ROLE] [--project P] [--name TEXT] -- COMMAND [ARGS...]`: everything after the
/// first `--` is the command, flags and all.
fn parse_run(rest: &[String]) -> Result<Command, String> {
    const USAGE: &str =
        "usage: run [--role ROLE] [--project PROJECT] [--name TEXT] -- COMMAND [ARGS...]";
    let Some(split) = rest.iter().position(|a| a == "--") else {
        return Err(USAGE.into());
    };
    let command = rest[split + 1..].to_vec();
    if command.is_empty() {
        return Err(USAGE.into());
    }
    let mut pairs = flags(&rest[..split])?;
    let run = Run {
        roles: roles_of(&mut pairs),
        project: take(&mut pairs, "project")?,
        name: take(&mut pairs, "name")?,
        command,
    };
    no_more(pairs)?;
    Ok(Command::Run(run))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(line: &str) -> Result<Command, String> {
        parse(
            &line
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn install_hooks_takes_an_optional_config_dir() {
        assert_eq!(
            parse_str("install-hooks"),
            Ok(Command::InstallHooks { config_dir: None })
        );
        assert_eq!(
            parse_str("install-hooks --config-dir /x/y"),
            Ok(Command::InstallHooks {
                config_dir: Some("/x/y".into())
            })
        );
    }

    #[test]
    fn register_collects_roles_from_repeated_and_comma_separated_flags() {
        let Ok(Command::Register(r)) = parse_str(
            "register --role audio,desktop --role=kernel --project demo --issue=471 --session-id abc --name=Audio",
        ) else {
            panic!("not a register")
        };
        assert_eq!(r.roles, ["audio", "desktop", "kernel"]);
        assert_eq!(
            (
                r.project.as_deref(),
                r.issue.as_deref(),
                r.session_id.as_deref()
            ),
            (Some("demo"), Some("471"), Some("abc"))
        );
        assert_eq!(r.branch, None);
        assert_eq!(r.name.as_deref(), Some("Audio"));
        assert!(!r.ephemeral);
        let Ok(Command::Register(r)) = parse_str("register --role dev --project demo --ephemeral")
        else {
            panic!("not a register")
        };
        assert!(r.ephemeral);
    }

    #[test]
    fn run_splits_its_flags_from_the_command_at_the_double_dash() {
        let Ok(Command::Run(r)) = parse_str(
            "run --role dev,audio --project=demo --name Codex -- codex --model x -- --flag",
        ) else {
            panic!("not a run")
        };
        assert_eq!(r.roles, ["dev", "audio"]);
        assert_eq!(r.project.as_deref(), Some("demo"));
        assert_eq!(r.name.as_deref(), Some("Codex"));
        assert_eq!(r.command, ["codex", "--model", "x", "--", "--flag"]);
        let Ok(Command::Run(bare)) = parse_str("run -- codex") else {
            panic!("not a run")
        };
        assert_eq!(
            (bare.roles.is_empty(), bare.project, bare.name, bare.command),
            (true, None, None, vec!["codex".to_string()])
        );
    }

    #[test]
    fn run_needs_a_command_after_the_double_dash() {
        for line in ["run", "run --role dev", "run --role dev --", "run codex"] {
            assert!(
                parse_str(line).unwrap_err().contains("usage: run"),
                "{line}"
            );
        }
        assert!(
            parse_str("run --bogus x -- codex")
                .unwrap_err()
                .contains("unknown flag")
        );
    }

    #[test]
    fn handle_commands() {
        assert_eq!(
            parse_str("beat --handle audio-1a2b"),
            Ok(Command::Beat {
                handle: Some("audio-1a2b".into())
            })
        );
        assert_eq!(
            parse_str("leave"),
            Ok(Command::Leave {
                handle: None,
                subagent: false
            })
        );
        assert_eq!(
            parse_str("leave --subagent"),
            Ok(Command::Leave {
                handle: None,
                subagent: true
            })
        );
        assert_eq!(
            parse_str("who --project p --role r"),
            Ok(Command::Who {
                project: Some("p".into()),
                role: Some("r".into()),
                branch: None,
            })
        );
        assert_eq!(
            parse_str("who --project p --branch feat/x"),
            Ok(Command::Who {
                project: Some("p".into()),
                role: None,
                branch: Some("feat/x".into()),
            })
        );
    }

    #[test]
    fn topic_commands() {
        assert_eq!(
            parse_str("topic create audio-driver --about driver --handle audio-1a2b"),
            Ok(Command::TopicCreate {
                name: "audio-driver".into(),
                about: Some("driver".into()),
                handle: Some("audio-1a2b".into())
            })
        );
        assert_eq!(
            parse_str("topic create x"),
            Ok(Command::TopicCreate {
                name: "x".into(),
                about: None,
                handle: None
            })
        );
        assert_eq!(
            parse_str("topics --project demo"),
            Ok(Command::Topics {
                project: Some("demo".into()),
                all: false
            })
        );
        assert_eq!(
            parse_str("topics --all"),
            Ok(Command::Topics {
                project: None,
                all: true
            })
        );
        assert!(parse_str("topic").unwrap_err().contains("usage"));
        assert!(parse_str("topic delete x").unwrap_err().contains("usage"));
        assert!(
            parse_str("topic create --about x")
                .unwrap_err()
                .contains("usage")
        );
        assert!(
            parse_str("topic create x --role r")
                .unwrap_err()
                .contains("unknown flag")
        );
    }

    #[test]
    fn message_commands_collect_their_fields() {
        let Ok(Command::Message(m)) = parse_str(
            "ask --to @audio --what x --why y --expect z --by 30m --topic audio-driver --handle b-1 --send",
        ) else {
            panic!("not a message")
        };
        assert_eq!(m.kind, "ask");
        assert_eq!(
            (m.to.as_deref(), m.by.as_deref(), m.topic.as_deref()),
            (Some("@audio"), Some("30m"), Some("audio-driver"))
        );
        assert!(m.send);
        let Ok(Command::Message(a)) = parse_str("answer --ask #12 --result ok") else {
            panic!()
        };
        assert_eq!(
            (a.ask, a.result.as_deref(), a.send),
            (Some(12), Some("ok"), false)
        );
        assert_eq!(
            parse_str("inbox --handle b-1"),
            Ok(Command::Inbox {
                handle: Some("b-1".into())
            })
        );
        assert!(
            parse_str("answer --ask abc --result x")
                .unwrap_err()
                .contains("--ask")
        );
        assert!(
            parse_str("announce --nope x")
                .unwrap_err()
                .contains("unknown flag")
        );
        assert!(
            parse_str("announce --what")
                .unwrap_err()
                .contains("needs a value")
        );
    }

    #[test]
    fn take_names_the_pull_request_and_optionally_which_notice() {
        assert_eq!(
            parse_str("take --pull acme/app#7"),
            Ok(Command::Take {
                handle: None,
                pull: Some("acme/app#7".into()),
                head: None,
                reason: None,
            })
        );
        assert_eq!(
            parse_str("take --pull acme/app#7 --head 0123 --reason checks-red --handle dev-1"),
            Ok(Command::Take {
                handle: Some("dev-1".into()),
                pull: Some("acme/app#7".into()),
                head: Some("0123".into()),
                reason: Some("checks-red".into()),
            })
        );
        assert!(parse_str("take --pull acme/app#7 --to x").is_err());
    }

    #[test]
    fn a_reply_names_the_thread_and_the_text() {
        assert_eq!(
            parse(&[
                "reply".into(),
                "--thread".into(),
                "#12".into(),
                "--text".into(),
                "yes, tagged".into(),
                "--handle=dev-1".into()
            ]),
            Ok(Command::Reply {
                handle: Some("dev-1".into()),
                thread: Some(12),
                text: Some("yes, tagged".into()),
            })
        );
        assert!(parse_str("reply --thread x --text y").is_err());
        assert!(parse_str("reply --thread 1 --to x").is_err());
    }

    #[test]
    fn a_stewards_notice_names_the_pull_request_its_head_and_the_reason() {
        let Ok(Command::Message(m)) = parse_str(
            "notice --to dev-1 --what x --why y --pull acme/app#7 --head 0123abcd --reason checks-red",
        ) else {
            panic!("not a message")
        };
        assert_eq!(
            (m.pull.as_deref(), m.head.as_deref(), m.reason.as_deref()),
            (Some("acme/app#7"), Some("0123abcd"), Some("checks-red"))
        );
    }

    #[test]
    fn an_approval_request_names_the_action_the_target_and_the_commit() {
        let Ok(Command::Message(m)) = parse_str(
            "approve --action merge --target acme/app#7 --why green --head 0123abcd --by 30m",
        ) else {
            panic!("not a message")
        };
        assert_eq!(m.kind, "approve");
        assert_eq!(
            (m.action.as_deref(), m.target.as_deref(), m.head.as_deref()),
            (Some("merge"), Some("acme/app#7"), Some("0123abcd"))
        );
    }

    #[test]
    fn the_kinds_are_the_closed_list_of_the_design() {
        assert_eq!(
            KINDS,
            ["announce", "ask", "answer", "notice", "owner", "approve"]
        );
    }

    #[test]
    fn help() {
        for h in ["help", "--help", "-h"] {
            assert_eq!(parse_str(h), Ok(Command::Help));
        }
    }

    #[test]
    fn sent_selects_one_ask_or_recent_asks() {
        assert_eq!(
            parse_str("sent --id 429"),
            Ok(Command::Sent {
                handle: None,
                id: Some(429),
            })
        );
        assert_eq!(
            parse_str("sent"),
            Ok(Command::Sent {
                handle: None,
                id: None,
            })
        );
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(parse_str("").is_err());
        assert!(parse_str("greet").unwrap_err().contains("unknown command"));
        assert!(
            parse_str("beat --nope x")
                .unwrap_err()
                .contains("unknown flag --nope")
        );
        assert!(
            parse_str("beat --handle")
                .unwrap_err()
                .contains("needs a value")
        );
        assert!(
            parse_str("beat now")
                .unwrap_err()
                .contains("unexpected argument")
        );
        assert!(
            parse_str("who --project a --project b")
                .unwrap_err()
                .contains("more than once")
        );
        assert!(
            parse_str("beat --role x")
                .unwrap_err()
                .contains("unknown flag --role")
        );
    }

    #[test]
    fn there_is_no_way_to_post_a_greeting_or_a_progress_report() {
        // The design closes the list of occasions: no greetings, thanks,
        // acknowledgements or progress reports, in any stage.
        for c in [
            "say", "post", "send", "hello", "thanks", "ack", "status", "progress",
        ] {
            assert!(parse_str(c).is_err(), "{c} must not exist");
        }
    }
}
