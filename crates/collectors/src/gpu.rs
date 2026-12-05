//! NVIDIA GPU metrics through NVML (AC-008), loaded at runtime. Without the driver or a device the
//! reader says why; per-metric gaps (unsupported, denied) are missing readings, never zero.

use monitor_core::Reading;
use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor, error::NvmlError};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Gpu {
    pub name: Arc<str>,
    /// Percent of time a kernel ran over the driver's last sample period.
    pub utilization: Reading<f32>,
    /// Dedicated (framebuffer) memory in bytes.
    pub memory_used: Reading<u64>,
    pub memory_total: Reading<u64>,
    /// °C, GPU die.
    pub temperature: Reading<f64>,
    /// W, whole board.
    pub power: Reading<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gpus {
    Devices(Vec<Gpu>),
    /// Why no NVIDIA device is listed.
    Absent(Arc<str>),
}

/// Maps an NVML result: unsupported metrics are unavailable, permission errors denied.
pub fn reading<T>(r: Result<T, NvmlError>) -> Reading<T> {
    match r {
        Ok(v) => Reading::Value(v),
        Err(NvmlError::NotSupported) => Reading::Unavailable,
        Err(NvmlError::NoPermission) => Reading::Denied,
        Err(e) => Reading::Error(e.to_string().into()),
    }
}

fn map<T, U>(r: Reading<T>, f: impl FnOnce(T) -> U) -> Reading<U> {
    match r {
        Reading::Value(v) => Reading::Value(f(v)),
        Reading::Unavailable => Reading::Unavailable,
        Reading::Denied => Reading::Denied,
        Reading::Stale => Reading::Stale,
        Reading::Error(e) => Reading::Error(e),
    }
}

/// Why NVML could not start, in user terms.
pub fn absent_reason(e: &NvmlError) -> Arc<str> {
    match e {
        NvmlError::LibloadingError(_) | NvmlError::LibraryNotFound => {
            "NVIDIA driver not installed (libnvidia-ml not found)".into()
        }
        NvmlError::DriverNotLoaded => "NVIDIA driver not loaded".into(),
        NvmlError::NoPermission => "no permission to query the NVIDIA driver".into(),
        e => format!("NVIDIA driver unavailable: {e}").into(),
    }
}

pub struct GpuReader {
    nvml: Result<Nvml, Arc<str>>,
}

impl Default for GpuReader {
    /// shortcut: NVML is loaded once per reader; a driver installed while the app runs is seen
    /// after a restart.
    fn default() -> Self {
        Self {
            nvml: Nvml::init().map_err(|e| absent_reason(&e)),
        }
    }
}

impl GpuReader {
    /// Blocking driver calls: run off the UI thread.
    pub fn read(&self) -> Gpus {
        let nvml = match &self.nvml {
            Ok(n) => n,
            Err(why) => return Gpus::Absent(why.clone()),
        };
        let count = match nvml.device_count() {
            Ok(0) => return Gpus::Absent("no NVIDIA GPU found".into()),
            Ok(n) => n,
            Err(e) => return Gpus::Absent(absent_reason(&e)),
        };
        Gpus::Devices(
            (0..count)
                .map(|i| match nvml.device_by_index(i) {
                    Err(e) => Gpu {
                        name: format!("GPU {i}").into(),
                        utilization: reading(Err(e)),
                        memory_used: Reading::Unavailable,
                        memory_total: Reading::Unavailable,
                        temperature: Reading::Unavailable,
                        power: Reading::Unavailable,
                    },
                    Ok(d) => {
                        let memory = reading(d.memory_info());
                        Gpu {
                            name: d.name().unwrap_or_else(|_| format!("GPU {i}")).into(),
                            utilization: map(reading(d.utilization_rates()), |u| u.gpu as f32),
                            memory_used: map(memory.clone(), |m| m.used),
                            memory_total: map(memory, |m| m.total),
                            temperature: map(
                                reading(d.temperature(TemperatureSensor::Gpu)),
                                f64::from,
                            ),
                            power: map(reading(d.power_usage()), |mw| f64::from(mw) / 1000.0),
                        }
                    }
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvml_errors_map_to_missing_readings() {
        assert_eq!(reading(Ok(3)), Reading::Value(3));
        assert_eq!(
            reading::<u32>(Err(NvmlError::NotSupported)),
            Reading::Unavailable
        );
        assert_eq!(
            reading::<u32>(Err(NvmlError::NoPermission)),
            Reading::Denied
        );
        assert!(matches!(
            reading::<u32>(Err(NvmlError::GpuLost)),
            Reading::Error(_)
        ));
        assert!(absent_reason(&NvmlError::LibraryNotFound).contains("not installed"));
        assert!(absent_reason(&NvmlError::DriverNotLoaded).contains("not loaded"));
    }

    /// Without NVIDIA hardware (as on CI) the reader names the reason; with it, every device is
    /// listed. Never a panic, never zeros standing in for absent data.
    #[test]
    fn live_read_lists_devices_or_names_the_reason() {
        match GpuReader::default().read() {
            Gpus::Absent(why) => assert!(!why.is_empty()),
            Gpus::Devices(d) => assert!(!d.is_empty()),
        }
    }
}
