//! m3u8 download client. UI-agnostic: progress is reported through [`pipeline::EventSink`].

pub mod catalog;
pub mod pipeline;
pub mod remote_events;
pub mod tunnel;
