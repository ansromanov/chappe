//! Projects, topics and the messages in them.
//!
//! A project is a body of work (`demo`, `core`; `all` is the one
//! that concerns every project). A topic is a channel inside a project. Every
//! project has `general`, always there and open to everyone; a group of agents
//! working on a part of the system makes a topic for it. A project appears
//! when it is configured or when the first session registers in it.

#[cfg(test)]
use crate::message::GENERAL;
use crate::message::{Kind, clean_about, clean_text, clean_topic_name};
use crate::policy::{Policy, TOPICS_PER_DAY, TOPICS_PER_PROJECT};
use crate::registry::{Filter, State};
use crate::storage::{NewRecord, TopicFacts};
use crate::store::{Result, Store, StoreError, now};

/// The window `topics.per_day` counts in.
const DAY: i64 = 86_400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicInfo {
    pub name: String,
    pub about: Option<String>,
    pub messages: i64,
    pub last_at: Option<i64>,
    /// Messages of agents the owner has not seen: those after the topic was last opened.
    pub unread: i64,
}

/// The sidebar: the projects with their topics, and how many notifications the owner has not seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nav {
    pub projects: Vec<ProjectNav>,
    pub unseen: i64,
    /// When the facts were read, and how long without a message makes a project quiet.
    pub now: i64,
    pub quiet_after_secs: i64,
}

impl std::ops::Deref for Nav {
    type Target = [ProjectNav];
    fn deref(&self) -> &[ProjectNav] {
        &self.projects
    }
}

impl<'a> IntoIterator for &'a Nav {
    type Item = &'a ProjectNav;
    type IntoIter = std::slice::Iter<'a, ProjectNav>;
    fn into_iter(self) -> Self::IntoIter {
        self.projects.iter()
    }
}

impl From<Vec<ProjectNav>> for Nav {
    fn from(projects: Vec<ProjectNav>) -> Nav {
        Nav {
            projects,
            ..Nav::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectNav {
    pub name: String,
    /// `general` first, then by name.
    pub topics: Vec<TopicInfo>,
    /// Sessions in the project that have not ended, stewards left out.
    pub live_sessions: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub project: String,
    pub topic: String,
    pub sender: String,
    /// The sender's session name when the message was sent.
    pub sender_name: Option<String>,
    pub kind: Kind,
    pub text: String,
    pub created_at: i64,
    /// Who the message is for: `all`, `@role`, a handle or `owner`. Messages
    /// of the owner's page have none.
    pub target: Option<String>,
    /// For an ask: what became of it.
    pub ask: Option<AskInfo>,
    /// For an answer: the id of the ask it answers.
    pub answers: Option<i64>,
    /// For a reply of the owner: the first message of its thread.
    pub reply_to: Option<i64>,
    /// The one session it was sent to, when there was one (as it was at send time).
    pub to_handle: Option<String>,
    /// For a message to a branch: where it went, decided at send time (#228).
    pub route: Option<crate::messaging::BranchRoute>,
    /// For a message to a branch: the address it was meant for (`branch:<project>/<branch>`).
    pub meant_for: Option<String>,
}

/// What is known of an ask, for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskInfo {
    /// `queued`, `delivered` or `expired`; none when nobody was to get it.
    pub delivery: Option<String>,
    pub delivered_at: Option<i64>,
    pub answered_at: Option<i64>,
    pub reply_by: Option<i64>,
}

/// Where an ask stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskState {
    /// Waiting for the receiver to read its inbox.
    Queued,
    /// Handed to the waiter's hook, not yet shown to the model.
    Handed,
    Delivered(i64),
    Answered(i64),
    /// The time ran out before it was delivered.
    NotDelivered,
    /// Delivered, and the time ran out without an answer.
    Expired,
}

impl AskInfo {
    pub fn state(&self, now: i64) -> AskState {
        if let Some(at) = self.answered_at {
            return AskState::Answered(at);
        }
        let late = self.reply_by.is_some_and(|b| b < now);
        match (self.delivery.as_deref(), self.delivered_at) {
            (Some("delivered"), Some(_)) if late => AskState::Expired,
            (Some("delivered"), Some(at)) => AskState::Delivered(at),
            (Some("expired"), _) => AskState::NotDelivered,
            (Some("handed"), _) if !late => AskState::Handed,
            _ if late => AskState::NotDelivered,
            _ => AskState::Queued,
        }
    }
}

pub struct NewMessage<'a> {
    pub project: &'a str,
    pub topic: &'a str,
    pub sender: &'a str,
    pub kind: Kind,
    pub text: &'a str,
}

