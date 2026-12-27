//! Shared helpers for provider collectors: incremental JSONL reading, bounded
//! file discovery, and a tiny HTTP abstraction that tests can replace with
//! fixtures (so the test suite never touches the network).

pub mod fsutil;
pub mod http;
pub mod json;
pub mod jsonl;
pub mod lines;
pub mod rollout;
