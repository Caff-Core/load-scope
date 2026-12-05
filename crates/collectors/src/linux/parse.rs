//! Parsers for /proc text formats. Pure functions over strings so they are testable anywhere.

use std::collections::HashMap;

/// Cumulative (busy, total) CPU ticks.
pub type Ticks = (u64, u64);

/// `/proc/stat` cpu lines as cumulative ticks: aggregate first, then per CPU.
pub fn cpu_ticks(stat: &str) -> (Option<Ticks>, Vec<Ticks>) {
    let mut total = None;
    let mut per_cpu = Vec::new();
    for line in stat.lines().filter(|l| l.starts_with("cpu")) {
        let mut fields = line.split_ascii_whitespace();
        let name = fields.next().unwrap_or_default();
        // user nice system idle iowait irq softirq steal; guest time is already in user/nice.
        let v: Vec<u64> = fields.take(8).filter_map(|f| f.parse().ok()).collect();
        if v.len() < 5 {
            continue;
        }
        let all: u64 = v.iter().sum();
        let idle = v[3] + v[4];
        let pair = (all - idle, all);
        if name == "cpu" {
            total = Some(pair);
        } else {
            per_cpu.push(pair);
        }
    }
    (total, per_cpu)
}

/// `/proc/meminfo` values in bytes, keyed by field name.
pub fn meminfo(text: &str) -> HashMap<&str, u64> {
    text.lines()
        .filter_map(|l| {
            let (k, rest) = l.split_once(':')?;
            let mut parts = rest.split_ascii_whitespace();
            let v: u64 = parts.next()?.parse().ok()?;
            let scale = if parts.next() == Some("kB") { 1024 } else { 1 };
            Some((k, v * scale))
        })
        .collect()
}

/// PSI "some avg10" from `/proc/pressure/*`.
pub fn psi_some_avg10(text: &str) -> Option<f32> {
    text.lines()
        .find(|l| l.starts_with("some "))?
        .split_ascii_whitespace()
        .find_map(|f| f.strip_prefix("avg10=")?.parse().ok())
}

/// `/proc/diskstats` totals in bytes (read, written) for devices accepted by `include`.
pub fn diskstats(text: &str, include: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_ascii_whitespace().collect();
            // major minor name reads merged sectors_read ms writes merged sectors_written ...
            if f.len() < 10 || !include(f[2]) {
                return None;
            }
            Some((
                f[5].parse::<u64>().ok()? * 512,
                f[9].parse::<u64>().ok()? * 512,
            ))
        })
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// `/proc/net/dev` totals in bytes (received, transmitted) for interfaces accepted by `include`.
pub fn net_dev(text: &str, include: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            if !include(name.trim()) {
                return None;
            }
            let f: Vec<u64> = rest
                .split_ascii_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            Some((*f.first()?, *f.get(8)?))
        })
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Fields of `/proc/<pid>/stat` that the process table needs.
#[derive(Debug, PartialEq, Eq)]
pub struct PidStat {
    pub comm: String,
    /// `R`, `S`, `D`, `T` (stopped), `t` (traced), `Z`, ...
    pub state: char,
    /// -20 (first) to 19 (last).
    pub nice: i8,
    pub ppid: u32,
    pub cpu_ticks: u64,
    /// CPU ticks of children this process has waited for (cutime + cstime).
    pub child_cpu_ticks: u64,
    pub start_ticks: u64,
    pub rss_pages: u64,
}

pub fn pid_stat(text: &str) -> Option<PidStat> {
    // comm may contain spaces and parentheses; it ends at the last ')'.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_string();
    let f: Vec<&str> = text.get(close + 2..)?.split_ascii_whitespace().collect();
    // After comm, field 3 (state) is index 0: utime=14, stime=15, starttime=22, rss=24.
    let at = |n: usize| f.get(n - 3)?.parse::<u64>().ok();
    Some(PidStat {
        comm,
        state: f.first()?.chars().next()?,
        nice: f.get(19 - 3)?.parse().ok()?,
        ppid: at(4)? as u32,
        cpu_ticks: at(14)? + at(15)?,
        child_cpu_ticks: at(16)? + at(17)?,
        start_ticks: at(22)?,
        rss_pages: at(24)?,
    })
}

