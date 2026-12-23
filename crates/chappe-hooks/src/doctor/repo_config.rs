//! The `.chappe.yaml` of this repository: the copy here, and what the service took from the
//! default branch.

use super::{Level, Report};
use crate::Env;
use crate::client::Client;
use crate::repo_file::{origin, problem, view_of};

pub(super) fn local(report: &mut Report<'_>, env: &Env) {
    if let Some(why) = problem(env) {
        report.line(Level::Warn, "file of this working copy", &why);
    }
}

pub(super) fn served(report: &mut Report<'_>, env: &Env, client: &Client) {
    // A service that does not know the question yet has nothing to say.
    let Some(Ok(view)) = origin(env).map(|repo| view_of(client, &repo)) else {
        return;
    };
    for error in &view.errors {
        report.line(Level::Warn, "file at the service", &error.line());
    }
    if !view.joined {
        report.line(
            Level::Warn,
            "repository at the service",
            &format!(
                "{} has not joined: no file on its default branch",
                view.repo
            ),
        );
    }
}
