use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/bsd_errno.c");
    println!("cargo:rerun-if-env-changed=DEVKITPRO");
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let root = std::env::var("DEVKITPRO").unwrap_or_else(|_| "/opt/devkitpro".into());
    let gcc = format!("{root}/devkitA64/bin/aarch64-none-elf-gcc");
    let obj = format!("{out_dir}/bsd_errno.o");
    let status = Command::new(&gcc)
        .args([
            "-c",
            // Match how libnx is built. Without -mtp=soft the thread-local errno
            // is read through TPIDR_EL0, which holds Bionic's TLS on engine threads.
            "-march=armv8-a+crc+crypto",
            "-mtp=soft",
            "-fPIE",
            "-ftls-model=local-exec",
            "src/bsd_errno.c",
            "-o",
            &obj,
            &format!("-I{root}/libnx/include"),
            "-O2",
        ])
        .status()
        .expect("failed to run aarch64 gcc");
    assert!(status.success(), "bsd_errno.c compile failed");
    println!("cargo:rustc-link-arg={obj}");
    println!("cargo:rerun-if-env-changed=NVK_SDK");
    let sdk = std::env::var("NVK_SDK").expect("set NVK_SDK to mesa-switch/switch/stage-vk");
    println!("cargo:rustc-link-search=native={sdk}/lib");
    for arg in [
        "-Wl,--start-group",
        "-lvulkan_nouveau",
        "-lnx",
        "-lstdc++",
        "-lm",
        "-lc",
        "-Wl,--end-group",
    ] {
        println!("cargo:rustc-link-arg={arg}");
    }
}