/// Why a topic may not be created, or `Ok` when it may. `by_owner`: the owner is not
/// limited per day.
pub(crate) fn topic_refusal(
    facts: &TopicFacts,
    by_owner: bool,
    project: &str,
    policy: &Policy,
) -> Result<()> {
    if !facts.project_exists {
        return Err(StoreError::NoSuchProject);
    }
    if facts.exists {
        return Err(StoreError::TopicExists);
    }
    let per_day = policy.get(project, TOPICS_PER_DAY);
    if !by_owner && facts.created_lately >= per_day {
        return Err(StoreError::TopicLimit(format!(
            "no more than {TOPICS_PER_DAY}={per_day} new topics a day: use an existing one"
        )));
    }
    let most = policy.get(project, TOPICS_PER_PROJECT);
    if facts.in_project >= most {
        return Err(StoreError::TopicLimit(format!(
            "the project already has {most} topics ({TOPICS_PER_PROJECT})"
        )));
    }
    Ok(())
}

/// The topics of [`MessageStore::topics`] grouped by project, with the live sessions of each.
pub(crate) fn group_topics(
    topics: Vec<(String, TopicInfo)>,
    live_in: impl Fn(&str) -> i64,
) -> Vec<ProjectNav> {
    let mut nav: Vec<ProjectNav> = Vec::new();
    for (project, topic) in topics {
        match nav.last_mut() {
            Some(last) if last.name == project => last.topics.push(topic),
            _ => nav.push(ProjectNav {
                live_sessions: live_in(&project),
                name: project,
                topics: vec![topic],
            }),
        }
    }
    nav
}

impl Store {
    pub fn ensure_project(&self, project: &str) -> Result<()> {
        self.messages().ensure_project(project)
    }

    pub fn ensure_projects(&self, projects: &[String]) -> Result<()> {
        self.atomic(|tx| {
            for project in projects {
                tx.ensure_project(project)?;
            }
            Ok(())
        })
    }

    /// Projects and their topics for the sidebar: `all` first, then by name.
    pub fn nav(&self) -> Result<Nav> {
        self.nav_at(now())
    }

    /// [`Store::nav`] as of `now`.
    pub fn nav_at(&self, now: i64) -> Result<Nav> {
        // One rule for every counter: what needs the owner.
        let unseen = self.waiting_count(now)?;
        let live = self.registry().live_sessions(Filter::default(), now)?;
        let live_in = |project: &str| {
            live.iter()
                .filter(|s| s.project == project && s.state(now) != State::Gone)
                .count() as i64
        };
        Ok(Nav {
            projects: group_topics(self.messages().topics()?, live_in),
            unseen,
            now,
            quiet_after_secs: self.quiet_after_secs(),
        })
    }

    /// The owner has read every topic.
    pub fn mark_all_read(&self) -> Result<()> {
        self.atomic(|tx| tx.mark_all_read())
    }

    /// The owner has seen the topic up to its last message.
    pub fn mark_read(&self, project: &str, topic: &str) -> Result<()> {
        self.messages().mark_read(project, topic)
    }

    pub fn topic(&self, project: &str, topic: &str) -> Result<Option<TopicInfo>> {
        self.messages().topic(project, topic)
    }

