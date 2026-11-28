//! gor-store integration tests. One binary, so the engine and world fixtures
//! compile and link once. Every test works in its own temp directory.

mod atomic;
mod common;
mod concurrency;
mod drafts;
mod fixtures;
mod migration;
mod profiles;
mod revisions;
mod runs;
mod safety;
mod scan;
