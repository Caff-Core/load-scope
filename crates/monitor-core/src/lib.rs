//! Domain types shared by collectors and the desktop. No UI dependency.

pub mod fixture;
pub mod rates;
pub mod snapshot;
pub mod ticker;

pub use snapshot::{
    CpuSample, Group, GroupKind, HostSnapshot, IoSample, MemorySample, ProcessId, ProcessRow,
    Reading,
};
pub use ticker::{Cadence, Ticker};
