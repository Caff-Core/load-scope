//! Storage and sensor basics (AC-008): per-drive throughput, NVMe/SATA temperature, SMART health,
//! hwmon temperatures, fans and power, and powercap (RAPL) power. Every source that is absent,
//! unreadable or not yet measured is a missing reading, never zero.

use super::{io_reading, parse};
use monitor_core::Reading;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Passed,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// Kernel block device name, e.g. `nvme0n1`.
    pub name: Arc<str>,
    pub model: Option<Arc<str>>,
    /// Bytes/s since the previous read; unavailable on the first read.
    pub read: Reading<f64>,
    pub write: Reading<f64>,
    /// °C from the drive's hwmon (nvme, drivetemp).
    pub temperature: Reading<f64>,
    /// `smartctl -H`; usually needs administrator rights, so often denied.
    pub health: Reading<Health>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorKind {
    /// °C
    Temperature,
    /// RPM
    Fan,
    /// W
    Power,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sensor {
    /// hwmon chip name (`coretemp`, `nvme`) or `powercap`.
    pub chip: Arc<str>,
    pub label: Arc<str>,
    pub kind: SensorKind,
    pub value: Reading<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hardware {
    pub drives: Vec<Drive>,
    pub sensors: Vec<Sensor>,
}

/// Block devices that are not storage hardware.
fn is_virtual_block(name: &str) -> bool {
    ["loop", "ram", "zram"].iter().any(|p| name.starts_with(p))
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// A sysfs number divided by `scale`; unreadable files say why.
fn read_scaled(path: &Path, scale: f64) -> Reading<f64> {
    match fs::read_to_string(path) {
        Ok(t) => match t.trim().parse::<f64>() {
            Ok(v) => Reading::Value(v / scale),
            Err(e) => Reading::Error(e.to_string().into()),
        },
        Err(e) => io_reading(&e),
    }
}

/// `smartctl -j -H` output: overall health, or why there is none.
pub fn parse_smartctl(json: &str) -> Reading<Health> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Reading::Error("unreadable smartctl output".into());
    };
    if let Some(passed) = v["smart_status"]["passed"].as_bool() {
        return Reading::Value(if passed {
            Health::Passed
        } else {
            Health::Failed
        });
    }
    let messages = v["smartctl"]["messages"].as_array().into_iter().flatten();
    if messages
        .filter_map(|m| m["string"].as_str())
        .any(|s| s.contains("Permission denied") || s.contains("Operation not permitted"))
    {
        Reading::Denied
    } else {
        Reading::Unavailable
    }
}

fn smart_health(device: &str) -> Reading<Health> {
    match Command::new("smartctl")
        .args(["-j", "-H", &format!("/dev/{device}")])
        .output()
    {
        Ok(out) => parse_smartctl(&String::from_utf8_lossy(&out.stdout)),
        // smartctl not installed.
        Err(_) => Reading::Unavailable,
    }
}

/// Drive temperature from a hwmon under the device: `device/hwmonN` (nvme) or
/// `device/hwmon/hwmonN` (drivetemp).
fn drive_temperature(block: &Path) -> Reading<f64> {
    let dev = block.join("device");
    let hwmon = [dev.clone(), dev.join("hwmon")]
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("hwmon"))
        });
    match hwmon {
        Some(h) => read_scaled(&h.join("temp1_input"), 1000.0),
        None => Reading::Unavailable,
    }
}