/// Storage bytes (read_bytes, write_bytes) from `/proc/<pid>/io`.
pub fn pid_io(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.trim().parse::<u64>().ok())
    };
    Some((field("read_bytes:")?, field("write_bytes:")?))
}

/// NUL-separated `/proc/<pid>/cmdline` as a display string.
pub fn cmdline(raw: &[u8]) -> String {
    raw.split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Real UID from `/proc/<pid>/status`.
pub fn status_uid(text: &str) -> Option<u32> {
    text.lines()
        .find(|l| l.starts_with("Uid:"))?
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// uid → user name from `/etc/passwd`.
pub fn passwd(text: &str) -> HashMap<u32, String> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            let uid = f.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_stat() {
        let text = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 60 0 20 400 20 0 0 0 0 0\ncpu1 40 0 30 400 30 0 0 0 0 0\nintr 1 2\n";
        let (total, per) = cpu_ticks(text);
        assert_eq!(total, Some((150, 1000)));
        assert_eq!(per, [(80, 500), (70, 500)]);
    }

    #[test]
    fn meminfo_and_psi() {
        let m = meminfo(
            "MemTotal:       16000 kB\nMemAvailable:    4000 kB\nHugePages_Total:       0\n",
        );
        assert_eq!(m["MemTotal"], 16000 * 1024);
        assert_eq!(m["HugePages_Total"], 0);
        let psi = "some avg10=1.50 avg60=0.11 avg300=0.07 total=157\nfull avg10=0.00 avg60=0 avg300=0 total=1\n";
        assert_eq!(psi_some_avg10(psi), Some(1.5));
    }

    #[test]
    fn diskstats_excludes_rejected_devices() {
        let text = "   8       0 sda 100 0 2000 0 50 0 4000 0 0 0 0\n   8       1 sda1 90 0 1900 0 40 0 3900 0 0 0 0\n   7       0 loop0 5 0 10 0 0 0 0 0 0 0 0\n";
        assert_eq!(diskstats(text, |d| d == "sda"), (2000 * 512, 4000 * 512));
    }

    #[test]
    fn net_dev_excludes_rejected_interfaces() {
        let text = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes ...\n    lo: 500 5 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n  eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        assert_eq!(net_dev(text, |i| i != "lo"), (1000, 2000));
    }

    #[test]
    fn pid_stat_handles_odd_comm() {
        let text = "1234 (my (odd) proc) S 1 1234 1234 0 -1 4194560 100 0 0 0 7 3 4 2 20 0 1 0 98765 1000000 250 18446744073709551615";
        let text = text.replace(" 20 0 1 0 98765", " 25 5 1 0 98765");
        assert_eq!(
            pid_stat(&text),
            Some(PidStat {
                comm: "my (odd) proc".into(),
                state: 'S',
                nice: 5,
                ppid: 1,
                cpu_ticks: 10,
                child_cpu_ticks: 6,
                start_ticks: 98765,
                rss_pages: 250
            })
        );
        assert_eq!(pid_stat("garbage"), None);
    }

    #[test]
    fn io_and_cmdline() {
        let io = "rchar: 10\nwchar: 20\nsyscr: 1\nsyscw: 1\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 0\n";
        assert_eq!(pid_io(io), Some((4096, 8192)));
        assert_eq!(
            cmdline(b"uvicorn\0app:main\0--port\08000\0"),
            "uvicorn app:main --port 8000"
        );
    }

    #[test]
    fn uid_and_passwd() {
        assert_eq!(
            status_uid("Name:\tbash\nUid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        let p = passwd("root:x:0:0:root:/root:/bin/bash\ndev:x:1000:1000::/home/dev:/bin/zsh\n");
        assert_eq!(p[&1000], "dev");
    }
}
