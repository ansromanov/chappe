//! The `migrate-db` command line: where from, where to, and what to print. The copy itself is
//! `storage::migrate_db`. The PostgreSQL URL may hold a password, so it is read from an
//! environment variable by default and is never printed.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::config::Database;
use crate::storage::describe_postgres;
use crate::storage::migrate_db::{Summary, migrate_db};

/// The variable `migrate-db` reads the PostgreSQL URL from when `--to` is not given.
pub const DEFAULT_TO_ENV: &str = "CHAPPE_MIGRATE_TO";

pub const USAGE: &str = "chappe-bus migrate-db --from SQLITE_FILE [--to URL | --to-env VAR]\n    copy a SQLite database into an empty PostgreSQL database; the URL comes from --to,\n    or from the variable VAR (default CHAPPE_MIGRATE_TO), which keeps it off the command line";

/// Where to copy from and to.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub from: PathBuf,
    /// The PostgreSQL URL; never shown.
    pub to: String,
}

/// Reads the arguments after `migrate-db`. An error never holds the URL.
pub fn parse(args: &[&str], env: impl Fn(&str) -> Option<String>) -> Result<Args, String> {
    let (mut from, mut to, mut to_env) = (None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let slot = match *flag {
            "--from" => &mut from,
            "--to" => &mut to,
            "--to-env" => &mut to_env,
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        };
        let Some(value) = rest.next() else {
            return Err(format!("{flag} needs a value\n{USAGE}"));
        };
        if slot.replace(value.to_string()).is_some() {
            return Err(format!("{flag} is given twice\n{USAGE}"));
        }
    }
    let from = from.ok_or_else(|| format!("--from is required\n{USAGE}"))?;
    let to = match (to, to_env) {
        (Some(_), Some(_)) => return Err(format!("give --to or --to-env, not both\n{USAGE}")),
        (Some(url), None) => url,
        (None, var) => {
            let var = var.unwrap_or_else(|| DEFAULT_TO_ENV.to_string());
            env(&var)
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("no PostgreSQL URL: set {var} or give --to\n{USAGE}"))?
        }
    };
    match Database::parse(&to) {
        Ok(Database::Postgres(_)) => Ok(Args {
            from: PathBuf::from(from),
            to,
        }),
        _ => Err("the target must be a postgres:// or postgresql:// URL".into()),
    }
}

/// Runs `migrate-db` with the arguments after it and returns what to print.
pub fn run(args: &[&str], env: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let args = parse(args, env)?;
    let summary = migrate_db(&args.from, &args.to).map_err(|e| e.to_string())?;
    Ok(report(&args, &summary))
}

fn report(args: &Args, summary: &Summary) -> String {
    let mut out = format!(
        "migrate-db: copied {} rows in {} tables from {} to {}\n",
        summary.rows(),
        summary.tables.len(),
        args.from.display(),
        describe_postgres(&args.to, |k| std::env::var(k).ok()),
    );
    for (table, rows) in &summary.tables {
        let _ = writeln!(out, "  {table:<18} {rows}");
    }
    out.push_str(
        "Row counts match in every table. Point CHAPPE_DB at PostgreSQL and start chappe-bus.\n",
    );
    out
}

#[cfg(test)]
mod tests;
