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
    // Turbo Switch Vulkan ships `libvulkan.a` and needs two more portlibs and
    // a stand-in for libelf. A mesa-switch build ships `libvulkan_nouveau.a`.
    let turbo = std::path::Path::new(&format!("{sdk}/stubs/switch_elf_stubs.c")).exists()
        || !std::path::Path::new(&format!("{sdk}/lib/libvulkan_nouveau.a")).exists();
    let libraries: &[&str] = if turbo {
        let stubs = format!("{out_dir}/switch_elf_stubs.o");
        let status = Command::new(&gcc)
            .args(["-c", "-march=armv8-a+crc+crypto", "-mtp=soft", "-fPIE", "-O2", "-o", &stubs])
            .arg(format!("{sdk}/stubs/switch_elf_stubs.c"))
            .status()
            .expect("failed to run aarch64 gcc");
        assert!(status.success(), "switch_elf_stubs.c compile failed");
        println!("cargo:rustc-link-arg={stubs}");
        println!("cargo:rustc-link-search=native={root}/portlibs/switch/lib");
        &["-lvulkan", "-lexpat", "-lzstd", "-lz"]
    } else {
        &["-lvulkan_nouveau"]
    };
    println!("cargo:rustc-link-arg=-Wl,--start-group");
    for library in libraries {
        println!("cargo:rustc-link-arg={library}");
    }
    for arg in [
        "-lnx",
        "-lstdc++",
        "-lm",
        "-lc",
        "-Wl,--end-group",
    ] {
        println!("cargo:rustc-link-arg={arg}");
    }
}
