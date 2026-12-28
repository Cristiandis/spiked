<img src="spiked.png" alt="spiked logo" width="160">

# spiked

Runs the Android Roblox client (arm64) on a Switch with Atmosphère. Written in
Rust. It borrows the approach from
[Mocktail](https://github.com/komaruworld/mocktail), which does the same thing
on Linux.

It maps and patches `libroblox.so`, runs its constructors and `JNI_OnLoad`, and
implements the system calls, file system, network, graphics and JNI glue the
client needs. Anything not implemented yet is stubbed and logs its name.

The built NRO can be shared. Roblox's own files cannot: you still need to get
`libroblox.so` and the assets from your own APK.

## What you need

- A Switch with Atmosphère.
- Your own copy of the Roblox Android APK. This project does not ship any
  Roblox files. You extract `libroblox.so` and the `assets` folder from your
  own APK.
- devkitPro with `cargo-nx` installed.
- A Vulkan SDK at `~/mesa-switch/switch/stage-vk`. Stock NVK reports no ETC2
  support. Apply `patches/mesa-switch-etc2.patch` to mesa-switch and rebuild
  it before building this project.

## Install

### Use the helper (easy way)

The `helper` crate (`spiked-prep`) is a PC app that prepares the SD card
folder for you. Prebuilt versions are on the Releases page: an AppImage for
Linux, a zip for Windows, and builds for Intel and Apple Silicon Macs. Or
build and run it on a PC:

    cargo build -p spiked-prep --release
    ./target/release/spiked-prep

Then:

1.  Click **Select XAPK / APKM** and choose your own Roblox XAPK or APKM.
    The app checks that its version matches the build.
2.  Click **Select output zip** and choose where to save the zip.
3.  Click **Build**.

The zip holds a `spiked/` folder. Copy that folder into `sdmc:/switch/` on
the SD card so the files are at `sdmc:/switch/spiked/`.

It contains `libroblox.so`, the APK assets, `android/`, `exe/ssl/cacert.pem`,
`files/`, and `spiked.nro` if it is next to the helper. It does not contain
`auth-cookie.txt`: create that file yourself in `spiked/`.

### Manual install

1.  Extract the library from your APK:

    unzip -j split_config.arm64_v8a.apk lib/arm64-v8a/libroblox.so

2.  Create the folder on your SD card and copy the file there:

    sdmc:/switch/spiked/libroblox.so

3.  Unpack the APK's `assets` folder to `sdmc:/switch/spiked/assets/` so that
    `assets/content/configs` exists. This step is required.

4.  Build:

        cargo nxrs doctor
        NVK_SDK=/path/to/your/vulkan/sdk cargo nxrs run spiked --icon spiked/icon.jpg

5.  Launch from hbmenu by holding R while opening a game. Album (applet) mode
    does not have enough memory.

## Where things get logged

Everything goes to `sdmc:/switch/spiked/progress.txt`. Constructors, JNI
lookups, missing imports, and what the library prints. If it stops, the last
lines say where. The console also prints a status line every five seconds.

If it crashes, `crash.txt` has the faulting address as an offset into
`libroblox.so`, the registers, and the call chain.

`heartbeat.txt` is written every two seconds by a separate thread: main loop
progress, frames shown, bytes received, and where each thread is when things
stop. Wait at least 30 seconds after a freeze before closing the app so the
dump is written.

## What works and what does not

Real implementations: files, locks, time, `dlopen` and friends, basic NDK
calls, sockets to some extent.

Some parts are still stubbed and log their name when called.

## Limits

- Not affiliated with Roblox. Using it could get your account banned.
- Custom firmware carries a risk of a console ban from Nintendo.
- Roblox binaries and assets are not included and must
  come from your own APK.

## Build and test

`cargo test` runs on a PC. It needs `gcc-aarch64-linux-gnu` and `lld`. The
syscall test only runs on arm64; under qemu:

    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64 -L /usr/aarch64-linux-gnu" \
    CARGO_PROFILE_DEV_PANIC=unwind RUSTC_BOOTSTRAP=1 \
    cargo test -p compat --target aarch64-unknown-linux-gnu -Zbuild-std

## AI usage

Parts of the code, comments, and documentation were written or edited with
the help of AI coding assistants. The author reviews and tests the changes,
but AI can make mistakes. Use this project at your own risk.

## License

spiked is **source-available, not open source**. The project's own code, by Cristian Izzo, is under the [spiked Source-Available License 1.0](LICENSE). In short:

- You can read, build, modify and use the code.
- You can share the **source code**, with the license and notices intact, credit to Cristian Izzo and a link to [the official repository](https://github.com/Cristiandis/spiked).
- You **cannot redistribute binaries** (NRO or any other build), modified or not, free or paid, without written permission. This includes re-uploading official releases. Link to the Releases page instead.
- Modified versions must be marked as unofficial and cannot use the name "spiked".
- You cannot remove or weaken the three integrity checks listed in the license.

This summary is not the license. If they differ, [LICENSE](LICENSE) applies. Versions published earlier under BSD-3-Clause keep the terms they were released with.

Portions derived from [Mocktail](https://github.com/komaruworld/mocktail) are under the Apache License, Version 2.0, and the restrictions above do not apply to them. See [NOTICE](NOTICE) for the list of files and [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt) for the license text. Other third-party components keep their own licenses.

Roblox's binaries and assets are not part of this project and are not covered by its license.
