//! The text of a document, read where it is needed. Only a few lines of it are in
//! memory at a time.

use std::fs::File;
use std::hash::{DefaultHasher, Hasher};
use std::io::{Error, ErrorKind, Result};
use std::os::unix::fs::FileExt;

pub enum Text {
    File(File),
    #[cfg(test)]
    Memory(String),
}

impl Text {
    /// Fills the buffer from this position on, and says how much there was.
    fn read_at(&self, buffer: &mut [u8], at: u64) -> Result<usize> {
        match self {
            Text::File(file) => loop {
                match file.read_at(buffer, at) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    result => return result,
                }
            },
            #[cfg(test)]
            Text::Memory(text) => {
                let rest = text.as_bytes().get(at as usize..).unwrap_or(&[]);
                let length = rest.len().min(buffer.len());
                buffer[..length].copy_from_slice(&rest[..length]);
                Ok(length)
            }
        }
    }

    /// Gives each line from this position on, with its own position, and returns where the text ends.
    pub fn lines(&self, from: u64, mut each: impl FnMut(u64, &str)) -> Result<u64> {
        let (mut buffer, mut held, mut at) = (vec![0; 1 << 16], 0, from);
        loop {
            if held == buffer.len() {
                buffer.resize(held * 2, 0);
            }
            let read = self.read_at(&mut buffer[held..], at + held as u64)?;
            let seen = held + read;
            let whole = match buffer[..seen].iter().rposition(|byte| *byte == b'\n') {
                _ if read == 0 => seen,
                Some(last) => last + 1,
                None => 0,
            };
            let lines = std::str::from_utf8(&buffer[..whole]).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
            for line in lines.split_inclusive('\n') {
                each(at, line.trim_end_matches(['\n', '\r']));
                at += line.len() as u64;
            }
            if read == 0 {
                return Ok(at);
            }
            buffer.copy_within(whole..seen, 0);
            held = seen - whole;
        }
    }

    /// The line that starts here.
    pub fn line(&self, at: u64) -> Result<String> {
        let mut line = Vec::new();
        let mut buffer = [0; 256];
        loop {
            let read = self.read_at(&mut buffer, at + line.len() as u64)?;
            let end = buffer[..read].iter().position(|byte| *byte == b'\n');
            line.extend(&buffer[..end.unwrap_or(read)]);
            if end.is_some() || read == 0 {
                return String::from_utf8(line).map_err(|e| Error::new(ErrorKind::InvalidData, e));
            }
        }
    }

    /// The word that starts here.
    pub fn word(&self, at: u64) -> Result<String> {
        Ok(self.line(at)?.split([' ', '\t', '"', '\r']).next().unwrap_or("").to_string())
    }

    /// A hash of the first `length` bytes, and the last one of them.
    pub fn hash(&self, length: u64) -> Result<(u64, Option<u8>)> {
        let (mut hasher, mut buffer, mut at, mut last) = (DefaultHasher::new(), vec![0; 1 << 16], 0, None);
        while at < length {
            let wanted = (length - at).min(buffer.len() as u64) as usize;
            let read = self.read_at(&mut buffer[..wanted], at)?;
            if read == 0 {
                break;
            }
            hasher.write(&buffer[..read]);
            last = Some(buffer[read - 1]);
            at += read as u64;
        }
        Ok((hasher.finish(), last))
    }
}
