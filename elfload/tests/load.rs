//! Links one C file three ways and checks all relocate to the same pointers.
use elfload::{Elf, PF_X};
use std::process::Command;

fn build(pack: &str) -> Vec<u8> {
    let out = format!("{}/fixture-{pack}.so", env!("CARGO_TARGET_TMPDIR"));
    let obj = format!("{out}.o");
    let run = |cmd: &mut Command| {
        assert!(cmd.status().expect("needs gcc-aarch64-linux-gnu and lld").success());
    };
    run(Command::new("aarch64-linux-gnu-gcc")
        .args(["-c", "-fPIC", "-O1", "-o", &obj, "tests/fixture.c"]));
    run(Command::new("ld.lld")
        .args(["-shared", "-z", "max-page-size=4096", "-o", &out, &obj])
        .arg(format!("--pack-dyn-relocs={pack}")));
    std::fs::read(out).unwrap()
}

#[test]
fn every_relocation_format_gives_the_same_result() {
    let mut seen = Vec::new();
    for pack in ["none", "android", "relr", "android+relr"] {
        let file = build(pack);
        let elf = Elf::parse(&file).unwrap();
        let mut image = vec![0; elf.image_size()];
        elf.load(&mut image).unwrap();
        let base = 0x10_0000_0000;
        let report = elf
            .relocate(&mut image, base, |name, _| (name == "puts").then_some(0x1234_0000))
            .unwrap();
        assert!(report.unresolved.is_empty(), "{:?}", report.unresolved);
        assert_eq!(report.unsupported, 0);

        // Addresses move between links, so compare the values relative to
        // the first pointer and count the imports.
        let words: Vec<u64> = image
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        let first = words
            .windows(3)
            .find(|w| w[0] >= base && w[1] == w[0].wrapping_add(4) && w[2] == w[0].wrapping_add(8))
            .expect("pointer table")[0];
        let table = words.iter().position(|&w| w == first).unwrap();
        let offsets: Vec<u64> = words[table..table + 130].iter().map(|w| w - first).collect();
        assert!(words.contains(&0x1234_0004), "ABS64 import with addend");
        assert!(words.contains(&0x1234_0000));
        seen.push(offsets);

        assert!(elf.export("raw_syscall").unwrap().is_some());
        assert!(elf.export("puts").unwrap().is_none());
        assert!(elf.exports().unwrap().iter().any(|e| e.0 == "raw_syscall"));
        assert_ne!(elf.program_headers().unwrap().1, 0);
        let scan = elf.scan().unwrap();
        assert_eq!((scan.svc, scan.tpidr), (1, 1));
        let regions = elf.regions().unwrap();
        assert_eq!(regions.iter().map(|r| r.len).sum::<u64>(), elf.image_size() as u64);
        assert!(regions.iter().any(|r| r.flags & PF_X != 0));
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn truncated_files_are_errors_not_panics() {
    let file = build("android+relr");
    for len in (0..file.len()).step_by(7) {
        if let Ok(elf) = Elf::parse(&file[..len]) {
            let mut image = vec![0; elf.image_size()];
            let _ = elf.load(&mut image);
            let _ = elf.relocate(&mut image, 0x1000, |_, _| None);
            let _ = (elf.needed(), elf.scan(), elf.regions());
        }
    }
}

#[test]
fn virtual_counter_reads_become_physical() {
    // mrs x3, cntvct_el0; mrs x3, cntfrq_el0
    let mut code = [0xD53B_E043u32, 0xD53B_E003].map(u32::to_le_bytes).concat();
    assert_eq!(elfload::use_physical_counter(&mut code), 1);
    assert_eq!(code[..4], 0xD53B_E023u32.to_le_bytes());
}
