use std::io::Read;
use std::io::Result as IoResult;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::Pace;

/// A `Reader` that reads exactly the number of bytes from a sub-reader.
///
/// If the limit is reached, it returns EOF. When dropped it puts the number
/// of bytes that were not read in `unread`.
pub struct EqualReader<R>
where
    R: Read,
{
    reader: R,
    size: usize,
    unread: Arc<AtomicUsize>,
    pace: Pace,
}

impl<R> EqualReader<R>
where
    R: Read,
{
    pub fn new(reader: R, size: usize, unread: Arc<AtomicUsize>) -> EqualReader<R> {
        EqualReader {
            reader,
            size,
            unread,
            pace: Pace::new(),
        }
    }
}

impl<R> Read for EqualReader<R>
where
    R: Read,
{
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.size == 0 {
            return Ok(0);
        }

        let buf = if buf.len() < self.size {
            buf
        } else {
            &mut buf[..self.size]
        };

        match self.reader.read(buf) {
            Ok(len) => {
                self.size -= len;
                self.pace.moved(len)?;
                Ok(len)
            }
            err @ Err(_) => err,
        }
    }
}

impl<R> Drop for EqualReader<R>
where
    R: Read,
{
    // meowNY: the original read the unread rest here, on the thread that answered. Now the connection's own thread does
    // (`ClientConnection::skip_unread`), so a client that never sends its body holds no worker.
    fn drop(&mut self) {
        self.unread.store(self.size, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::EqualReader;
    use std::io::{Cursor, Read};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn test_limit() {
        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());
        let unread = Arc::new(AtomicUsize::new(0));
        let mut string = String::new();
        EqualReader::new(org_reader.by_ref(), 5, unread.clone())
            .read_to_string(&mut string)
            .unwrap();
        assert_eq!(string, "hello");
        assert_eq!(unread.load(Ordering::Acquire), 0);

        let mut string = String::new();
        org_reader.read_to_string(&mut string).unwrap();
        assert_eq!(string, " world");
    }

    #[test]
    fn test_not_enough() {
        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());
        let unread = Arc::new(AtomicUsize::new(0));
        let mut byte = [0];
        EqualReader::new(org_reader.by_ref(), 5, unread.clone())
            .read_exact(&mut byte)
            .unwrap();
        assert_eq!(byte[0], b'h');
        assert_eq!(unread.load(Ordering::Acquire), 4);
    }
}
