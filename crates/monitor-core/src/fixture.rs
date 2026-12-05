//! Deterministic synthetic host for replay, UI development and stress tests.
//! The same spec, sequence number and time always produce the same snapshot.

use crate::snapshot::{
    CpuSample, HostSnapshot, IoSample, MemorySample, ProcessId, ProcessRow, Reading,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixtureSpec {
    pub seed: u64,
    pub logical_cpus: usize,
    pub processes: usize,
}

impl Default for FixtureSpec {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl FixtureSpec {
    pub const DEFAULT: Self = Self {
        seed: 1,
        logical_cpus: 16,
        processes: 400,
    };
    /// AC-004 heavy replay scenario.
    pub const STRESS: Self = Self {
        seed: 1,
        logical_cpus: 256,
        processes: 10_000,
    };
}

impl std::str::FromStr for FixtureSpec {
    type Err = String;

    /// `default`, `stress`, or `<logical cpus>x<processes>` such as `16x1000`.
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "default" => Ok(Self::DEFAULT),
            "stress" => Ok(Self::STRESS),
            _ => {
                let parsed = s.split_once('x').and_then(|(c, p)| {
                    Some(Self {
                        logical_cpus: c.parse().ok().filter(|&c| c > 0)?,
                        processes: p.parse().ok()?,
                        ..Self::DEFAULT
                    })
                });
                parsed.ok_or_else(|| {
                    format!("invalid fixture {s:?}: use default, stress or <cpus>x<processes>")
                })
            }
        }
    }
}

/// SplitMix64 finalizer: a stateless, well-mixed hash for deterministic noise.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn unit(seed: u64, a: u64, b: u64) -> f32 {
    (mix(seed ^ mix(a ^ mix(b))) >> 40) as f32 / (1u64 << 24) as f32
}

const NAMES: &[&str] = &[
    "cargo",
    "rustc",
    "rust-analyzer",
    "node",
    "python3",
    "postgres",
    "uvicorn",
    "firefox",
    "code",
    "bash",
    "zsh",
    "sshd",
    "systemd",
    "dockerd",
    "containerd",
    "nginx",
    "redis-server",
    "java",
    "go",
    "clang",
    "ld.lld",
    "make",
    "ninja",
    "pipewire",
    "gnome-shell",
];
const USERS: &[&str] = &["dev", "root", "postgres", "nobody"];

pub struct Fixture {
    spec: FixtureSpec,
    names: Vec<Arc<str>>,
    users: Vec<Arc<str>>,
}

impl Fixture {
    pub fn new(spec: FixtureSpec) -> Self {
        let names = (0..spec.processes)
            .map(|i| {
                let base = NAMES[(mix(spec.seed ^ i as u64) % NAMES.len() as u64) as usize];
                Arc::from(format!("{base}-{i}"))
            })
            .collect();
        Self {
            spec,
            names,
            users: USERS.iter().map(|u| Arc::from(*u)).collect(),
        }
    }

    pub fn spec(&self) -> FixtureSpec {
        self.spec
    }

