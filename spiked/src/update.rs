//! Installs the Roblox build named by the signed lock file.
use core::fmt::Write;
use ed25519_compact::{PublicKey, Signature};
use nxrs::alloc::{collections::BTreeSet, format, string::String, vec, vec::Vec};
use nxrs::applet;
use nxrs::console::Console;
use nxrs::fs::{DirEntry, File, FileSystem, OpenMode};
use nxrs_sys as sys;
use serde::Deserialize;

use crate::{log, servers, zip};

const LOCK_URL: &str = "https://raw.githubusercontent.com/Cristiandis/spiked/main/lock/compat-1.json";
const PUBLIC_KEY: &[u8; 32] = include_bytes!("../../lock/public.key");

const ROOT: &str = "/switch/spiked";
const STAGING: &str = "/switch/spiked/.staging";
const INSTALLED: &str = "/switch/spiked/installed.json";
const INSTALLED_SIG: &str = "/switch/spiked/installed.json.sig";
const LIBRARY: &str = "/switch/spiked/libroblox.so";
const LOCK_LIMIT: usize = 16 * 1024;
const BUFFER: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Lock {
    release: u32,
    version_name: String,
    version_code: u32,
    base_url: String,
    lib_sha256: String,
    archives: Vec<Archive>,
}

#[derive(Deserialize)]
struct Archive {
    name: String,
    size: u64,
    sha256: String,
}

pub struct Installed {
    pub lib_sha256: [u8; 32],
    pub version: String,
}

struct Signed {
    json: Vec<u8>,
    signature: Vec<u8>,
    lock: Lock,
}

fn parse(json: Vec<u8>, signature: Vec<u8>) -> Result<Signed, String> {
    let key = PublicKey::from_slice(PUBLIC_KEY).map_err(|_| "bad public key")?;
    let parsed = Signature::from_slice(&signature).map_err(|_| "bad signature file")?;
    key.verify(&json, &parsed).map_err(|_| "lock signature does not match")?;
    let lock: Lock = serde_json::from_slice(&json).map_err(|_| "unreadable lock file")?;
    let plain = |name: &str| !name.starts_with('.') && !name.contains(['/', '\\']);
    if !lock.base_url.starts_with("https://github.com/")
        || hex(&lock.lib_sha256).is_none()
        || lock.archives.is_empty()
        || !lock.archives.iter().all(|a| plain(&a.name) && hex(&a.sha256).is_some())
    {
        return Err("invalid lock file".into());
    }
    Ok(Signed { json, signature, lock })
}

fn hex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn ready(signed: &Signed) -> Result<Installed, String> {
    let name = &signed.lock.version_name;
    let version = match name.match_indices('.').nth(1) {
        Some((at, _)) if name.matches('.').count() == 2 => format!("{}.0{}", &name[..at], &name[at..]),
        _ => name.clone(),
    };
    Ok(Installed { lib_sha256: hex(&signed.lock.lib_sha256).ok_or("invalid lock file")?, version })
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    servers::download(url, &mut |part| {
        if out.len() + part.len() > LOCK_LIMIT {
            return Err("lock file too large".into());
        }
        out.extend_from_slice(part);
        Ok(())
    })?;
    Ok(out)
}

fn remote() -> Result<Signed, String> {
    parse(fetch(LOCK_URL)?, fetch(&format!("{LOCK_URL}.sig"))?)
}

fn installed(sd: &mut Sd) -> Option<Signed> {
    if !sd.exists(LIBRARY) {
        return None;
    }
    let json = crate::read_sd_file(INSTALLED.as_bytes(), LOCK_LIMIT)?;
    let signature = crate::read_sd_file(INSTALLED_SIG.as_bytes(), 64)?;
    parse(json, signature).ok()
}

fn say(console: &mut Console, text: &str) {
    let _ = writeln!(console, "{text}");
    console.update();
    log::line(text);
}

