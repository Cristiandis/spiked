use anyhow::{Context, Result};
use eframe::egui;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

const REQUIRED_VERSION: &str = "2.750.0.2046";

struct App {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    detected_version: Option<String>,
    version_ok: bool,
    log: String,
    busy: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            detected_version: None,
            version_ok: false,
            log: String::new(),
            busy: false,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading("Spiked SD card prep");
        ui.label(format!("Required Roblox version: {}", REQUIRED_VERSION));
        ui.separator();

        if ui.button("Select XAPK / APKM").clicked() {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("XAPK/APKM", &["xapk", "apkm", "zip"])
                .pick_file()
            {
                self.input = Some(p.clone());
                self.detect_version(&p);
            }
        }
        if let Some(p) = &self.input {
            ui.label(format!("Input: {}", p.display()));
        }
        if let Some(v) = &self.detected_version {
            let color = if self.version_ok {
                egui::Color32::GREEN
            } else {
                egui::Color32::RED
            };
            ui.colored_label(color, format!("Detected version: {}", v));
            if !self.version_ok {
                ui.colored_label(egui::Color32::RED, "Version mismatch. Aborting build.");
            }
        }

        ui.separator();
        if ui.button("Select output zip").clicked() {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Zip", &["zip"])
                .save_file()
            {
                self.output = Some(p);
            }
        }
        if let Some(p) = &self.output {
            ui.label(format!("Output: {}", p.display()));
        }

        ui.separator();
        let can_build =
            self.input.is_some() && self.output.is_some() && self.version_ok && !self.busy;
        if ui
            .add_enabled(can_build, egui::Button::new("Build"))
            .clicked()
        {
            self.busy = true;
            self.log.clear();
            let input = self.input.clone().unwrap();
            let output = self.output.clone().unwrap();
            match build(&input, &output, &mut self.log) {
                Ok(()) => self.log.push_str("\nDone."),
                Err(e) => self.log.push_str(&format!("\nError: {e}")),
            }
            self.busy = false;
        }

        ui.separator();
        ui.label("Log:");
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.monospace(&self.log);
        });
    }
}

impl App {
    fn detect_version(&mut self, path: &Path) {
        self.detected_version = None;
        self.version_ok = false;
        match read_version(path) {
            Ok(v) => {
                self.version_ok = versions_match(&v);
                self.detected_version = Some(v);
            }
            Err(e) => {
                self.log.push_str(&format!("Version read failed: {e}\n"));
            }
        }
    }
}

/// Roblox XAPK manifests report `2.750.2046`; the engine version is
/// `2.750.0.2046`. Accept both forms.
fn versions_match(v: &str) -> bool {
    let normalized = if v.matches('.').count() == 2 {
        let mut parts: Vec<&str> = v.split('.').collect();
        parts.insert(2, "0");
        parts.join(".")
    } else {
        v.to_string()
    };
    normalized == REQUIRED_VERSION
}

