//! On-board recording: `record` buffers lines in memory. On the board the
//! hardware layer flushes these to the SD card; on the simulator they are
//! logged back when `record close` runs.

/// A named recording.
#[derive(Clone, Debug)]
pub struct DataLogger {
    pub name: String,
    pub lines: Vec<String>,
}

impl DataLogger {
    pub fn new(name: String) -> DataLogger {
        DataLogger { name, lines: Vec::new() }
    }

    /// Append one line.
    pub fn write(&mut self, line: &str) {
        self.lines.push(line.to_owned());
    }
}
