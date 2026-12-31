//! Cuts the power at every step of a save and checks what is left.
use compat::cow::Contents;
use compat::journal::{Change, Disk, recover, save};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const PARTS: [&[u8]; 3] = [b"", b"-wal", b"-journal"];
type Files = BTreeMap<Vec<u8>, Vec<u8>>;

struct Fake {
    files: RefCell<Files>,
    /// Steps until the power goes; every piece written is one.
    left: Cell<usize>,
}

impl Fake {
    fn new(files: Files, left: usize) -> Self {
        Self { files: RefCell::new(files), left: Cell::new(left) }
    }
    fn step(&self) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(1));
        left != 0
    }
}

impl Disk for Fake {
    fn exists(&self, path: &[u8]) -> bool {
        self.files.borrow().contains_key(path)
    }
    fn read(&self, path: &[u8]) -> Option<Vec<u8>> {
        self.files.borrow().get(path).cloned()
    }
    fn write(&self, path: &[u8], pieces: &mut dyn Iterator<Item = &[u8]>) -> bool {
        if !self.step() {
            return false;
        }
        self.files.borrow_mut().insert(path.to_vec(), Vec::new());
        for piece in pieces {
            // Half of the piece makes it.
            let whole = self.step();
            let n = if whole { piece.len() } else { piece.len() / 2 };
            self.files.borrow_mut().get_mut(path).unwrap().extend_from_slice(&piece[..n]);
            if !whole {
                return false;
            }
        }
        true
    }
    fn write_at(&self, path: &[u8], parts: &mut dyn Iterator<Item = (u64, &[u8])>) -> bool {
        for (at, data) in parts {
            let whole = self.step();
            let n = if whole { data.len() } else { data.len() / 2 };
            let mut files = self.files.borrow_mut();
            let Some(file) = files.get_mut(path) else { return false };
            let end = at as usize + n;
            file.resize(file.len().max(end), 0);
            file[at as usize..end].copy_from_slice(&data[..n]);
            if !whole {
                return false;
            }
        }
        true
    }
    fn remove(&self, path: &[u8]) {
        if self.step() {
            self.files.borrow_mut().remove(path);
        }
    }
    fn rename(&self, from: &[u8], to: &[u8]) -> bool {
        if !self.step() {
            return false;
        }
        let mut files = self.files.borrow_mut();
        let Some(data) = files.remove(from) else { return false };
        files.insert(to.to_vec(), data).is_none()
    }
}

fn contents(data: &[u8]) -> Contents {
    let mut c = Contents::new();
    c.write_at(0, data);
    c
}

fn bytes(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

/// The files without what a save leaves around until the next one.
fn real(files: &Files) -> Files {
    files
        .iter()
        .filter(|(p, _)| !p.ends_with(b".tmp") && !p.ends_with(b".patch"))
        .map(|(p, d)| (p.clone(), d.clone()))
        .collect()
}

/// `known`: the old contents are known, so a patch is possible.
fn check(old: &Files, new: &Files, known: bool) -> usize {
    let base = b"/x/rbx-storage.db";
    let kept: BTreeMap<_, _> = old.iter().map(|(p, d)| (p.clone(), contents(d))).collect();
    let mut wanted = BTreeMap::new();
    for part in PARTS {
        let path = [&base[..], part].concat();
        // As in the app, new contents start as a copy of the old.
        let mut c = kept.get(&path).cloned().unwrap_or_default();
        if let Some(d) = new.get(&path) {
            c.resize(d.len());
            c.write_at(0, d);
            wanted.insert(path, Some(c));
        } else if old.contains_key(&path) {
            wanted.insert(path, None);
        }
    }
    let changes: Vec<_> = wanted
        .iter()
        .filter(|(p, _)| old.get(*p) != new.get(*p))
        .map(|(p, c)| Change { path: p, new: c.as_ref(), old: kept.get(p).filter(|_| known) })
        .collect();

    let disk = Fake::new(old.clone(), usize::MAX);
    let written = save(&disk, base, &PARTS, &changes).expect("nothing fails");
    assert!(*disk.files.borrow() == *new, "a finished save leaves only the new files");
    let steps = usize::MAX - disk.left.get();

    let (mut old_seen, mut new_seen) = (0, 0);
    for cut in 0..steps {
        let disk = Fake::new(old.clone(), cut);
        save(&disk, base, &PARTS, &changes);
        // A second cut, while the next start recovers from the first.
        for again in 0..12 {
            let second = Fake::new(disk.files.borrow().clone(), again);
            recover(&second, base, &PARTS);
            let last = Fake::new(second.files.borrow().clone(), usize::MAX);
            recover(&last, base, &PARTS);
            let left = real(&last.files.borrow());
            assert!(left == *old || left == *new, "cut at {cut}, then at {again}");
            if left == *new { new_seen += 1 } else { old_seen += 1 }
        }
        // The app stays up and the disk works again: old contents not known.
        let retry = Fake::new(disk.files.borrow().clone(), usize::MAX);
        let all: Vec<_> = changes.iter().map(|c| Change { path: c.path, new: c.new, old: None }).collect();
        save(&retry, base, &PARTS, &all).unwrap();
        assert!(*retry.files.borrow() == *new, "retry after a cut at {cut}");
    }
    assert!(old_seen > 0 && new_seen > 0);
    written
}

#[test]
fn a_cut_save_leaves_the_old_or_the_new_files() {
    let db = b"/x/rbx-storage.db".to_vec();
    let wal = b"/x/rbx-storage.db-wal".to_vec();
    let journal = b"/x/rbx-storage.db-journal".to_vec();
    let old = Files::from([(db.clone(), bytes(1_000_000, 1)), (wal.clone(), bytes(5000, 2))]);

    // Two pages change and the file grows: only that is written.
    let mut new = old.clone();
    let file = new.get_mut(&db).unwrap();
    file[4096..8192].copy_from_slice(&bytes(4096, 3));
    file[700_000..704_096].copy_from_slice(&bytes(4096, 4));
    file.extend(bytes(30_000, 5));
    assert!(check(&old, &new, true) < 150_000);
    assert_eq!(check(&old, &new, false), 1_030_000);

    // Together with a deleted and a new companion.
    new.remove(&wal);
    new.insert(journal, bytes(20_000, 6));
    check(&old, &new, true);

    // Shorter, and changed all over: whole files.
    let new = Files::from([(db.clone(), bytes(600_000, 7)), (wal.clone(), Vec::new())]);
    check(&old, &new, true);
    // From nothing.
    check(&Files::new(), &old, true);
}
