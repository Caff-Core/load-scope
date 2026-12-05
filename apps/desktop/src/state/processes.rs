//! Process list filtering and sorting. Pure functions so they run on a background thread.

use monitor_core::{ProcessRow, Reading};
use std::{cmp::Ordering, collections::HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcColumn {
    Pid,
    Name,
    User,
    Cpu,
    Memory,
    DiskIo,
    Group,
}

impl ProcColumn {
    pub const ALL: [ProcColumn; 7] = [
        ProcColumn::Pid,
        ProcColumn::Name,
        ProcColumn::User,
        ProcColumn::Cpu,
        ProcColumn::Memory,
        ProcColumn::DiskIo,
        ProcColumn::Group,
    ];

    pub fn title(self) -> &'static str {
        match self {
            ProcColumn::Pid => "PID",
            ProcColumn::Name => "Name",
            ProcColumn::User => "User",
            ProcColumn::Cpu => "CPU %",
            ProcColumn::Memory => "Memory",
            ProcColumn::DiskIo => "Disk I/O",
            ProcColumn::Group => "Group",
        }
    }

    pub fn numeric(self) -> bool {
        !matches!(
            self,
            ProcColumn::Name | ProcColumn::User | ProcColumn::Group
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessQuery {
    /// Case-insensitive match on name or user, or a PID prefix.
    pub filter: String,
    pub sort: ProcColumn,
    pub descending: bool,
    /// Children under their parent, siblings in sort order.
    pub tree: bool,
}

impl Default for ProcessQuery {
    fn default() -> Self {
        Self {
            filter: String::new(),
            sort: ProcColumn::Cpu,
            descending: true,
            tree: false,
        }
    }
}

fn matches(row: &ProcessRow, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    row.name.to_lowercase().contains(needle)
        || matches!(&row.user, Reading::Value(u) if u.to_lowercase().contains(needle))
        || row.id.pid.to_string().starts_with(needle)
        || matches!(&row.group, Reading::Value(g) if g.label.to_lowercase().contains(needle))
}

/// Orders present values; missing readings compare as `None` so callers can keep them last.
fn key_cmp(a: &ProcessRow, b: &ProcessRow, col: ProcColumn) -> Option<Ordering> {
    fn opt<T: PartialOrd>(a: Option<T>, b: Option<T>) -> Option<Ordering> {
        a?.partial_cmp(&b?)
    }
    match col {
        ProcColumn::Pid => Some(a.id.pid.cmp(&b.id.pid)),
        ProcColumn::Name => Some(a.name.cmp(&b.name)),
        ProcColumn::User => match (&a.user, &b.user) {
            (Reading::Value(x), Reading::Value(y)) => Some(x.cmp(y)),
            _ => None,
        },
        ProcColumn::Cpu => opt(a.cpu_percent.value(), b.cpu_percent.value()),
        ProcColumn::Memory => opt(a.memory_bytes.value(), b.memory_bytes.value()),
        ProcColumn::DiskIo => opt(a.disk_io.value(), b.disk_io.value()),
        ProcColumn::Group => match (&a.group, &b.group) {
            (Reading::Value(x), Reading::Value(y)) => Some(x.label.cmp(&y.label)),
            _ => None,
        },
    }
}

fn has_key(row: &ProcessRow, col: ProcColumn) -> bool {
    match col {
        ProcColumn::Pid | ProcColumn::Name => true,
        ProcColumn::User => matches!(row.user, Reading::Value(_)),
        ProcColumn::Cpu => row.cpu_percent.value().is_some(),
        ProcColumn::Memory => row.memory_bytes.value().is_some(),
        ProcColumn::DiskIo => row.disk_io.value().is_some(),
        ProcColumn::Group => matches!(row.group, Reading::Value(_)),
    }
}

/// Indices into `rows` that match the query, in display order. Rows missing the sort key
/// go last in either direction; ties break by PID.
pub fn arrange(rows: &[ProcessRow], q: &ProcessQuery) -> Vec<u32> {
    let needle = q.filter.trim().to_lowercase();
    let mut out: Vec<u32> = (0..rows.len() as u32)
        .filter(|&i| matches(&rows[i as usize], &needle))
        .collect();
    out.sort_by(|&i, &j| {
        let (a, b) = (&rows[i as usize], &rows[j as usize]);
        has_key(b, q.sort)
            .cmp(&has_key(a, q.sort))
            .then_with(|| {
                let o = key_cmp(a, b, q.sort).unwrap_or(Ordering::Equal);
                if q.descending { o.reverse() } else { o }
            })
            .then_with(|| a.id.pid.cmp(&b.id.pid))
    });
    out
}

/// Tree mode: display order and depth per shown row. Filtering keeps matches and their
/// ancestors; a process whose parent is not listed (or started later, so the PID was reused)
/// is a root.
pub fn arrange_tree(rows: &[ProcessRow], q: &ProcessQuery) -> (Vec<u32>, Vec<u16>) {
    let by_pid: HashMap<u32, u32> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.pid, i as u32))
        .collect();
    let parent = |i: u32| {
        let r = &rows[i as usize];
        let p = *by_pid.get(&r.parent?)?;
        (p != i && rows[p as usize].id.start_ticks <= r.id.start_ticks).then_some(p)
    };
    let needle = q.filter.trim().to_lowercase();
    let mut keep = vec![false; rows.len()];
    for i in 0..rows.len() as u32 {
        if matches(&rows[i as usize], &needle) {
            let mut at = Some(i);
            while let Some(x) = at.filter(|&x| !keep[x as usize]) {
                keep[x as usize] = true;
                at = parent(x);
            }
        }
    }
    // Every row in sort order, so each parent's children arrive already sorted.
    let unfiltered = ProcessQuery {
        filter: String::new(),
        ..q.clone()
    };
    let mut children = vec![Vec::new(); rows.len()];
    let mut roots = Vec::new();
    for i in arrange(rows, &unfiltered) {
        if keep[i as usize] {
            match parent(i) {
                Some(p) => children[p as usize].push(i),
                None => roots.push(i),
            }
        }
    }
    let (mut order, mut depth) = (Vec::new(), Vec::new());
    let mut seen = vec![false; rows.len()];
    let mut stack: Vec<(u32, u16)> = roots.iter().rev().map(|&i| (i, 0)).collect();
    while let Some((i, d)) = stack.pop() {
        if std::mem::replace(&mut seen[i as usize], true) {
            continue;
        }
        order.push(i);
        depth.push(d);
        stack.extend(children[i as usize].iter().rev().map(|&c| (c, d + 1)));
    }
    // Equal start times can form a parent cycle with no root; show those rows flat, never drop them.
    for i in 0..rows.len() as u32 {
        if keep[i as usize] && !seen[i as usize] {
            order.push(i);
            depth.push(0);
        }
    }
    (order, depth)
}

/// Display text for a cell; missing values name their reason.
pub fn cell_text(row: &ProcessRow, col: ProcColumn) -> String {
    fn missing<T>(r: &Reading<T>) -> &'static str {
        match r {
            Reading::Value(_) => "",
            Reading::Unavailable => "n/a",
            Reading::Denied => "denied",
            Reading::Stale => "stale",
            Reading::Error(_) => "error",
        }
    }
    match col {
        ProcColumn::Pid => row.id.pid.to_string(),
        ProcColumn::Name => row.name.to_string(),
        ProcColumn::User => match &row.user {
            Reading::Value(u) => u.to_string(),
            r => missing(r).into(),
        },
        ProcColumn::Cpu => match &row.cpu_percent {
            Reading::Value(v) => format!("{v:.1}"),
            r => missing(r).into(),
        },
        ProcColumn::Memory => match &row.memory_bytes {
            Reading::Value(v) => format!("{:.1} MiB", *v as f64 / (1024.0 * 1024.0)),
            r => missing(r).into(),
        },
        ProcColumn::DiskIo => match &row.disk_io {
            Reading::Value(v) => format!("{:.1} kB/s", v / 1e3),
            r => missing(r).into(),
        },
        ProcColumn::Group => match &row.group {
            Reading::Value(g) => g.label.to_string(),
            Reading::Unavailable => "unknown".into(),
            r => missing(r).into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::ProcessId;
    use std::sync::Arc;

    fn row(pid: u32, name: &str, user: Reading<Arc<str>>, cpu: Reading<f32>) -> ProcessRow {
        ProcessRow {
            id: ProcessId {
                pid,
                start_ticks: 1,
            },
            name: name.into(),
            user,
            cpu_percent: cpu,
            memory_bytes: Reading::Value(pid as u64 * 1024),
            disk_io: Reading::Unavailable,
            group: Reading::Unavailable,
            parent: None,
        }
    }

    fn rows() -> Vec<ProcessRow> {
        vec![
            row(
                10,
                "cargo",
                Reading::Value("dev".into()),
                Reading::Value(50.0),
            ),
            row(
                20,
                "postgres",
                Reading::Value("postgres".into()),
                Reading::Value(5.0),
            ),
            row(30, "secret", Reading::Denied, Reading::Denied),
            row(
                40,
                "Cargo-test",
                Reading::Value("dev".into()),
                Reading::Value(50.0),
            ),
        ]
    }

    /// Grouped rows sort by group label and match the filter by it; unknown groups go last
    /// and read "unknown", never an invented group.
    #[test]
    fn group_column_sorts_filters_and_names_unknown() {
        use monitor_core::{Group, GroupKind};
        let mut r = rows();
        let g = |label: &str| {
            Reading::Value(Group {
                kind: GroupKind::Project,
                label: label.into(),
                evidence: "test".into(),
            })
        };
        r[0].group = g("zeta");
        r[1].group = g("alpha");
        r[2].group = Reading::Denied;
        let q = ProcessQuery {
            sort: ProcColumn::Group,
            descending: false,
            ..Default::default()
        };
        assert_eq!(pids(&r, &arrange(&r, &q)), [20, 10, 30, 40]);
        assert_eq!(cell_text(&r[3], ProcColumn::Group), "unknown");
        assert_eq!(cell_text(&r[2], ProcColumn::Group), "denied");
        let q = ProcessQuery {
            filter: "alph".into(),
            ..Default::default()
        };
        assert_eq!(pids(&r, &arrange(&r, &q)), [20]);
    }

    /// Tree: children under parents with siblings sorted, reused PIDs not linked, a filter
    /// keeps ancestors of matches, and a parent cycle is shown rather than dropped.
    #[test]
    fn tree_orders_children_under_parents() {
        let mut r = rows(); // pids 10 cargo, 20 postgres, 30, 40
        let mut child = |pid: u32, name: &str, parent: u32, cpu: f32, start: u64| {
            let mut c = row(pid, name, Reading::Unavailable, Reading::Value(cpu));
            c.parent = Some(parent);
            c.id.start_ticks = start;
            r.push(c);
        };
        child(11, "rustc", 10, 1.0, 5);
        child(12, "rustc", 10, 9.0, 5);
        child(13, "ld", 12, 0.5, 6);
        child(14, "reused", 20, 0.1, 0); // started before its "parent": PID reuse
        let q = ProcessQuery {
            tree: true,
            ..Default::default()
        };
        let (order, depth) = arrange_tree(&r, &q);
        let shown: Vec<(u32, u16)> = order
            .iter()
            .zip(&depth)
            .map(|(&i, &d)| (r[i as usize].id.pid, d))
            .collect();
        assert_eq!(
            shown,
            [
                (10, 0),
                (12, 1),
                (13, 2),
                (11, 1),
                (40, 0),
                (20, 0),
                (14, 0),
                (30, 0)
            ]
        );

        let q = ProcessQuery {
            filter: "ld".into(),
            tree: true,
            ..Default::default()
        };
        let (order, depth) = arrange_tree(&r, &q);
        assert_eq!(pids(&r, &order), [10, 12, 13]);
        assert_eq!(depth, [0, 1, 2]);

        let n = r.len();
        r[n - 1].parent = Some(13);
        r[n - 1].id.start_ticks = 6;
        r[n - 2].parent = Some(14); // 13 <-> 14, equal start times
        let (order, _) = arrange_tree(
            &r,
            &ProcessQuery {
                tree: true,
                ..Default::default()
            },
        );
        assert_eq!(order.len(), r.len(), "no row dropped");
    }

    fn pids(rows: &[ProcessRow], order: &[u32]) -> Vec<u32> {
        order.iter().map(|&i| rows[i as usize].id.pid).collect()
    }

    #[test]
    fn default_sorts_cpu_descending_missing_last_ties_by_pid() {
        let r = rows();
        assert_eq!(
            pids(&r, &arrange(&r, &ProcessQuery::default())),
            [10, 40, 20, 30]
        );
        let asc = ProcessQuery {
            descending: false,
            ..Default::default()
        };
        assert_eq!(pids(&r, &arrange(&r, &asc)), [20, 10, 40, 30]);
    }

    #[test]
    fn filter_matches_name_user_or_pid_prefix_case_insensitively() {
        let r = rows();
        let q = |f: &str| ProcessQuery {
            filter: f.into(),
            sort: ProcColumn::Pid,
            descending: false,
            tree: false,
        };
        assert_eq!(pids(&r, &arrange(&r, &q("CARGO"))), [10, 40]);
        assert_eq!(pids(&r, &arrange(&r, &q("postgres"))), [20]);
        assert_eq!(pids(&r, &arrange(&r, &q("3"))), [30]);
        assert_eq!(pids(&r, &arrange(&r, &q("  "))), [10, 20, 30, 40]);
    }

    /// AC-004: search keystroke to committed order over 10,000 processes, p95 under 50 ms.
    /// Enforced in release builds; debug builds only report.
    #[test]
    fn stress_search_latency_p95() {
        use monitor_core::fixture::{Fixture, FixtureSpec};
        let snap = Fixture::new(FixtureSpec::STRESS).snapshot(0, std::time::Duration::ZERO);
        let typed = [
            "c", "ca", "car", "carg", "cargo", "cargo-1", "d", "de", "dev", "1", "12", "123", "ru",
            "rus", "rust", "node", "x",
        ];
        let mut times: Vec<std::time::Duration> = Vec::new();
        // Flat and tree mode share the budget.
        for tree in [false, true] {
            for sort in ProcColumn::ALL {
                for filter in typed {
                    let q = ProcessQuery {
                        filter: filter.into(),
                        sort,
                        descending: true,
                        tree,
                    };
                    let t = std::time::Instant::now();
                    if tree {
                        std::hint::black_box(arrange_tree(&snap.processes, &q));
                    } else {
                        std::hint::black_box(arrange(&snap.processes, &q));
                    }
                    times.push(t.elapsed());
                }
            }
        }
        times.sort();
        let p95 = times[times.len() * 95 / 100];
        println!(
            "stress search arrange p95 {p95:?} max {:?} over {} queries",
            times.last().unwrap(),
            times.len()
        );
        if !cfg!(debug_assertions) {
            assert!(p95 < std::time::Duration::from_millis(50), "p95 {p95:?}");
        }
    }

    #[test]
    fn missing_values_are_named_not_zero() {
        let r = rows();
        assert_eq!(cell_text(&r[2], ProcColumn::Cpu), "denied");
        assert_eq!(cell_text(&r[2], ProcColumn::User), "denied");
        assert_eq!(cell_text(&r[0], ProcColumn::Cpu), "50.0");
    }
}
