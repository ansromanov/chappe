//! What the sidebar and the people panel show, decided from facts the store gathered: which
//! projects are active and which are folded away as quiet, which topics are listed, and which
//! sessions are folded behind "Show inactive". No HTML and no database here; the HTML layer
//! only renders what these functions decide.

use crate::chat::{Nav, ProjectNav, TopicInfo};

/// Days without a message after which a project with nothing live or unread is quiet.
pub const DEFAULT_QUIET_DAYS: i64 = 7;
pub const DEFAULT_QUIET_AFTER_SECS: i64 = DEFAULT_QUIET_DAYS * 86_400;

/// What is known of a project for the decision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectFacts {
    /// Sessions in the project that have not ended.
    pub live_sessions: i64,
    /// Messages of agents the owner has not seen, over all its topics.
    pub unread: i64,
    /// The time of its latest message, if it has any.
    pub last_message_at: Option<i64>,
    /// The open page is a topic of this project.
    pub is_current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectClass {
    /// Listed first, expanded.
    Active,
    /// Folded into the group of quiet projects.
    Quiet,
}

/// A project is active when it has a live session, something unread, a message younger than
/// `quiet_after_secs`, or is the open one; otherwise it is quiet. A message exactly
/// `quiet_after_secs` old no longer counts.
pub fn project_class(facts: ProjectFacts, now: i64, quiet_after_secs: i64) -> ProjectClass {
    let window = window_or_default(quiet_after_secs);
    let recent = facts.last_message_at.is_some_and(|at| now - at < window);
    if facts.is_current || facts.live_sessions > 0 || facts.unread > 0 || recent {
        ProjectClass::Active
    } else {
        ProjectClass::Quiet
    }
}

/// A topic is listed when it has messages or is the open one. `general` and `events` are
/// topics like any other: empty, they are not listed.
pub fn topic_visible(messages: i64, is_current: bool) -> bool {
    messages > 0 || is_current
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionView {
    Shown,
    /// Behind "Show inactive".
    Folded,
}

/// A session without a signal for `window` seconds is folded; a younger one is shown. A
/// working session signals every few minutes, so it is always shown.
pub fn session_visibility(last_seen: i64, now: i64, window: i64) -> SessionView {
    if now - last_seen < window_or_default(window) {
        SessionView::Shown
    } else {
        SessionView::Folded
    }
}

/// A window of zero or less means the default: nothing is folded by a misconfiguration.
fn window_or_default(secs: i64) -> i64 {
    if secs > 0 {
        secs
    } else {
        DEFAULT_QUIET_AFTER_SECS
    }
}

/// One project as the sidebar shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct ProjectView<'a> {
    pub project: &'a ProjectNav,
    /// The topics to list, in the order of the store.
    pub topics: Vec<&'a TopicInfo>,
    pub unread: i64,
}

/// The sidebar: active projects in the order of the store, then the quiet ones by name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NavView<'a> {
    pub active: Vec<ProjectView<'a>>,
    pub quiet: Vec<ProjectView<'a>>,
}

impl NavView<'_> {
    /// What is unread in the quiet projects, for the summary of their folded group.
    pub fn quiet_unread(&self) -> i64 {
        self.quiet.iter().map(|p| p.unread).sum()
    }
}

/// Sorts the projects of `nav` into active and quiet and picks the topics to list.
/// `current` is the open topic.
pub fn nav_view<'a>(nav: &'a Nav, current: Option<(&str, &str)>) -> NavView<'a> {
    let mut view = NavView::default();
    for project in nav.iter() {
        let open_topic = current.filter(|(p, _)| *p == project.name).map(|(_, t)| t);
        let facts = ProjectFacts {
            live_sessions: project.live_sessions,
            unread: project.topics.iter().map(|t| t.unread).sum(),
            last_message_at: project.topics.iter().filter_map(|t| t.last_at).max(),
            is_current: open_topic.is_some(),
        };
        let shown = ProjectView {
            project,
            topics: project
                .topics
                .iter()
                .filter(|t| topic_visible(t.messages, open_topic == Some(t.name.as_str())))
                .collect(),
            unread: facts.unread,
        };
        match project_class(facts, nav.now, nav.quiet_after_secs) {
            ProjectClass::Active => view.active.push(shown),
            ProjectClass::Quiet => view.quiet.push(shown),
        }
    }
    view.quiet
        .sort_by(|a, b| a.project.name.cmp(&b.project.name));
    view
}

#[cfg(test)]
mod tests;