    /// Creates a topic. `created_by` is a session handle or `owner`; sessions
    /// are limited to a few new topics a day so that topics do not multiply.
    pub fn create_topic(
        &self,
        project: &str,
        name: &str,
        about: Option<&str>,
        created_by: &str,
        now: i64,
    ) -> Result<TopicInfo> {
        let name = clean_topic_name(name)?;
        let about = clean_about(about)?;
        let policy = self.policy();
        self.atomic(|tx| {
            let facts = tx.topic_facts(project, &name, created_by, now - DAY)?;
            topic_refusal(
                &facts,
                created_by == crate::message::OWNER,
                project,
                &policy,
            )?;
            tx.add_topic(project, &name, about.as_deref(), created_by, now)
        })?;
        Ok(TopicInfo {
            name,
            about,
            messages: 0,
            last_at: None,
            unread: 0,
        })
    }

    /// Validates and stores a message in an existing topic.
    pub fn add_message(&self, new: &NewMessage<'_>) -> Result<Message> {
        let text = clean_text(new.text)?;
        let created_at = now();
        let id = self.atomic(|tx| {
            if !tx.topic_exists(new.project, new.topic)? {
                return Err(StoreError::NoSuchTopic);
            }
            tx.add_message(&NewRecord::plain(
                new.project,
                new.topic,
                new.sender,
                new.kind,
                &text,
                created_at,
            ))
        })?;
        Ok(Message {
            id,
            project: new.project.to_string(),
            topic: new.topic.to_string(),
            sender: new.sender.to_string(),
            sender_name: None,
            kind: new.kind,
            text,
            created_at,
            target: None,
            ask: None,
            answers: None,
            reply_to: None,
            to_handle: None,
            route: None,
            meant_for: None,
        })
    }

    /// The project and topic a message was written in.
    pub fn message_place(&self, id: i64) -> Result<Option<(String, String)>> {
        self.messages().message_place(id)
    }

    /// The last `limit` messages of a topic, oldest first.
    pub fn recent_messages(
        &self,
        project: &str,
        topic: &str,
        limit: usize,
    ) -> Result<Vec<Message>> {
        self.messages().recent_messages(project, topic, limit)
    }

    /// Ask `id` sent by `handle`, if it is still stored.
    pub fn sent_ask(&self, handle: &str, id: i64) -> Result<Option<Message>> {
        self.messages().sent_ask(handle, id)
    }

    /// An owner's announcement in the general topic, for tests of other modules.
    #[cfg(test)]
    pub(crate) fn post_for_test(&self, project: &str, text: &str) {
        self.add_message(&NewMessage {
            project,
            topic: GENERAL,
            sender: crate::message::OWNER,
            kind: Kind::Announce,
            text,
        })
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::OWNER;

    const T0: i64 = 1_800_000_000;

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.ensure_projects(&["demo".into(), "all".into()]).unwrap();
        s
    }

    fn post(s: &Store, project: &str, topic: &str, text: &str) -> Result<Message> {
        s.add_message(&NewMessage {
            project,
            topic,
            sender: OWNER,
            kind: Kind::Announce,
            text,
        })
    }

    #[test]
    fn an_ask_handed_to_a_hook_is_not_yet_seen() {
        let ask = |delivery: &str| AskInfo {
            delivery: Some(delivery.into()),
            delivered_at: None,
            answered_at: None,
            reply_by: Some(T0 + 60),
        };
        assert_eq!(ask("handed").state(T0), AskState::Handed);
        assert_eq!(ask("handed").state(T0 + 61), AskState::NotDelivered);
    }

