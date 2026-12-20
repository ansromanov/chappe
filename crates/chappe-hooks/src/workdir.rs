//! Where a session really works. A session often starts in a parent directory or on `main` and
//! then works in a git worktree of another branch, by `cd <worktree> && ...` or by editing the
//! files there; the `cwd` of the hook's payload need not follow it. These pure functions infer the
//! directory from the tool calls of the payload, and decide whether the place the bus knows is
//! out of date. The hook asks git and the file system at its edge.
//!
//! On Windows (a payload whose `cwd` starts with a drive) the shell is Git Bash: a path is
//! `C:\x`, `C:/x` or `/c/x`, and every form of one directory comes out as `C:/x`, which git and
//! the file system of Windows take as it is.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::{file_of, tool_calls};

/// The directory a session works in, and what says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Located {
    /// A tool call: a `cd` of a shell command, or the directory of a file it edited.
    Tool(String),
    /// Nothing but the `cwd` of the payload.
    Cwd(String),
}

/// What the hook remembers of a session between its runs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Memo {
    /// The payload's `cwd` the last time.
    pub(crate) cwd: Option<String>,
    /// The directory the session was last seen working in.
    pub(crate) dir: Option<String>,
    /// The worktree and branch last sent to the bus.
    pub(crate) worktree: Option<String>,
    pub(crate) branch: Option<String>,
    /// The project the session was registered in or last moved to; none in a memo of an
    /// older hook.
    #[serde(default)]
    pub(crate) project: Option<String>,
    /// The service refused the field `project` (it is older): it is not sent again.
    #[serde(default)]
    pub(crate) project_refused: bool,
}

/// A worktree (its top directory) and the branch checked out there; none on a detached head.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) worktree: String,
    pub(crate) branch: Option<String>,
}

/// The directory the session works in, by the last tool call of the payload that tells: a `cd`
/// (or `pushd`) of a shell command, else the directory of a file an editing tool names
/// (reading a file elsewhere does not move the session); failing both, the payload's `cwd`.
/// Relative paths are taken from the `cwd`, `~` from `home`. What cannot be resolved without running the shell (a variable, a command substitution,
/// a glob, `cd -`), and a directory that `is_dir` does not know, count for nothing.
pub(crate) fn working_dir(
    payload: &Value,
    home: Option<&str>,
    is_dir: &dyn Fn(&str) -> bool,
) -> Option<Located> {
    let cwd = payload["cwd"].as_str();
    let windows = cwd.or(home).is_some_and(|p| drive(p, false).is_some());
    let mut found = None;
    for (name, input) in tool_calls(payload).unwrap_or_default() {
        let dir = match name {
            "Bash" => input["command"]
                .as_str()
                .and_then(|c| cd_dir(c, cwd, home, windows, is_dir)),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => file_of(input)
                .and_then(|f| absolute(f, cwd, windows))
                .map(|f| parent(&f))
                .filter(|d| is_dir(d)),
            _ => None,
        };
        found = dir.or(found);
    }
    found
        .map(Located::Tool)
        .or_else(|| cwd.map(|c| Located::Cwd(c.to_string())))
}

/// The directory whose place to look up: the one the tools point to; the payload's `cwd` when it
/// is new or moved since the last time; otherwise where the session was last seen, so that a
/// `cwd` that does not follow the session does not pull it back.
pub(crate) fn dir_to_check(located: Option<&Located>, memo: &Memo) -> Option<String> {
    match located {
        Some(Located::Tool(dir)) => Some(dir.clone()),
        Some(Located::Cwd(cwd)) if memo.cwd.as_deref() == Some(cwd.as_str()) => {
            memo.dir.clone().or_else(|| Some(cwd.clone()))
        }
        Some(Located::Cwd(cwd)) => Some(cwd.clone()),
        None => memo.dir.clone(),
    }
}