    pub fn snapshot(&self, seq: u64, at: Duration) -> HostSnapshot {
        let s = self.spec.seed;
        let t = seq as f32;
        let per_cpu: Arc<[Reading<f32>]> = (0..self.spec.logical_cpus as u64)
            .map(|c| {
                // Every 16th processor carries a sparse spike so the busiest-core view has work to do.
                let spike = c % 16 == 7 && (seq + c) % 20 < 3;
                let base = 5.0 + 30.0 * unit(s, c, u64::MAX);
                let wave = 20.0 * (t * (0.05 + 0.1 * unit(s, c, 1)) + 6.3 * unit(s, c, 2)).sin();
                let noise = 10.0 * unit(s, c, seq);
                let load = if spike { 97.0 } else { base + wave + noise };
                Reading::Value(load.clamp(0.0, 100.0))
            })
            .collect();
        let values: Vec<f32> = per_cpu.iter().filter_map(Reading::value).collect();
        let total = values.iter().sum::<f32>() / values.len().max(1) as f32;

        let processes = (0..self.spec.processes)
            .map(|i| {
                let i64 = i as u64;
                // Staggered restarts: each process gets a new identity (and recycled pid) every 60 s of samples.
                let generation = (seq + i64 * 7) / 120;
                let busy = unit(s, i64, 3) < 0.05;
                let cpu = if busy {
                    150.0 * unit(s, i64, seq)
                } else {
                    2.0 * unit(s, i64, seq)
                };
                ProcessRow {
                    id: ProcessId {
                        pid: 1000 + i as u32,
                        start_ticks: mix(s ^ i64 ^ (generation << 32)) % 10_000_000,
                    },
                    name: self.names[i].clone(),
                    user: if i % 97 == 13 {
                        Reading::Denied
                    } else {
                        Reading::Value(self.users[(mix(s ^ i64) % 4) as usize].clone())
                    },
                    cpu_percent: Reading::Value(cpu),
                    memory_bytes: Reading::Value(
                        (1 << 20) + (mix(s ^ i64 ^ 9) % (512 << 20)) + (seq % 64) * 4096,
                    ),
                    disk_io: if i % 97 == 13 {
                        Reading::Denied
                    } else {
                        Reading::Value(if busy {
                            2e6 * unit(s, i64, seq ^ 5) as f64
                        } else {
                            0.0
                        })
                    },
                    // Fixtures have no real cgroups or working directories.
                    group: Reading::Unavailable,
                    // A shallow tree: eight children per parent.
                    parent: (i > 0).then(|| 1000 + (i as u32 - 1) / 8),
                }
            })
            .collect();

        let gib = 1u64 << 30;
        let wave = |k: u64| 0.5 + 0.5 * (t * 0.07 + k as f32).sin();
        HostSnapshot {
            seq,
            at,
            cpu: CpuSample {
                total_percent: Reading::Value(total),
                per_cpu_percent: per_cpu,
            },
            memory: MemorySample {
                total: Reading::Value(32 * gib),
                used: Reading::Value((8.0 + 6.0 * wave(1)) as u64 * gib),
                cached: Reading::Value(6 * gib),
                swap_total: Reading::Value(8 * gib),
                swap_used: Reading::Value(gib / 4),
                pressure: Reading::Value(3.0 * wave(2)),
            },
            disk: IoSample {
                read: Reading::Value(40e6 * wave(3) as f64),
                write: Reading::Value(15e6 * wave(4) as f64),
            },
            network: IoSample {
                read: Reading::Value(5e6 * wave(5) as f64),
                write: Reading::Value(1e6 * wave(6) as f64),
            },
            processes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixture_names() {
        assert_eq!("stress".parse(), Ok(FixtureSpec::STRESS));
        let spec: FixtureSpec = "8x1000".parse().unwrap();
        assert_eq!((spec.logical_cpus, spec.processes), (8, 1000));
        assert!("0x10".parse::<FixtureSpec>().is_err());
        assert!("lots".parse::<FixtureSpec>().is_err());
    }

    /// AC-004: generating the heavy scenario must fit well inside the 500 ms sample period.
    #[test]
    fn stress_snapshot_cost() {
        let f = Fixture::new(FixtureSpec::STRESS);
        let mut worst = Duration::ZERO;
        for seq in 0..10 {
            let t = std::time::Instant::now();
            let snap = f.snapshot(seq, Duration::ZERO);
            worst = worst.max(t.elapsed());
            assert_eq!(
                (snap.cpu.per_cpu_percent.len(), snap.processes.len()),
                (256, 10_000)
            );
        }
        println!("stress snapshot worst of 10: {worst:?}");
        if !cfg!(debug_assertions) {
            assert!(
                worst < Duration::from_millis(100),
                "stress snapshot took {worst:?}"
            );
        }
    }

    #[test]
    fn deterministic_for_same_inputs() {
        let a = Fixture::new(FixtureSpec::DEFAULT).snapshot(42, Duration::from_secs(21));
        let b = Fixture::new(FixtureSpec::DEFAULT).snapshot(42, Duration::from_secs(21));
        assert_eq!(a.cpu, b.cpu);
        assert_eq!(a.processes, b.processes);
    }

    #[test]
    fn values_stay_in_range_and_sized_to_spec() {
        let f = Fixture::new(FixtureSpec {
            seed: 7,
            logical_cpus: 64,
            processes: 500,
        });
        for seq in 0..200 {
            let snap = f.snapshot(seq, Duration::ZERO);
            assert_eq!(snap.cpu.per_cpu_percent.len(), 64);
            assert_eq!(snap.processes.len(), 500);
            let total = snap.cpu.total_percent.value().unwrap();
            assert!((0.0..=100.0).contains(&total));
            assert!(
                snap.cpu
                    .per_cpu_percent
                    .iter()
                    .all(|r| { r.value().is_some_and(|v| (0.0..=100.0).contains(&v)) })
            );
        }
    }

    #[test]
    fn sparse_spike_is_the_busiest_processor() {
        let f = Fixture::new(FixtureSpec::DEFAULT);
        // Processor 7 spikes when (seq + 7) % 20 < 3; at seq 13 that is 0.
        let (cpu, load) = f.snapshot(13, Duration::ZERO).cpu.busiest().unwrap();
        assert_eq!((cpu, load), (7, 97.0));
    }

    #[test]
    fn models_denied_fields_and_identity_changes() {
        let f = Fixture::new(FixtureSpec::DEFAULT);
        let early = f.snapshot(0, Duration::ZERO);
        assert!(early.processes.iter().any(|p| p.user == Reading::Denied));
        let later = f.snapshot(240, Duration::ZERO);
        let restarted = early
            .processes
            .iter()
            .zip(later.processes.iter())
            .filter(|(a, b)| a.id.pid == b.id.pid && a.id != b.id)
            .count();
        assert!(
            restarted > 0,
            "pids should be recycled with new start times"
        );
    }
}