    #[test]
    fn every_project_has_general_and_all_comes_first() {
        let nav = store().nav().unwrap();
        let names: Vec<_> = nav.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["all", "demo"]);
        for p in nav.iter() {
            // `general` for everyone, `events` for what the service writes from the forge.
            let topics: Vec<_> = p.topics.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(topics, [GENERAL, "events"], "{}", p.name);
            assert_eq!((p.topics[0].messages, p.topics[0].last_at), (0, None));
        }
    }

    #[test]
    fn ensuring_a_project_is_idempotent_and_keeps_its_topics() {
        let s = store();
        s.create_topic("demo", "audio", None, OWNER, T0).unwrap();
        s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
        assert_eq!(
            s.nav().unwrap()[1].topics.len(),
            3,
            "general, events and audio"
        );
    }

    #[test]
    fn a_new_project_appears_with_general() {
        let s = store();
        s.ensure_project("core").unwrap();
        let nav = s.nav().unwrap();
        let names: Vec<_> = nav.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["all", "core", "demo"]);
        assert_eq!(nav[1].topics[0].name, GENERAL);
    }

    #[test]
    fn a_message_is_found_by_its_number() {
        let s = store();
        s.create_topic("demo", "audio", None, OWNER, T0).unwrap();
        let m = post(&s, "demo", "audio", "hello").unwrap();
        assert_eq!(
            s.message_place(m.id).unwrap(),
            Some(("demo".to_string(), "audio".to_string()))
        );
        assert_eq!(s.message_place(m.id + 1000).unwrap(), None);
    }

    #[test]
    fn topics_are_listed_with_general_first() {
        let s = store();
        for name in ["zeta", "audio", "browser"] {
            s.create_topic("demo", name, None, OWNER, T0).unwrap();
        }
        let nav = s.nav().unwrap();
        let topics: Vec<_> = nav[1].topics.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(topics, ["general", "audio", "browser", "events", "zeta"]);
    }

    #[test]
    fn create_topic_normalises_the_name_and_keeps_the_description() {
        let s = store();
        let t = s
            .create_topic(
                "demo",
                "  Audio Driver ",
                Some("sound driver"),
                "audio-1a2b",
                T0,
            )
            .unwrap();
        assert_eq!(t.name, "audio-driver");
        assert_eq!(
            s.topic("demo", "audio-driver")
                .unwrap()
                .unwrap()
                .about
                .as_deref(),
            Some("sound driver")
        );
        assert_eq!(s.topic("demo", "nope").unwrap(), None);
    }

    #[test]
    fn general_exists_always_and_cannot_be_created_again() {
        let s = store();
        assert!(matches!(
            s.create_topic("demo", "general", None, OWNER, T0),
            Err(StoreError::TopicExists)
        ));
        assert!(matches!(
            s.create_topic("demo", "General", None, OWNER, T0),
            Err(StoreError::TopicExists)
        ));
        assert!(s.topic("demo", GENERAL).unwrap().is_some());
    }

    #[test]
    fn a_topic_cannot_be_created_twice_or_in_a_missing_project() {
        let s = store();
        s.create_topic("demo", "audio", None, OWNER, T0).unwrap();
        assert!(matches!(
            s.create_topic("demo", "Audio", None, OWNER, T0),
            Err(StoreError::TopicExists)
        ));
        assert!(matches!(
            s.create_topic("nope", "audio", None, OWNER, T0),
            Err(StoreError::NoSuchProject)
        ));
        // The same name in another project is another topic.
        assert!(s.create_topic("all", "audio", None, OWNER, T0).is_ok());
    }

    #[test]
    fn bad_names_are_refused() {
        let s = store();
        for name in ["", "a/b", "<script>", "a#b"] {
            assert!(
                matches!(
                    s.create_topic("demo", name, None, OWNER, T0),
                    Err(StoreError::Invalid(_))
                ),
                "{name:?}"
            );
        }
        assert_eq!(
            s.nav().unwrap()[1].topics.len(),
            2,
            "general and events only"
        );
    }

    #[test]
    fn a_session_may_create_three_topics_a_day_but_the_owner_any_number() {
        let s = store();
        for i in 0..3 {
            s.create_topic("demo", &format!("t{i}"), None, "audio-1a2b", T0 + i)
                .unwrap();
        }
        let err = s
            .create_topic("demo", "t3", None, "audio-1a2b", T0 + 10)
            .unwrap_err();
        assert!(matches!(err, StoreError::TopicLimit(_)), "{err}");
        // Another session is not affected, and a day later the limit is gone.
        assert!(
            s.create_topic("demo", "t4", None, "kernel-9f9f", T0 + 10)
                .is_ok()
        );
        assert!(
            s.create_topic("demo", "t5", None, "audio-1a2b", T0 + 86_401 + 2)
                .is_ok()
        );
        for i in 0..5 {
            s.create_topic("demo", &format!("o{i}"), None, OWNER, T0)
                .unwrap();
        }
    }

    #[test]
    fn a_project_holds_at_most_fifty_topics() {
        let s = store();
        // `general` and `events` count too.
        for i in 0..48 {
            s.create_topic("demo", &format!("t{i}"), None, OWNER, T0)
                .unwrap();
        }
        assert!(matches!(
            s.create_topic("demo", "one-more", None, OWNER, T0),
            Err(StoreError::TopicLimit(_))
        ));
    }

    #[test]
    fn messages_come_back_oldest_first_and_trimmed_to_the_limit() {
        let s = store();
        for i in 0..5 {
            post(&s, "all", "general", &format!("m{i}")).unwrap();
        }
        let texts: Vec<_> = s
            .recent_messages("all", "general", 3)
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect();
        assert_eq!(texts, ["m2", "m3", "m4"]);
        assert_eq!(s.nav().unwrap()[0].topics[0].messages, 5);
    }

    #[test]
    fn topics_and_projects_do_not_mix() {
        let s = store();
        s.create_topic("all", "laptop", None, OWNER, T0).unwrap();
        post(&s, "all", "laptop", "a").unwrap();
        assert!(s.recent_messages("all", "general", 10).unwrap().is_empty());
        assert!(s.recent_messages("demo", "laptop", 10).unwrap().is_empty());
        assert_eq!(s.recent_messages("all", "laptop", 10).unwrap().len(), 1);
    }

    #[test]
    fn a_message_needs_an_existing_topic_and_valid_text() {
        let s = store();
        assert!(matches!(
            post(&s, "all", "nope", "x"),
            Err(StoreError::NoSuchTopic)
        ));
        assert!(matches!(
            post(&s, "nope", "general", "x"),
            Err(StoreError::NoSuchTopic)
        ));
        assert!(matches!(
            post(&s, "all", "general", "  "),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            post(&s, "all", "general", &"x".repeat(2001)),
            Err(StoreError::Invalid(_))
        ));
        assert!(s.recent_messages("all", "general", 10).unwrap().is_empty());
    }

    #[test]
    fn every_kind_is_accepted_by_the_schema() {
        let s = store();
        for kind in Kind::ALL {
            let new = NewMessage {
                project: "all",
                topic: "general",
                sender: "x",
                kind,
                text: "x",
            };
            assert_eq!(s.add_message(&new).unwrap().kind, kind);
        }
        // The closed list is enforced by the database itself.
        let err = s.conn().execute(
            "INSERT INTO messages (project, topic, sender, kind, text, created_at)
             VALUES ('all', 'general', 'x', 'greeting', 'x', 0)",
            [],
        );
        assert!(err.is_err());
    }

    #[test]
    fn text_is_stored_verbatim() {
        let s = store();
        let raw = "<script>alert('x')</script> & \"quotes\"";
        post(&s, "all", "general", raw).unwrap();
        assert_eq!(s.recent_messages("all", "general", 1).unwrap()[0].text, raw);
    }

    fn unread(s: &Store, project: &str, topic: &str) -> i64 {
        let nav = s.nav().unwrap();
        let p = nav.iter().find(|p| p.name == project).unwrap();
        p.topics.iter().find(|t| t.name == topic).unwrap().unread
    }

    fn agent_post(s: &Store, project: &str, topic: &str, text: &str) {
        s.add_message(&NewMessage {
            project,
            topic,
            sender: "dev-1",
            kind: Kind::Owner,
            text,
        })
        .unwrap();
    }

    #[test]
    fn messages_to_the_owner_are_unread_until_marked_read() {
        let s = store();
        s.ensure_project("demo").unwrap();
        agent_post(&s, "demo", "general", "one");
        agent_post(&s, "demo", "general", "two");
        // The owner's own messages are never unread.
        post(&s, "demo", "general", "mine").unwrap();
        assert_eq!(unread(&s, "demo", "general"), 2);
        s.mark_read("demo", "general").unwrap();
        assert_eq!(unread(&s, "demo", "general"), 0);
        agent_post(&s, "demo", "general", "three");
        assert_eq!(unread(&s, "demo", "general"), 1);
        // Reading is per topic, and reading twice changes nothing.
        s.create_topic("demo", "audio", None, OWNER, 1).unwrap();
        agent_post(&s, "demo", "audio", "x");
        s.mark_read("demo", "general").unwrap();
        s.mark_read("demo", "general").unwrap();
        assert_eq!(unread(&s, "demo", "audio"), 1);
        assert_eq!(unread(&s, "demo", "general"), 0);
    }

    fn facts(project_exists: bool, exists: bool, lately: i64, in_project: i64) -> TopicFacts {
        TopicFacts {
            project_exists,
            exists,
            created_lately: lately,
            in_project,
        }
    }

    #[test]
    fn topic_refusal_names_the_first_rule_broken() {
        assert!(
            topic_refusal(
                &facts(true, false, 2, 49),
                false,
                "demo",
                &Policy::default()
            )
            .is_ok()
        );
        assert!(matches!(
            topic_refusal(
                &facts(false, true, 9, 99),
                false,
                "demo",
                &Policy::default()
            ),
            Err(StoreError::NoSuchProject)
        ));
        assert!(matches!(
            topic_refusal(&facts(true, true, 9, 99), false, "demo", &Policy::default()),
            Err(StoreError::TopicExists)
        ));
        assert!(matches!(
            topic_refusal(&facts(true, false, 3, 99), false, "demo", &Policy::default()),
            Err(StoreError::TopicLimit(why)) if why.contains("topics.per_day=3")
        ));
        assert!(matches!(
            topic_refusal(&facts(true, false, 3, 50), true, "demo", &Policy::default()),
            Err(StoreError::TopicLimit(why)) if why.contains("topics.per_project")
        ));
        assert!(
            topic_refusal(
                &facts(true, false, 30, 10),
                true,
                "demo",
                &Policy::default()
            )
            .is_ok(),
            "the owner has no daily limit"
        );
    }

    #[test]
    fn group_topics_keeps_the_order_and_counts_sessions_per_project() {
        let topic = |name: &str| TopicInfo {
            name: name.into(),
            about: None,
            messages: 0,
            last_at: None,
            unread: 0,
        };
        let rows = vec![
            ("all".to_string(), topic("general")),
            ("demo".to_string(), topic("general")),
            ("demo".to_string(), topic("audio")),
        ];
        let nav = group_topics(rows, |p| if p == "demo" { 2 } else { 0 });
        let got: Vec<(&str, Vec<&str>, i64)> = nav
            .iter()
            .map(|p| {
                let topics = p.topics.iter().map(|t| t.name.as_str()).collect();
                (p.name.as_str(), topics, p.live_sessions)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("all", vec!["general"], 0),
                ("demo", vec!["general", "audio"], 2)
            ]
        );
    }

    /// The sidebar is read at the time it is given, not at the clock: two reads at one time
    /// are the same, whichever second they run in, and sessions age with that time.
    #[test]
    fn nav_reads_at_the_time_it_is_given() {
        use crate::metrics::golden_tests::{NOW, fixture};
        let s = fixture(Store::open_in_memory().unwrap());
        let nav = s.nav_at(NOW).unwrap();
        assert_eq!(nav.now, NOW);
        assert!(nav.iter().any(|p| p.live_sessions > 0), "{nav:?}");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(format!("{:?}", s.nav_at(NOW).unwrap()), format!("{nav:?}"));
        let later = s.nav_at(NOW + 30 * DAY).unwrap();
        assert!(later.iter().all(|p| p.live_sessions == 0), "{later:?}");
    }
}
