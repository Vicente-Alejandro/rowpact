//! Streaming format readers for bounded-memory validation.

pub mod chunked;
pub mod csv_stream;
pub mod jsonl_stream;
#[cfg(feature = "parquet")]
pub mod parquet_stream;

use std::io::{self, Read};

/// Lightweight `Read` adapter counting exact bytes consumed from a stream.
pub(crate) struct CountingReader<R> {
    inner: R,
    bytes_read: u64,
}

impl<R> CountingReader<R> {
    pub(crate) const fn new(inner: R) -> Self {
        Self {
            inner,
            bytes_read: 0,
        }
    }

    pub(crate) const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read += n as u64;
        Ok(n)
    }
}