/// hwmon temperature, fan and power channels.
fn hwmon(class: &Path) -> Vec<Sensor> {
    let mut out = Vec::new();
    let Ok(chips) = fs::read_dir(class) else {
        return out;
    };
    let mut chips: Vec<PathBuf> = chips.flatten().map(|e| e.path()).collect();
    chips.sort();
    for chip_dir in chips {
        let chip: Arc<str> = read_trim(&chip_dir.join("name"))
            .unwrap_or_else(|| "unknown".into())
            .into();
        let Ok(entries) = fs::read_dir(&chip_dir) else {
            continue;
        };
        let mut channels: Vec<(SensorKind, &str, u32, String)> = entries
            .flatten()
            .filter_map(|e| {
                let file = e.file_name().to_string_lossy().into_owned();
                let stem = file
                    .strip_suffix("_input")
                    .or_else(|| file.strip_suffix("_average"))?;
                let (kind, prefix) = [
                    (SensorKind::Temperature, "temp"),
                    (SensorKind::Fan, "fan"),
                    (SensorKind::Power, "power"),
                ]
                .into_iter()
                .find(|(_, p)| stem.starts_with(p))?;
                let n: u32 = stem[prefix.len()..].parse().ok()?;
                Some((kind, prefix, n, file))
            })
            .collect();
        // `_average` sorts before `_input`; one value per channel, preferring `_input`.
        channels.sort_by(|a, b| (a.1, a.2, &b.3).cmp(&(b.1, b.2, &a.3)));
        channels.dedup_by_key(|c| (c.1, c.2));
        for (kind, prefix, n, file) in channels {
            let scale = match kind {
                SensorKind::Temperature => 1000.0,
                SensorKind::Fan => 1.0,
                SensorKind::Power => 1e6,
            };
            let label = read_trim(&chip_dir.join(format!("{prefix}{n}_label")))
                .unwrap_or_else(|| format!("{prefix}{n}"));
            out.push(Sensor {
                chip: chip.clone(),
                label: label.into(),
                kind,
                value: read_scaled(&chip_dir.join(file), scale),
            });
        }
    }
    out
}

/// Rate of a counter between two reads; unavailable on the first read or after a reset.
fn rate(prev: Option<(u64, Duration)>, now: u64, at: Duration) -> Reading<f64> {
    match prev {
        Some((before, t)) if at > t && now >= before => {
            Reading::Value((now - before) as f64 / (at - t).as_secs_f64())
        }
        _ => Reading::Unavailable,
    }
}

type HealthCheck = fn(&str) -> Reading<Health>;

/// Reads hardware on demand. Keeps counters between reads to turn them into rates.
pub struct HardwareReader {
    sys: PathBuf,
    proc: PathBuf,
    /// Run `smartctl` at most this often per drive.
    health_every: Duration,
    smart: HealthCheck,
    prev_disk: HashMap<Arc<str>, (u64, u64, Duration)>,
    prev_energy: HashMap<PathBuf, (u64, Duration)>,
    health: HashMap<Arc<str>, (Duration, Reading<Health>)>,
}

impl Default for HardwareReader {
    fn default() -> Self {
        Self::new("/sys".into(), "/proc".into(), smart_health)
    }
}

impl HardwareReader {
    pub fn new(sys: PathBuf, proc: PathBuf, smart: HealthCheck) -> Self {
        Self {
            sys,
            proc,
            health_every: Duration::from_secs(60),
            smart,
            prev_disk: HashMap::new(),
            prev_energy: HashMap::new(),
            health: HashMap::new(),
        }
    }

    /// Blocking (sysfs reads, possibly `smartctl`): call off the UI thread. `at` is a monotonic
    /// time used for rates.
    pub fn read(&mut self, at: Duration) -> Hardware {
        Hardware {
            drives: self.drives(at),
            sensors: [hwmon(&self.sys.join("class/hwmon")), self.powercap(at)].concat(),
        }
    }

