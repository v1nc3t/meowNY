use std::io::{Error, ErrorKind, Result, Write};
use std::time::{Duration, Instant};

/// How long a body or an answer may take before its speed counts.
const GRACE: Duration = Duration::from_secs(20);
/// The slowest a client may be after that, on average, in bytes a second.
const SLOWEST: u64 = 8 * 1024;

/// meowNY: ends a transfer that is kept slow on purpose. The socket's timeout alone allows a byte every 19 seconds, for ever.
pub struct Pace {
    start: Instant,
    bytes: u64,
}

impl Pace {
    pub fn new() -> Pace {
        Pace { start: Instant::now(), bytes: 0 }
    }

    /// Counts `n` more bytes; an error when the transfer is too slow.
    pub fn moved(&mut self, n: usize) -> Result<()> {
        self.bytes += n as u64;
        if self.too_slow(self.start.elapsed()) {
            return Err(Error::new(ErrorKind::TimedOut, "too slow"));
        }
        Ok(())
    }

    fn too_slow(&self, elapsed: Duration) -> bool {
        elapsed > GRACE + Duration::from_secs(self.bytes / SLOWEST)
    }
}

pub struct PacedWriter<W: Write> {
    inner: W,
    pace: Pace,
}

impl<W: Write> PacedWriter<W> {
    pub fn new(inner: W) -> PacedWriter<W> {
        PacedWriter { inner, pace: Pace::new() }
    }
}

impl<W: Write> Write for PacedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let n = self.inner.write(buf)?;
        self.pace.moved(n)?;
        Ok(n)
    }

    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_is_measured_over_the_whole_transfer() {
        let mut pace = Pace::new();
        assert!(!pace.too_slow(Duration::from_secs(20)));
        assert!(pace.too_slow(Duration::from_secs(21)));
        pace.moved(100 * SLOWEST as usize).unwrap();
        assert!(!pace.too_slow(Duration::from_secs(119)));
        assert!(pace.too_slow(Duration::from_secs(121)));
    }
}