/// Whether to ask the bus now, and the place and project to send with the ask. A place is sent
/// only when it differs from the one sent last; it goes with the next due ask, or at once when
/// its branch is new (a steward addresses sessions by branch). The `project` the rules of the
/// root give the directory goes at once when it differs from the one registered or sent last,
/// unless the service refused the field.
pub(crate) fn decide<'a>(
    memo: &Memo,
    place: Option<&'a Place>,
    project: Option<&'a str>,
    due: bool,
) -> (bool, Option<&'a Place>, Option<&'a str>) {
    let project = project.filter(|p| !memo.project_refused && memo.project.as_deref() != Some(p));
    let Some(place) = place else {
        return (due || project.is_some(), None, project);
    };
    let changed =
        memo.worktree.as_deref() != Some(place.worktree.as_str()) || memo.branch != place.branch;
    let new_branch = place.branch.is_some() && place.branch != memo.branch;
    let ask = due || (changed && new_branch) || project.is_some();
    (ask, (ask && changed).then_some(place), project)
}

/// One word of a shell command, unquoted. `expands` when the shell would change it (a variable, a
/// command substitution, a glob); `tilde` when it starts with an unquoted `~`.
#[derive(Default)]
struct Word {
    text: String,
    expands: bool,
    tilde: bool,
}

/// A shell command line, as far as a `cd` cares: simple commands and the brackets of subshells.
enum Item {
    Command(Vec<Word>),
    Open,
    Close,
}

/// Splits a command line at `&&`, `||`, `;`, `|`, `&`, newlines and brackets outside quotes.
fn parse(line: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut chars = line.chars().peekable();
    let end_word = |word: &mut Option<Word>, words: &mut Vec<Word>| {
        if let Some(w) = word.take() {
            words.push(w);
        }
    };
    let end_command = |words: &mut Vec<Word>, items: &mut Vec<Item>| {
        if !words.is_empty() {
            items.push(Item::Command(std::mem::take(words)));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_with(Word::default);
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    w.text.push(c);
                }
            }
            '"' => {
                let w = word.get_or_insert_with(Word::default);
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.peek() {
                            Some(&n) if matches!(n, '"' | '\\' | '$' | '`') => {
                                chars.next();
                                w.text.push(n);
                            }
                            _ => w.text.push('\\'),
                        },
                        '$' | '`' => {
                            w.expands = true;
                            skip_expansion(c, &mut chars);
                        }
                        c => w.text.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(n) => word.get_or_insert_with(Word::default).text.push(n),
            },
            '$' | '`' => {
                word.get_or_insert_with(Word::default).expands = true;
                skip_expansion(c, &mut chars);
            }
            '*' | '?' | '[' => {
                let w = word.get_or_insert_with(Word::default);
                w.expands = true;
                w.text.push(c);
            }
            '~' if word.is_none() => {
                word = Some(Word {
                    text: "~".into(),
                    tilde: true,
                    ..Word::default()
                });
            }
            '#' if word.is_none() => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                end_command(&mut words, &mut items);
            }
            ' ' | '\t' => end_word(&mut word, &mut words),
            '\n' | ';' | '&' | '|' | '(' | ')' => {
                end_word(&mut word, &mut words);
                end_command(&mut words, &mut items);
                match c {
                    '(' => items.push(Item::Open),
                    ')' => items.push(Item::Close),
                    _ => {}
                }
            }
            c => word.get_or_insert_with(Word::default).text.push(c),
        }
    }
    end_word(&mut word, &mut words);
    end_command(&mut words, &mut items);
    items
}

/// Skips what follows a `$` or a backtick that the shell expands: `$(...)`, `${...}`, a name, or
/// a command in backticks.
fn skip_expansion(c: char, chars: &mut std::iter::Peekable<std::str::Chars>) {
    let close = match (c, chars.peek()) {
        ('`', _) => '`',
        (_, Some('(')) => ')',
        (_, Some('{')) => '}',
        _ => {
            while chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == '_')
            {
                chars.next();
            }
            return;
        }
    };
    let open = if c == '`' { None } else { chars.next() };
    let mut depth = 1;
    for n in chars.by_ref() {
        if Some(n) == open {
            depth += 1;
        } else if n == close {
            depth -= 1;
            if depth == 0 {
                return;
            }
        }
    }
}

