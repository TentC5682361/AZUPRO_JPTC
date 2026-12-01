//! Python's csv.reader(strict=True) rejects bad quoting that the csv crate accepts.
//! Check that grammar while the csv reader streams and validates the actual fields.
use std::io::{self, Read};
#[derive(Clone, Copy, PartialEq)]
enum State {
    Record,
    Field,
    Unquoted,
    Quoted,
    AfterQuote,
}
pub(super) struct CheckedCsv<R> {
    pub inner: R,
    state: State,
    after_cr: bool,
}
impl<R: Read> CheckedCsv<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            state: State::Record,
            after_cr: false,
        }
    }
    fn byte(&mut self, b: u8) -> io::Result<()> {
        use State::*;
        if self.after_cr {
            self.after_cr = false;
            if b == b'\n' {
                return Ok(());
            }
        }
        if self.state != Quoted && matches!(b, b'\r' | b'\n') {
            if self.state == Record {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "資源包包含空白文字列。",
                ));
            }
            self.state = Record;
            self.after_cr = b == b'\r';
            return Ok(());
        }
        self.state = match (self.state, b) {
            (Record | Field, b'"') => Quoted,
            (Quoted, b'"') => AfterQuote,
            (Quoted, _) => Quoted,
            (AfterQuote, b'"') => Quoted,
            (_, b',') => Field,
            (AfterQuote, _) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "資源包 CSV 引號不完整。",
                ))
            }
            _ => Unquoted,
        };
        Ok(())
    }
}
impl<R: Read> Read for CheckedCsv<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.inner.read(buf)?;
        for &b in &buf[..n] {
            self.byte(b)?;
        }
        if n == 0 && self.state == State::Quoted {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "資源包 CSV 引號不完整。",
            ));
        }
        Ok(n)
    }
}
