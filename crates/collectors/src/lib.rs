//! Sampling workers and platform collectors.

#[cfg(target_os = "linux")]
pub mod linux;
pub mod scheduler;

pub use scheduler::{Feed, Source};
