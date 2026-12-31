//! Makes shorter copies of samples.

use serde::{Deserialize, Serialize};

/// The part of a sample that is kept, in microseconds from the start of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Trim {
    pub start: u64,
    /// Can be after the end of the file.
    pub end: u64,
}

impl Trim {
    /// The least that a trim leaves.
    pub const SHORTEST: u64 = 1000;

    pub fn up_to(length: u64) -> Self {
        Self { start: 0, end: length }
    }

    /// From seconds, with something left between them.
    pub fn from_seconds(start: f64, end: f64) -> Self {
        let micros = |seconds: f64| (seconds.max(0.0) * 1e6).round() as u64;
        let start = micros(start);
        Self { start, end: micros(end).max(start + Self::SHORTEST) }
    }

    pub fn start_seconds(self) -> f64 {
        self.start as f64 / 1e6
    }

    pub fn end_seconds(self) -> f64 {
        self.end as f64 / 1e6
    }
}
