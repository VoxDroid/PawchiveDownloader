//! The parts of a split archive read as one file.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

/// What an archive is read from.
pub(super) trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

enum Piece {
    /// The first `len` bytes of a file.
    File(fs::File, u64),
    Bytes(Vec<u8>),
}

impl Piece {
    fn len(&self) -> u64 {
        match self {
            Piece::File(_, len) => *len,
            Piece::Bytes(bytes) => bytes.len() as u64,
        }
    }
}

/// Pieces one after the other.
#[derive(Default)]
pub(super) struct Joined {
    pieces: Vec<Piece>,
    at: u64,
}

impl Joined {
    pub(super) fn of(files: &[PathBuf]) -> io::Result<Joined> {
        let mut joined = Joined::default();
        for path in files {
            let file = fs::File::open(path)?;
            let len = file.metadata().map_or(0, |m| m.len());
            joined.pieces.push(Piece::File(file, len));
        }
        Ok(joined)
    }

    /// Keeps the first `len` bytes of the files.
    pub(super) fn cut(&mut self, len: u64) {
        let mut left = len;
        for piece in &mut self.pieces {
            if let Piece::File(_, len) = piece {
                *len = (*len).min(left);
                left -= *len;
            }
        }
    }

    pub(super) fn add_bytes(&mut self, bytes: Vec<u8>) {
        self.pieces.push(Piece::Bytes(bytes));
    }

    pub(super) fn len(&self) -> u64 {
        self.pieces.iter().map(Piece::len).sum()
    }
}

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut start = 0;
        for piece in &mut self.pieces {
            let end = start + piece.len();
            if self.at < end {
                let within = self.at - start;
                let most = usize::try_from(end - self.at).unwrap_or(usize::MAX);
                let most = buf.len().min(most);
                let read = match piece {
                    Piece::File(file, _) => file
                        .seek(SeekFrom::Start(within))
                        .and_then(|_| file.read(&mut buf[..most])),
                    Piece::Bytes(bytes) => {
                        let from = within as usize;
                        buf[..most].copy_from_slice(&bytes[from..from + most]);
                        Ok(most)
                    }
                };
                return read.inspect(|read| self.at += *read as u64);
            }
            start = end;
        }
        Ok(0)
    }
}

impl Seek for Joined {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::other("seek before the start"))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_read_as_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|n| dir.path().join(n));
        fs::write(&a, "hello").unwrap();
        fs::write(&b, "world!").unwrap();
        let mut joined = Joined::of(&[a.clone(), b]).unwrap();
        joined.add_bytes(b"end".to_vec());
        assert_eq!(joined.len(), 14);
        let mut text = String::new();
        joined.read_to_string(&mut text).unwrap();
        assert_eq!(text, "helloworld!end");
        assert_eq!(joined.seek(SeekFrom::End(-5)).unwrap(), 9);
        assert_eq!(joined.seek(SeekFrom::Current(-6)).unwrap(), 3);
        let mut some = [0; 4];
        joined.read_exact(&mut some).unwrap();
        assert_eq!(&some, b"lowo");
        assert_eq!(joined.seek(SeekFrom::Start(99)).unwrap(), 99);
        assert_eq!(joined.read(&mut some).unwrap(), 0);
        assert!(joined.seek(SeekFrom::Current(-200)).is_err());
        assert!(Joined::of(&[a.join("none")]).is_err());
    }
}