    fn drives(&mut self, at: Duration) -> Vec<Drive> {
        let diskstats = fs::read_to_string(self.proc.join("diskstats")).ok();
        let Ok(blocks) = fs::read_dir(self.sys.join("block")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = blocks
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !is_virtual_block(n))
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let block = self.sys.join("block").join(&name);
                let name: Arc<str> = name.into();
                let (read, write) = match &diskstats {
                    Some(text) => {
                        let (r, w) = parse::diskstats(text, |d| d == &*name);
                        let prev = self.prev_disk.insert(name.clone(), (r, w, at));
                        (
                            rate(prev.map(|p| (p.0, p.2)), r, at),
                            rate(prev.map(|p| (p.1, p.2)), w, at),
                        )
                    }
                    None => (Reading::Unavailable, Reading::Unavailable),
                };
                let health = match self.health.get(&name) {
                    Some((t, h)) if at.saturating_sub(*t) < self.health_every => h.clone(),
                    _ => {
                        let h = (self.smart)(&name);
                        self.health.insert(name.clone(), (at, h.clone()));
                        h
                    }
                };
                Drive {
                    model: read_trim(&block.join("device/model"))
                        .filter(|m| !m.is_empty())
                        .map(Into::into),
                    temperature: drive_temperature(&block),
                    read,
                    write,
                    health,
                    name,
                }
            })
            .collect()
    }

    /// RAPL power from energy counters. Recent kernels let only root read `energy_uj`.
    fn powercap(&mut self, at: Duration) -> Vec<Sensor> {
        let Ok(zones) = fs::read_dir(self.sys.join("class/powercap")) else {
            return Vec::new();
        };
        let mut zones: Vec<PathBuf> = zones
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("energy_uj").exists())
            .collect();
        zones.sort();
        zones
            .into_iter()
            .map(|zone| {
                let name = read_trim(&zone.join("name")).unwrap_or_else(|| "zone".into());
                let id = zone.file_name().unwrap_or_default().to_string_lossy();
                let value = match fs::read_to_string(zone.join("energy_uj")) {
                    Err(e) => io_reading(&e),
                    Ok(t) => match t.trim().parse::<u64>() {
                        Err(e) => Reading::Error(e.to_string().into()),
                        Ok(uj) => {
                            let prev = self.prev_energy.insert(zone.clone(), (uj, at));
                            // A wrapped counter reads as a reset: unavailable for one interval.
                            match rate(prev, uj, at) {
                                Reading::Value(uw) => Reading::Value(uw / 1e6),
                                other => other,
                            }
                        }
                    },
                };
                Sensor {
                    chip: "powercap".into(),
                    label: format!("{name} ({id})").into(),
                    kind: SensorKind::Power,
                    value,
                }
            })
            .collect()
    }
}

