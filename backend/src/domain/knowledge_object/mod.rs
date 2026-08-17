//! Multimodal Knowledge Object의 framework-independent domain contract입니다.
//!
//! Object identity, durable artifact reference와 content-addressed blob identity를
//! 물리 path, filesystem, SQLite와 분리합니다.

pub mod identity;
pub mod ink_document;
pub mod manifest;
