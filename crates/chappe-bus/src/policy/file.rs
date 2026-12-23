//! The policy file, re-read when it changes. A file that cannot be read or is invalid leaves
//! the previous policy in force.

use std::path::Path;

use super::Policy;
use crate::store::Store;

/// What [`PolicyFile::poll`] saw last.
pub struct PolicyFile {
    base: Policy,
    last: Option<Result<String, String>>,
}

impl PolicyFile {
    /// `base` holds the values of the environment.
    pub fn new(base: Policy) -> PolicyFile {
        PolicyFile { base, last: None }
    }

    /// Takes what was read of the file now. `None` when nothing changed, else the new policy
    /// or why the file is rejected.
    pub fn poll(&mut self, read: Result<String, String>) -> Option<Result<Policy, String>> {
        if self.last.as_ref() == Some(&read) {
            return None;
        }
        self.last = Some(read.clone());
        Some(read.and_then(|text| self.base.with_file(&text)))
    }
}

impl PolicyFile {
    /// Reads `path` and takes a changed policy into force. An invalid file is logged, counted
    /// and returned as an error; the previous policy stays. At start there is none: the caller
    /// stops, or retention would delete what the file meant to keep.
    pub fn reload(&mut self, path: &Path, store: &Store) -> Result<(), String> {
        let read = std::fs::read_to_string(path).map_err(|e| format!("cannot read it: {e}"));
        match self.poll(read) {
            None => Ok(()),
            Some(Ok(policy)) => {
                policy.apply_globals();
                store.set_policy(policy);
                eprintln!("chappe-bus: policy file loaded");
                Ok(())
            }
            Some(Err(why)) => {
                store
                    .metrics()
                    .inc("chappe_policy_reload_errors_total", &[]);
                eprintln!("chappe-bus: policy file rejected, the previous policy stays: {why}");
                Err(format!("policy file: {why}"))
            }
        }
    }
}
