//! The owner's new pages (#308): now, messages, sessions, metrics.

mod advice;
pub mod facts;
pub mod model;
mod routes;
mod settings;
mod view;

pub use routes::routes;
pub use settings::{Language, TestProjects};

#[cfg(test)]
mod tests;