pub fn run(console: &mut Console) -> Result<Installed, String> {
    let mut sd = Sd::open()?;
    let current = installed(&mut sd);
    say(console, "Checking for a Roblox update...");
    let next = match (remote(), &current) {
        (Ok(next), Some(current)) if next.json == current.json => return ready(current),
        (Ok(next), Some(current)) if next.lock.release < current.lock.release => return ready(current),
        (Ok(next), _) => next,
        (Err(why), Some(current)) => {
            say(console, &format!("Update check failed: {why}. Starting the installed version."));
            return ready(current);
        }
        (Err(why), None) => return Err(format!("Roblox is not installed and the update check failed: {why}")),
    };
    say(console, &format!("Updating Roblox to {} ({})", next.lock.version_name, next.lock.version_code));
    unsafe { sys::appletSetMediaPlaybackState(true) };
    let result = install(console, &mut sd, &next);
    unsafe { sys::appletSetMediaPlaybackState(false) };
    match result {
        Ok(()) => ready(&next),
        Err(why) => match installed(&mut sd) {
            Some(current) => {
                say(console, &format!("\nUpdate failed: {why}. Starting the installed version."));
                ready(&current)
            }
            None => Err(format!("update failed: {why}")),
        },
    }
}

struct Bar<'a> {
    console: &'a mut Console,
    label: &'static str,
    total: u64,
    done: u64,
    shown: u64,
}

impl<'a> Bar<'a> {
    fn new(console: &'a mut Console, label: &'static str, total: u64) -> Self {
        let mut bar = Self { console, label, total: total.max(1), done: 0, shown: u64::MAX };
        bar.draw(0);
        bar
    }

    fn draw(&mut self, percent: u64) {
        const WIDTH: usize = 50;
        let filled = percent as usize * WIDTH / 100;
        let _ = write!(
            self.console,
            "\r{:<12}[{}{}] {percent:>3}%",
            self.label,
            &"##################################################"[..filled],
            &"--------------------------------------------------"[..WIDTH - filled],
        );
        self.console.update();
        self.shown = percent;
    }

    fn add(&mut self, n: usize) -> Result<(), String> {
        self.done += n as u64;
        let percent = (self.done * 100 / self.total).min(100);
        if percent != self.shown {
            if !applet::main_loop() {
                return Err("closed".into());
            }
            self.draw(percent);
        }
        Ok(())
    }

    fn finish(self) {
        let _ = writeln!(self.console);
    }
}

struct Sha(sys::Sha256Context);

impl Sha {
    fn new() -> Self {
        let mut context = unsafe { core::mem::zeroed() };
        unsafe { sys::sha256ContextCreate(&mut context) };
        Self(context)
    }

    fn update(&mut self, data: &[u8]) {
        unsafe { sys::sha256ContextUpdate(&mut self.0, data.as_ptr().cast(), data.len()) };
    }

    fn finish(mut self) -> [u8; 32] {
        let mut hash = [0u8; 32];
        unsafe { sys::sha256ContextGetHash(&mut self.0, hash.as_mut_ptr().cast()) };
        hash
    }
}

fn full(path: &str) -> Result<[u8; 0x301], String> {
    let mut out = [0u8; 0x301];
    if path.len() > 0x300 || path.contains('\0') {
        return Err(format!("path too long: {path}"));
    }
    out[..path.len()].copy_from_slice(path.as_bytes());
    Ok(out)
}

fn c(path: &[u8; 0x301]) -> &core::ffi::CStr {
    core::ffi::CStr::from_bytes_until_nul(path).unwrap_or_default()
}

struct Sd {
    fs: FileSystem,
    made: BTreeSet<String>,
}

impl Sd {
    fn open() -> Result<Self, String> {
        let fs = FileSystem::open_sd_card().map_err(|e| format!("SD card: {e:?}"))?;
        Ok(Self { fs, made: BTreeSet::new() })
    }

    fn directory(&mut self, path: &str) {
        if !self.made.contains(path) {
            if let Ok(full) = full(path) {
                let _ = self.fs.create_directory(c(&full));
            }
            self.made.insert(path.into());
        }
    }