// sysfs fixture paths contain ':' (invalid on Windows); the reader runs on Linux only.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!("load-scope-hw-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let w = |p: &str, v: &str| {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v).unwrap();
        };
        w("sys/class/hwmon/hwmon0/name", "coretemp\n");
        w("sys/class/hwmon/hwmon0/temp1_input", "45000\n");
        w("sys/class/hwmon/hwmon0/temp1_label", "Package id 0\n");
        w("sys/class/hwmon/hwmon0/temp2_input", "41500\n");
        w("sys/class/hwmon/hwmon1/name", "it87\n");
        w("sys/class/hwmon/hwmon1/fan1_input", "1200\n");
        w("sys/class/hwmon/hwmon1/power1_input", "15500000\n");
        w("sys/class/hwmon/hwmon1/power1_average", "15000000\n");
        w("sys/block/nvme0n1/device/model", "FAST SSD   \n");
        w("sys/block/nvme0n1/device/hwmon3/temp1_input", "38850\n");
        w("sys/block/sda/device/model", "\n");
        w("sys/block/loop0/size", "0\n");
        w("sys/class/powercap/intel-rapl:0/name", "package-0\n");
        w("sys/class/powercap/intel-rapl:0/energy_uj", "1000000\n");
        w(
            "proc/diskstats",
            " 259 0 nvme0n1 10 0 100 0 5 0 50 0 0 0 0\n 8 0 sda 1 0 8 0 0 0 0 0 0 0 0\n 7 0 loop0 1 0 2 0 0 0 0 0 0 0 0\n",
        );
        root
    }

    #[test]
    fn reads_drives_sensors_and_rates_from_sysfs() {
        let root = tree();
        let mut r = HardwareReader::new(root.join("sys"), root.join("proc"), |d| {
            if d == "sda" {
                Reading::Denied
            } else {
                Reading::Value(Health::Passed)
            }
        });
        let first = r.read(Duration::from_secs(10));
        let names: Vec<&str> = first.drives.iter().map(|d| &*d.name).collect();
        assert_eq!(names, ["nvme0n1", "sda"], "loop devices are not drives");
        let nvme = &first.drives[0];
        assert_eq!(nvme.model.as_deref(), Some("FAST SSD"));
        assert_eq!(nvme.temperature, Reading::Value(38.85));
        assert_eq!(
            nvme.read,
            Reading::Unavailable,
            "no rate before a second read"
        );
        assert_eq!(nvme.health, Reading::Value(Health::Passed));
        let sda = &first.drives[1];
        assert_eq!(sda.model, None);
        assert_eq!(sda.temperature, Reading::Unavailable);
        assert_eq!(sda.health, Reading::Denied);

        let s = |label: &str| {
            first
                .sensors
                .iter()
                .find(|s| &*s.label == label)
                .unwrap()
                .clone()
        };
        assert_eq!(s("Package id 0").value, Reading::Value(45.0));
        assert_eq!(s("temp2").value, Reading::Value(41.5));
        assert_eq!(s("fan1").kind, SensorKind::Fan);
        assert_eq!(s("power1").value, Reading::Value(15.5), "_input preferred");
        assert_eq!(
            first
                .sensors
                .iter()
                .filter(|s| &*s.label == "power1")
                .count(),
            1,
            "one value per channel"
        );
        assert_eq!(s("package-0 (intel-rapl:0)").value, Reading::Unavailable);

        fs::write(
            root.join("proc/diskstats"),
            " 259 0 nvme0n1 20 0 300 0 5 0 50 0 0 0 0\n 8 0 sda 1 0 8 0 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        fs::write(
            root.join("sys/class/powercap/intel-rapl:0/energy_uj"),
            "11000000\n",
        )
        .unwrap();
        let second = r.read(Duration::from_secs(12));
        assert_eq!(second.drives[0].read, Reading::Value(200.0 * 512.0 / 2.0));
        assert_eq!(second.drives[0].write, Reading::Value(0.0));
        let pkg = second
            .sensors
            .iter()
            .find(|s| s.chip.as_ref() == "powercap")
            .unwrap();
        assert_eq!(pkg.value, Reading::Value(5.0), "10 J over 2 s");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn absent_sources_are_empty_not_zero() {
        let none = std::env::temp_dir().join("load-scope-hw-none-does-not-exist");
        let mut r = HardwareReader::new(none.join("sys"), none.join("proc"), |_| {
            Reading::Unavailable
        });
        assert_eq!(r.read(Duration::ZERO), Hardware::default());
    }

    #[test]
    fn smartctl_output() {
        assert_eq!(
            parse_smartctl(r#"{"smart_status":{"passed":true}}"#),
            Reading::Value(Health::Passed)
        );
        assert_eq!(
            parse_smartctl(r#"{"smart_status":{"passed":false}}"#),
            Reading::Value(Health::Failed)
        );
        let denied = r#"{"smartctl":{"messages":[{"string":"Smartctl open device: /dev/nvme0 failed: Permission denied","severity":"error"}],"exit_status":2}}"#;
        assert_eq!(parse_smartctl(denied), Reading::Denied);
        assert_eq!(
            parse_smartctl(r#"{"smartctl":{"exit_status":1}}"#),
            Reading::Unavailable
        );
        assert!(matches!(parse_smartctl("not json"), Reading::Error(_)));
    }

    /// This machine: whatever exists is read; the first read reports no rates rather than zero.
    #[test]
    fn live_read_reports_no_rate_on_first_read() {
        let h = HardwareReader::default().read(Duration::from_secs(1));
        for d in &h.drives {
            assert_eq!(d.read, Reading::Unavailable, "{}", d.name);
        }
    }
}
