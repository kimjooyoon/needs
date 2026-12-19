//! A document in a file. Documents only grow, so what was read before is kept,
//! and only the new lines are parsed.

use std::fs;
use std::io::Write;
use std::time::SystemTime;

use crate::lang::Document;

#[derive(Default)]
pub struct Store {
    file: String,
    /// The length and the time of the file that `text` is from.
    stamp: Option<(u64, SystemTime)>,
    text: String,
    document: Document,
    lines: usize,
}

impl Store {
    pub fn new(file: &str) -> Self {
        Store { file: file.into(), ..Store::default() }
    }

    /// The document as the file has it now.
    pub fn read(&mut self) -> Result<&Document, String> {
        let failed = |e: std::io::Error| format!("{}: {e}", self.file);
        // (from before the text is read, so that what is written meanwhile gives another stamp)
        let file = fs::metadata(&self.file).map_err(failed)?;
        let stamp = Some((file.len(), file.modified().map_err(failed)?));
        if self.stamp != stamp {
            let text = fs::read_to_string(&self.file).map_err(failed)?;
            self.take(text)?;
            self.stamp = stamp;
        }
        Ok(&self.document)
    }

    /// Goes on from what was read before, if the file still starts with it.
    fn take(&mut self, text: String) -> Result<(), String> {
        let whole_lines = self.text.is_empty() || self.text.ends_with('\n');
        if !(whole_lines && text.starts_with(&self.text)) {
            *self = Store::new(&self.file);
        }
        let mut errors = Vec::new();
        for line in text[self.text.len()..].lines() {
            self.lines += 1;
            if let Err(error) = self.document.add(self.lines, line) {
                errors.push(format!("line {}: {error}", self.lines));
            }
        }
        if errors.is_empty() {
            self.text = text;
            return Ok(());
        }
        *self = Store::new(&self.file);
        Err(errors.join("\n"))
    }

    /// Adds a statement to the file, if the document stays right with it.
    pub fn add(&mut self, line: &str) -> Result<(), String> {
        if line.contains(['\n', '\r']) {
            return Err("one statement is one line".into());
        }
        let failed = |e: std::io::Error| format!("{}: {e}", self.file);
        let mut open = fs::OpenOptions::new().read(true).append(true).create(true).open(&self.file).map_err(failed)?;
        // Two agents may write at once. The second waits, then checks against what the first wrote.
        open.lock().map_err(failed)?;
        self.read()?;
        // (the next read takes the line in, like one that somebody else wrote)
        self.document.check(line)?;
        let gap = if self.text.is_empty() || self.text.ends_with('\n') { "" } else { "\n" };
        open.write_all(format!("{gap}{line}\n").as_bytes()).map_err(|e| format!("{}: {e}", self.file))
    }
}