    fn create(&mut self, path: &str, size: u64) -> Result<File, String> {
        for (at, _) in path.match_indices('/').skip(1) {
            self.directory(&path[..at]);
        }
        let full = full(path)?;
        let _ = self.fs.delete_file(c(&full));
        self.fs
            .create_file(c(&full), size as i64, 0)
            .map_err(|e| format!("cannot create {path} (is the card full?): {e:?}"))?;
        self.fs.open_file(c(&full), OpenMode::WRITE).map_err(|e| format!("cannot open {path}: {e:?}"))
    }

    fn read(&mut self, path: &str) -> Result<File, String> {
        let full = full(path)?;
        self.fs.open_file(c(&full), OpenMode::READ).map_err(|e| format!("cannot open {path}: {e:?}"))
    }

    fn exists(&mut self, path: &str) -> bool {
        self.read(path).is_ok()
    }

    fn remove(&mut self, path: &str) {
        if let Ok(full) = full(path) {
            let _ = self.fs.delete_file(c(&full));
        }
    }

    fn remove_tree(&mut self, path: &str) -> Result<(), String> {
        let full = full(path)?;
        self.made.clear();
        self.fs
            .delete_directory_recursively(c(&full))
            .map_err(|e| format!("cannot delete {path}: {e:?}"))
    }

    fn wipe(&mut self) -> Result<(), String> {
        let root = full(ROOT)?;
        let mut found = Vec::new();
        {
            let mut directory = self
                .fs
                .open_directory(c(&root), OpenMode::READ | OpenMode::WRITE)
                .map_err(|e| format!("cannot list {ROOT}: {e:?}"))?;
            let mut batch = vec![DirEntry::default(); 16];
            loop {
                let n = directory.read(&mut batch).map_err(|e| format!("cannot list {ROOT}: {e:?}"))?;
                if n == 0 {
                    break;
                }
                for entry in &batch[..n] {
                    found.push((String::from_utf8_lossy(entry.name()).into_owned(), entry.is_dir()));
                }
            }
        }
        for (name, is_dir) in found {
            let lower = name.to_ascii_lowercase();
            if lower == "auth-cookie.txt" || lower == "auth-cookie.bin" || lower == ".staging"
                // Roblox's own saved state, which Android also keeps across an APK update.
                || lower == "files" || lower == "prefs" || (!is_dir && lower.ends_with(".nro")) {
                continue;
            }
            let path = format!("{ROOT}/{name}");
            if is_dir {
                self.remove_tree(&path)?;
            } else {
                let full = full(&path)?;
                self.fs.delete_file(c(&full)).map_err(|e| format!("cannot delete {path}: {e:?}"))?;
            }
        }
        self.made.clear();
        Ok(())
    }
}

impl zip::Source for File {
    fn len(&mut self) -> Result<u64, String> {
        Ok(self.size().map_err(|e| format!("size: {e:?}"))? as u64)
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let mut done = 0;
        while done < buf.len() {
            let n = self
                .read((offset + done as u64) as i64, &mut buf[done..])
                .map_err(|e| format!("read: {e:?}"))?;
            if n == 0 {
                return Err("short read".into());
            }
            done += n;
        }
        Ok(())
    }
}

fn staged(sd: &mut Sd, path: &str, archive: &Archive) -> bool {
    let Ok(mut file) = sd.read(path) else { return false };
    if zip::Source::len(&mut file) != Ok(archive.size) {
        return false;
    }
    let mut hash = Sha::new();
    let mut buffer = vec![0; BUFFER];
    let mut at = 0;
    while at < archive.size {
        let n = (archive.size - at).min(BUFFER as u64) as usize;
        if zip::Source::read_exact_at(&mut file, at, &mut buffer[..n]).is_err() {
            return false;
        }
        hash.update(&buffer[..n]);
        at += n as u64;
    }
    Some(hash.finish()) == hex(&archive.sha256)
}