/// The directory the last `cd` or `pushd` of a command line that can be resolved goes to. The
/// shell comes back out of a subshell; after a `cd` that cannot be resolved, a relative one
/// cannot be either.
fn cd_dir(
    line: &str,
    cwd: Option<&str>,
    home: Option<&str>,
    windows: bool,
    is_dir: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let mut here = cwd.and_then(|c| absolute(c, None, windows));
    let mut outer = Vec::new();
    let mut found = None;
    for item in parse(line) {
        let words = match item {
            Item::Open => {
                outer.push(here.clone());
                continue;
            }
            Item::Close => {
                if let Some(h) = outer.pop() {
                    here = h;
                }
                continue;
            }
            Item::Command(words) => words,
        };
        let words: Vec<&Word> = words.iter().skip_while(|w| w.text == "{").collect();
        let Some((name, args)) = words.split_first() else {
            continue;
        };
        if name.expands || name.tilde || !matches!(name.text.as_str(), "cd" | "pushd") {
            continue;
        }
        here = cd_target(&name.text, args, home)
            .and_then(|t| absolute(&t, here.as_deref(), windows))
            .filter(|d| is_dir(d));
        if here.is_some() {
            found.clone_from(&here);
        }
    }
    found
}

/// The path a `cd` or `pushd` goes to, `~` expanded, before it is made absolute. None for what
/// the shell would have to resolve.
fn cd_target(command: &str, args: &[&Word], home: Option<&str>) -> Option<String> {
    let mut args = args.iter();
    let target = loop {
        let Some(arg) = args.next() else {
            // `cd` alone goes home; `pushd` alone swaps the top of the stack.
            return (command == "cd")
                .then(|| home.map(str::to_string))
                .flatten();
        };
        let t = arg.text.as_str();
        if arg.expands || arg.tilde {
            break *arg;
        }
        if t == "--" {
            break *args.next()?;
        }
        let rotates = command == "pushd" && (t.starts_with('+') || t.starts_with('-'));
        if t == "-" || rotates {
            return None;
        }
        if !t.starts_with('-') {
            break *arg;
        }
    };
    if target.expands {
        return None;
    }
    if !target.tilde {
        return Some(target.text.clone());
    }
    match &target.text[1..] {
        "" => home.map(str::to_string),
        rest if rest.starts_with('/') => home.map(|h| format!("{h}{rest}")),
        _ => None,
    }
}

/// `path` made absolute against `base` (a relative path needs one) with `.` and `..` resolved by
/// name. Only paths from the root count: with forward slashes, or on Windows from a drive.
fn absolute(path: &str, base: Option<&str>, windows: bool) -> Option<String> {
    if let Some((letter, rest)) = drive(path, windows) {
        return Some(format!("{letter}:/{}", resolve(rest.split(['/', '\\']))));
    }
    if windows {
        // `/x` is in Git Bash's own tree, `\x` on the current drive, `C:x` in the current
        // directory of a drive (or an unquoted `C:\x` that bash turned into `C:x`): not guessed.
        if path.starts_with(['/', '\\']) || path.contains(':') {
            return None;
        }
        let (letter, root) = drive(base?, true)?;
        let full = format!("{root}/{path}");
        return Some(format!("{letter}:/{}", resolve(full.split(['/', '\\']))));
    }
    let full = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/{path}", base.filter(|b| b.starts_with('/'))?)
    };
    Some(format!("/{}", resolve(full.split('/'))))
}

/// The drive of a path that starts with one (`C:\x`, `c:/x`; on Windows also `/c/x`, as Git
/// Bash writes it), uppercase, and the rest of the path.
fn drive(path: &str, windows: bool) -> Option<(char, &str)> {
    let letter = match path.as_bytes() {
        [l, b':', b'/' | b'\\', ..] => l,
        [b'/', l] | [b'/', l, b'/', ..] if windows => l,
        _ => return None,
    };
    letter
        .is_ascii_alphabetic()
        .then(|| (char::from(letter.to_ascii_uppercase()), &path[2..]))
}

/// The parts of a path from the root, with `.` and `..` resolved, joined by `/`.
fn resolve<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            "" | "." => {}
            ".." => {
                kept.pop();
            }
            p => kept.push(p),
        }
    }
    kept.join("/")
}

/// The directory of an absolute path.
fn parent(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/".to_string(),
        Some((dir, _)) if !dir.starts_with('/') && dir.ends_with(':') => format!("{dir}/"),
        Some((dir, _)) => dir.to_string(),
    }
}

#[cfg(test)]
mod tests;