fn read_version(path: &Path) -> Result<String> {
    let data = fs::read(path).context("read input")?;
    let mut zip = ZipArchive::new(Cursor::new(data)).context("open zip")?;
    if let Ok(mut f) = zip.by_name("info.json") {
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        let v: serde_json::Value = serde_json::from_str(&s)?;
        if let Some(rv) = v.get("release_version").and_then(|x| x.as_str()) {
            return Ok(rv.to_string());
        }
        if let Some(vn) = v.get("version_name").and_then(|x| x.as_str()) {
            return Ok(vn.to_string());
        }
    }
    if let Ok(mut f) = zip.by_name("manifest.json") {
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        let v: serde_json::Value = serde_json::from_str(&s)?;
        if let Some(vn) = v.get("version_name").and_then(|x| x.as_str()) {
            return Ok(vn.to_string());
        }
        if let Some(vn) = v.get("version").and_then(|x| x.as_str()) {
            return Ok(vn.to_string());
        }
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for part in name.split(|c: char| !c.is_alphanumeric() && c != '.') {
        if part.chars().filter(|c| *c == '.').count() == 2
            && part
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        {
            return Ok(part.to_string());
        }
    }
    anyhow::bail!("no version found")
}

fn find_arm64_apk(outer: &mut ZipArchive<Cursor<Vec<u8>>>) -> Result<Vec<u8>> {
    let mut apk_names: Vec<String> = outer
        .file_names()
        .filter(|n| n.ends_with(".apk"))
        .map(|s| s.to_string())
        .collect();
    apk_names.sort_by_key(|n| if n.contains("arm64") { 0 } else { 1 });
    for name in &apk_names {
        let mut f = outer.by_name(name)?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        if let Ok(mut inner) = ZipArchive::new(Cursor::new(buf.clone())) {
            for i in 0..inner.len() {
                let e = inner.by_index(i)?;
                if e.name() == "lib/arm64-v8a/libroblox.so" {
                    return Ok(buf);
                }
            }
        }
    }
    anyhow::bail!("no apk with libroblox.so found")
}

fn build(input: &Path, output: &Path, log: &mut String) -> Result<()> {
    let data = fs::read(input).context("read input")?;
    let mut outer = ZipArchive::new(Cursor::new(data.clone())).context("open input zip")?;

    let arm64_apk_bytes = find_arm64_apk(&mut outer)?;
    let mut arm64_zip = ZipArchive::new(Cursor::new(arm64_apk_bytes)).context("open arm64 apk")?;

    let mut outer2 = ZipArchive::new(Cursor::new(data)).context("open input zip")?;
    let mut base_bytes: Option<Vec<u8>> = None;
    let apk_names: Vec<String> = outer2
        .file_names()
        .filter(|n| n.ends_with(".apk"))
        .map(|s| s.to_string())
        .collect();
    for name in &apk_names {
        let mut f = outer2.by_name(name)?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        if let Ok(mut z) = ZipArchive::new(Cursor::new(buf.clone())) {
            let has_assets = (0..z.len()).any(|i| {
                z.by_index(i)
                    .map(|e| e.name().starts_with("assets/"))
                    .unwrap_or(false)
            });
            if has_assets {
                base_bytes = Some(buf);
                break;
            }
        }
    }
    let base_bytes = base_bytes.context("no apk with assets/ found")?;
    let mut base_zip = ZipArchive::new(Cursor::new(base_bytes)).context("open base apk")?;

    let file = fs::File::create(output).context("create output")?;
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    for i in 0..arm64_zip.len() {
        let mut e = arm64_zip.by_index(i)?;
        if e.name() == "lib/arm64-v8a/libroblox.so" {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            zw.start_file("spiked/libroblox.so", opts)?;
            zw.write_all(&buf)?;
            log.push_str("Added libroblox.so\n");
            break;
        }
    }

    let mut asset_count = 0;
    for i in 0..base_zip.len() {
        let mut e = base_zip.by_index(i)?;
        let name = e.name().to_string();
        if name.starts_with("assets/") && !e.is_dir() {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            // APK assets/ssl goes to spiked/exe/ssl; assets/android is
            // copied to both spiked/android and spiked/assets/android.
            if let Some(rest) = name.strip_prefix("assets/ssl/") {
                let out_path = format!("spiked/exe/ssl/{}", rest);
                zw.start_file(&out_path, opts)?;
                zw.write_all(&buf)?;
                asset_count += 1;
            } else if let Some(rest) = name.strip_prefix("assets/android/") {
                for target in [format!("spiked/android/{}", rest), format!("spiked/assets/android/{}", rest)] {
                    zw.start_file(&target, opts)?;
                    zw.write_all(&buf)?;
                }
                asset_count += 1;
            } else {
                let out_path = format!("spiked/{}", name);
                zw.start_file(&out_path, opts)?;
                zw.write_all(&buf)?;
                asset_count += 1;
            }
        }
    }
    log.push_str(&format!("Added {} asset files\n", asset_count));

    for dir in ["spiked/files/"] {
        zw.add_directory(dir, opts)?;
    }
    log.push_str("Added empty folder: files\n");

    if let Some(nro) = find_nro() {
        let mut f = fs::File::open(&nro)?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        zw.start_file("spiked/spiked.nro", opts)?;
        zw.write_all(&buf)?;
        log.push_str("Added spiked.nro\n");
    } else {
        log.push_str("spiked.nro not found next to helper; copy it manually to spiked/\n");
    }
    log.push_str("auth-cookie.txt is not included; create it yourself in spiked/\n");

    zw.finish()?;
    Ok(())
}

fn find_nro() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("spiked.nro");
            if p.exists() {
                return Some(p);
            }
        }
    }
    let p = PathBuf::from("target/nro/spiked.nro");
    if p.exists() {
        return Some(p);
    }
    None
}

fn window_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../spiked.png");
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let mut options = eframe::NativeOptions::default();
    options.viewport = options.viewport.with_icon(window_icon().unwrap_or_default());
    eframe::run_native(
        "Spiked SD card prep",
        options,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}