fn download(sd: &mut Sd, url: &str, path: &str, archive: &Archive, bar: &mut Bar) -> Result<(), String> {
    let mut file = sd.create(path, archive.size)?;
    let mut hash = Sha::new();
    let mut buffer = Vec::with_capacity(BUFFER);
    let mut at = 0u64;
    let mut flush = |buffer: &mut Vec<u8>, at: &mut u64| {
        if *at + buffer.len() as u64 > archive.size {
            return Err(String::from("download is larger than expected"));
        }
        file.write(*at as i64, buffer).map_err(|e| format!("write: {e:?}"))?;
        *at += buffer.len() as u64;
        buffer.clear();
        Ok(())
    };
    servers::download(url, &mut |part| {
        hash.update(part);
        buffer.extend_from_slice(part);
        if buffer.len() >= BUFFER {
            flush(&mut buffer, &mut at)?;
        }
        bar.add(part.len())
    })?;
    flush(&mut buffer, &mut at)?;
    file.flush().map_err(|e| format!("flush: {e:?}"))?;
    if at != archive.size || Some(hash.finish()) != hex(&archive.sha256) {
        return Err(format!("{} failed verification", archive.name));
    }
    Ok(())
}

fn install(console: &mut Console, sd: &mut Sd, next: &Signed) -> Result<(), String> {
    let lock = &next.lock;
    let paths: Vec<String> = lock.archives.iter().map(|a| format!("{STAGING}/{}", a.name)).collect();

    let mut bar = Bar::new(console, "Downloading", lock.archives.iter().map(|a| a.size).sum());
    for (archive, path) in lock.archives.iter().zip(&paths) {
        if staged(sd, path, archive) {
            bar.add(archive.size as usize)?;
            continue;
        }
        let url = format!("{}{}", lock.base_url, archive.name);
        let before = bar.done;
        let mut attempt = 1;
        while let Err(why) = download(sd, &url, path, archive, &mut bar) {
            log::line(&format!("download attempt {attempt}: {why}"));
            sd.remove(path);
            if attempt == 3 {
                return Err(why);
            }
            attempt += 1;
            bar.done = before;
        }
    }
    bar.finish();

    let mut apks = Vec::new();
    for path in &paths {
        let mut file = sd.read(path)?;
        let entries = zip::entries(&mut file)?;
        apks.push((file, entries));
    }

    let mut hash = None;
    for (file, entries) in &mut apks {
        if let Some(entry) = entries.iter().find(|e| e.name == "lib/arm64-v8a/libroblox.so") {
            let mut sha = Sha::new();
            let mut bar = Bar::new(console, "Verifying", entry.size);
            zip::extract(file, entry, |part| {
                sha.update(part);
                bar.add(part.len())
            })?;
            bar.finish();
            hash = Some(sha.finish());
        }
    }
    if hash.is_none() || hash != hex(&lock.lib_sha256) {
        return Err("libroblox.so does not match the lock".into());
    }

    say(console, "Removing the old version...");
    sd.remove(INSTALLED);
    sd.wipe()?;

    let total = apks
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .filter(|e| !zip::targets(&e.name).is_empty())
        .map(|e| e.size)
        .sum();
    let mut bar = Bar::new(console, "Installing", total);
    for (file, entries) in &mut apks {
        for entry in entries.iter() {
            let targets = zip::targets(&entry.name);
            if targets.is_empty() {
                continue;
            }
            let mut outputs = Vec::new();
            for target in &targets {
                outputs.push(sd.create(&format!("{ROOT}/{target}"), entry.size)?);
            }
            let mut at = 0i64;
            zip::extract(file, entry, |part| {
                if part.is_empty() {
                    return Ok(());
                }
                for output in &mut outputs {
                    output.write(at, part).map_err(|e| format!("write {}: {e:?}", entry.name))?;
                }
                at += part.len() as i64;
                bar.add(part.len())
            })?;
            for output in &mut outputs {
                output.flush().map_err(|e| format!("flush {}: {e:?}", entry.name))?;
            }
        }
    }
    bar.finish();
    drop(apks);

    sd.directory(&format!("{ROOT}/files"));
    for (path, data) in [(INSTALLED_SIG, &next.signature), (INSTALLED, &next.json)] {
        let mut file = sd.create(path, data.len() as u64)?;
        file.write(0, data).and_then(|()| file.flush()).map_err(|e| format!("write {path}: {e:?}"))?;
    }
    if let Err(why) = sd.remove_tree(STAGING) {
        log::line(&why);
    }
    say(console, "Update complete.");
    Ok(())
}
