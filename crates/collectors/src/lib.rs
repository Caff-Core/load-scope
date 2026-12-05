//! Sampling workers and platform collectors.

pub mod baseline;
pub mod gpu;
/// Parsers, hardware and system readers build everywhere so platform-neutral views compile;
/// only the Linux host source and the netlink port scan are Linux-only.
pub mod linux;
pub mod ports;
pub mod scheduler;

/// This platform's host source and on-demand process details.
#[cfg(not(target_os = "linux"))]
pub use baseline::{BaselineSource as HostSource, process_details};
pub use linux::ProcessDetails;
#[cfg(target_os = "linux")]
pub use linux::{LinuxSource as HostSource, process_details};

pub use scheduler::{Feed, Source};
