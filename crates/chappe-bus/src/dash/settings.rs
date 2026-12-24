//! The two settings of the new pages that are not numbers (the numbers are `dashboard.*` of
//! the [policy](crate::policy)): which projects are tests, and the language.

/// Projects the pages and statistics leave out. An entry is a name, or a prefix ending in `*`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestProjects {
    names: Vec<String>,
    prefixes: Vec<String>,
}

impl TestProjects {
    /// `probe,demo-*`.
    pub fn parse(list: &str) -> Result<TestProjects, String> {
        let mut out = TestProjects::default();
        for entry in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let (name, prefix) = match entry.strip_suffix('*') {
                Some(p) => (p, true),
                None => (entry, false),
            };
            let ok = !name.is_empty()
                && name.len() <= 32
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !ok {
                return Err(format!("CHAPPE_TEST_PROJECTS: bad project name {entry:?}"));
            }
            match prefix {
                true => out.prefixes.push(name.to_string()),
                false => out.names.push(name.to_string()),
            }
        }
        Ok(out)
    }

    pub fn is_test(&self, project: &str) -> bool {
        self.names.iter().any(|n| n == project)
            || self
                .prefixes
                .iter()
                .any(|p| project.starts_with(p.as_str()))
    }
}

/// The language of the pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    /// What the browser asks for first.
    #[default]
    Auto,
    En,
    Ru,
}

impl Language {
    pub fn parse(value: Option<&str>) -> Result<Language, String> {
        match value.map(str::trim) {
            None | Some("" | "auto") => Ok(Language::Auto),
            Some("en") => Ok(Language::En),
            Some("ru") => Ok(Language::Ru),
            Some(v) => Err(format!("CHAPPE_LANGUAGE {v:?}: auto, en or ru")),
        }
    }
}
