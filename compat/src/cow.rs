//! File contents in RAM. Copying them costs a pointer per 16 KiB: the copies
//! share the bytes until one of them is written to.
use alloc::{sync::Arc, vec, vec::Vec};

const CHUNK: usize = 0x4000;

#[derive(Clone, Default)]
pub struct Contents {
    /// All `CHUNK` bytes long. Whatever lies past `len` is zero.
    chunks: Vec<Arc<Vec<u8>>>,
    len: usize,
}

impl Contents {
    pub const fn new() -> Self {
        Self { chunks: Vec::new(), len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn resize(&mut self, len: usize) {
        self.chunks.resize_with(len.div_ceil(CHUNK), || Arc::new(vec![0; CHUNK]));
        let kept = len % CHUNK;
        if len < self.len && kept != 0 {
            Arc::make_mut(self.chunks.last_mut().unwrap())[kept..].fill(0);
        }
        self.len = len;
    }

    /// Returns how much of `out` was filled; less than all of it at the end.
    pub fn read_at(&self, at: usize, out: &mut [u8]) -> usize {
        let wanted = self.len.saturating_sub(at).min(out.len());
        let mut done = 0;
        while done < wanted {
            let (chunk, from) = ((at + done) / CHUNK, (at + done) % CHUNK);
            let n = (CHUNK - from).min(wanted - done);
            out[done..done + n].copy_from_slice(&self.chunks[chunk][from..from + n]);
            done += n;
        }
        done
    }

    /// Extends the file as needed. An empty write does not.
    pub fn write_at(&mut self, at: usize, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if self.len < at + data.len() {
            self.resize(at + data.len());
        }
        let mut done = 0;
        while done < data.len() {
            let (chunk, to) = ((at + done) / CHUNK, (at + done) % CHUNK);
            let n = (CHUNK - to).min(data.len() - done);
            Arc::make_mut(&mut self.chunks[chunk])[to..to + n].copy_from_slice(&data[done..done + n]);
            done += n;
        }
    }

    /// The contents in order, in pieces.
    pub fn pieces(&self) -> impl Iterator<Item = &[u8]> {
        self.chunks.iter().enumerate().map(|(i, c)| &c[..(self.len - i * CHUNK).min(CHUNK)])
    }

    /// Offset and data of every piece that differs from `old` or is not in it.
    pub fn changes_since<'a>(&'a self, old: &'a Self) -> impl Iterator<Item = (u64, &'a [u8])> {
        self.pieces().enumerate().filter_map(move |(i, piece)| {
            let same = old.chunks.get(i).is_some_and(|before| {
                let end = (old.len - i * CHUNK).min(CHUNK);
                end == piece.len() && (Arc::ptr_eq(before, &self.chunks[i]) || before[..end] == *piece)
            });
            (!same).then_some(((i * CHUNK) as u64, piece))
        })
    }
}
