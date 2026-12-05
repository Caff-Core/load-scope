//! Run captures (AC-007): zstd-compressed JSON Lines. A `header` line, then `sample` lines,
//! then an `end` line once the command finished. Missing values stay explicit [`Reading`]s.

use monitor_core::Reading;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
};

/// Bump on any incompatible change; readers refuse newer schemas.
/// 2: `marker` lines.
pub const SCHEMA: u32 = 2;
/// Environment variable naming the file `load-scope mark` appends phase markers to.
pub const MARKS_ENV: &str = "LOAD_SCOPE_MARKS";
pub const EXTENSION: &str = "jsonl.zst";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub schema: u32,
    pub app_version: String,
    pub started_unix_ms: u64,
    pub command: Vec<String>,
    pub cwd: String,
    pub git: Option<Git>,
    pub host: Host,
    pub coverage: Coverage,
    pub sample_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Git {
    pub commit: String,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub hostname: Option<String>,
    pub kernel: Option<String>,
    pub logical_cpus: u32,
}

/// How the workload was measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Coverage {
    /// Its own cgroup v2: every process the workload started is counted.
    Cgroup,
    /// Polling the process tree: children that start and exit between samples are missed.
    Polling,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Since command start.
    pub t_ms: u64,
    pub host_cpu: Reading<f32>,
    pub per_cpu: Vec<Reading<f32>>,
    pub memory_used: Reading<u64>,
    pub disk_read: Reading<f64>,
    pub disk_write: Reading<f64>,
    pub net_read: Reading<f64>,
    pub net_write: Reading<f64>,
    pub workload: Workload,
    /// Busiest workload processes observed at this sample, highest CPU first. Short-lived
    /// workers appear only if a sample saw them. Absent in older captures.
    #[serde(default)]
    pub top: Vec<Contributor>,
}

/// One observed workload process. An observation, not a full attribution.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contributor {
    pub pid: u32,
    pub name: String,
    /// Since the previous sample; unavailable for a process first seen now.
    pub cpu_percent: Reading<f32>,
    pub memory_bytes: u64,
}

/// The recorded command and everything it started, as far as [`Coverage`] allows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workload {
    /// 100% per logical processor.
    pub cpu_percent: Reading<f32>,
    pub memory_bytes: Reading<u64>,
    pub disk_read: Reading<f64>,
    pub disk_write: Reading<f64>,
    pub processes: Reading<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct End {
    pub elapsed_ms: u64,
    pub exit: Exit,
    pub cpu_time_ms: Reading<u64>,
    pub peak_memory_bytes: Reading<u64>,
    /// What the peak counts, e.g. charged memory including file cache.
    pub peak_memory_note: String,
    pub disk_read_bytes: Reading<u64>,
    pub disk_write_bytes: Reading<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Exit {
    Code(i32),
    Signal(i32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Line {
    Header(Header),
    Sample(Sample),
    Marker(Marker),
    End(End),
}

/// A named phase starting at `t_ms` after command start, from `load-scope mark`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub t_ms: u64,
    pub name: String,
}

/// Streams a capture. Each line is flushed, so a crashed recorder leaves a readable prefix.
pub struct Writer {
    out: zstd::Encoder<'static, BufWriter<File>>,
}

impl Writer {
    pub fn create(path: &Path, header: &Header) -> io::Result<Self> {
        let out = zstd::Encoder::new(BufWriter::new(File::create_new(path)?), 3)?;
        let mut w = Self { out };
        w.write(&Line::Header(header.clone()))?;
        Ok(w)
    }

    pub fn sample(&mut self, sample: &Sample) -> io::Result<()> {
        self.write(&Line::Sample(sample.clone()))
    }

    pub fn marker(&mut self, marker: &Marker) -> io::Result<()> {
        self.write(&Line::Marker(marker.clone()))
    }

    /// Writes the end line and closes the zstd frame.
    pub fn finish(mut self, end: &End) -> io::Result<()> {
        self.write(&Line::End(end.clone()))?;
        self.out.finish()?.flush()
    }

    fn write(&mut self, line: &Line) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, line)?;
        self.out.write_all(b"\n")?;
        self.out.flush()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    pub header: Header,
    pub samples: Vec<Sample>,
    /// Phase markers in time order.
    pub markers: Vec<Marker>,
    /// `None` when the recorder stopped before the command finished (crash, kill, full disk).
    pub end: Option<End>,
}

#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    NotCapture(String),
    NewerSchema(u32),
    Line { line: usize, error: String },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "cannot read capture: {e}"),
            ReadError::NotCapture(why) => write!(f, "not a load-scope capture: {why}"),
            ReadError::NewerSchema(v) => write!(
                f,
                "capture schema {v} is newer than this version supports ({SCHEMA}); update load-scope"
            ),
            ReadError::Line { line, error } => write!(f, "corrupt capture at line {line}: {error}"),
        }
    }
}

impl std::error::Error for ReadError {}

pub fn read(path: &Path) -> Result<Capture, ReadError> {
    let file = File::open(path).map_err(ReadError::Io)?;
    let decoder = zstd::Decoder::new(file).map_err(ReadError::Io)?;
    // A truncated stream ends in a decode error or a partial last line: keep the prefix.
    let lines: Vec<String> = BufReader::new(decoder)
        .lines()
        .map_while(Result::ok)
        .collect();
    let mut lines = lines.iter().enumerate();
    let (_, first) = lines
        .next()
        .ok_or_else(|| ReadError::NotCapture("empty or not zstd".into()))?;

    #[derive(Deserialize)]
    struct Version {
        kind: String,
        schema: u32,
    }
    let v: Version =
        serde_json::from_str(first).map_err(|e| ReadError::NotCapture(e.to_string()))?;
    if v.kind != "header" {
        return Err(ReadError::NotCapture("first line is not a header".into()));
    }
    if v.schema > SCHEMA {
        return Err(ReadError::NewerSchema(v.schema));
    }
    let Ok(Line::Header(header)) = serde_json::from_str(first) else {
        return Err(ReadError::NotCapture("unreadable header".into()));
    };

    let total = lines.len() + 1;
    let mut capture = Capture {
        header,
        samples: Vec::new(),
        markers: Vec::new(),
        end: None,
    };
    for (i, text) in lines {
        match serde_json::from_str(text) {
            Ok(Line::Sample(s)) if capture.end.is_none() => capture.samples.push(s),
            Ok(Line::Marker(m)) if capture.end.is_none() => capture.markers.push(m),
            Ok(Line::End(e)) if capture.end.is_none() => capture.end = Some(e),
            Ok(_) => {
                return Err(ReadError::Line {
                    line: i + 1,
                    error: "unexpected line after end or second header".into(),
                });
            }
            // Only the last line may be cut off.
            Err(_) if i + 1 == total => break,
            Err(e) => {
                return Err(ReadError::Line {
                    line: i + 1,
                    error: e.to_string(),
                });
            }
        }
    }
    capture.markers.sort_by_key(|m| m.t_ms);
    Ok(capture)
}

/// The phase running at `t`: the last marker at or before it.
pub fn phase_at(markers: &[Marker], t_ms: u64) -> Option<&Marker> {
    markers.iter().rev().find(|m| m.t_ms <= t_ms)
}

pub mod export;
#[cfg(target_os = "linux")]
pub mod record;
#[cfg(test)]
mod tests;
