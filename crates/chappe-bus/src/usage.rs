//! Usage statistics of the sessions (docs/usage.md): numbers only, never a text. The host
//! daemons report counters (`ingest`), and one query layer (`report`) feeds `chappe usage`,
//! `chappe stats`, `chappe review`, `/metrics` and the pages, so that they cannot disagree.
//! Money is `money`, the configured prices `prices`, the fixed rules `review`.

pub mod facade;
pub mod ingest;
pub mod money;
pub mod prices;
pub mod report;
pub mod review;

#[cfg(test)]
mod tests;
