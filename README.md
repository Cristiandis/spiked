<img src="spiked.png" alt="spiked logo" width="160">

# spiked

Runs the Android Roblox client (arm64) on a Nintendo Switch with Atmosphère.

> [!IMPORTANT]
> **The only official downloads are on the [Releases page of Cristiandis/spiked](https://github.com/Cristiandis/spiked/releases).** Redistributing spiked binaries is not allowed. Any copy from somewhere else is unauthorized and could steal your Roblox login.

> [!WARNING]
> **Use spiked entirely at your own risk.**
>
> - **Your Roblox account may be banned or restricted.** Roblox does not support this way of running its client. Do not use an account you can't afford to lose.
> - **Your console may be banned by Nintendo.** Custom firmware and homebrew carry this risk, including loss of online services.
> - **Not affiliated with, endorsed by, or supported by Roblox Corporation or Nintendo.** Their names and trademarks belong to their owners.
> - **This is experimental software.** It can crash, freeze, stop working after any update, or lose data. There is no warranty.
> - **Roblox files come from a third-party mirror**, not from Roblox. They are checked against hashes in a signed lock file, which confirms they match the pinned files, not that Roblox distributed or approved them.
>
> Please don't contact Roblox or Nintendo support about problems with spiked.

## What you need

- A Nintendo Switch running Atmosphère.
- An internet connection.
- About 400 MB of free space on the SD card.

## Install

1. Get `spiked.nro` from the [official Releases page](https://github.com/Cristiandis/spiked/releases), or [build it yourself](#building-from-source).
2. Copy it to `sdmc:/switch/spiked/`.
3. Open hbmenu by holding **R** while launching an installed game. Album (applet) mode does not have enough memory.
4. Start spiked. On first launch it downloads Roblox (about 155 MB), verifies it and installs it. Keep the console charged and don't close the app while it works.

## Updates

spiked checks for a new pinned Roblox version each time it starts. If the check fails, it starts the version you already have.

> [!CAUTION]
> Installing or updating Roblox **deletes everything in `sdmc:/switch/spiked/`** except `auth-cookie.txt`, `auth-cookie.bin` and `.nro` files. This includes the `files/` folder. Back up anything you want to keep, and don't store other files there.

A new Roblox version may also need a new `spiked.nro`.

## Sign in

To sign in, use Quick Sign-In. **Regular password sign-in does not work.** spiked encrypts your session into `auth-cookie.bin` with a key unique to your console.

A copy of `auth-cookie.bin` is unreadable on another device, but **other homebrew on your console can decrypt it**. Deleted files can also be recovered from an SD card. **Anyone who has your cookie can access your account.** Never share this file or include it in a bug report.

Only use builds of spiked from a source you trust. A modified NRO could steal your login.

## Troubleshooting

All files are in `sdmc:/switch/spiked/`.

| File           | What it contains                                                      |
| -------------- | --------------------------------------------------------------------- |
| `progress.txt` | Main log. The last lines show where it stopped.                       |
| `crash.txt`    | Fault address (offset into `libroblox.so`), registers and call chain. |

After a freeze, wait at least 30 seconds before closing the app so the details get written. Check logs for personal information before sharing them.

## How it works

spiked is written in Rust and borrows its approach from [Mocktail](https://github.com/komaruworld/mocktail), which does the same on Linux. It maps and patches `libroblox.so`, runs its constructors and `JNI_OnLoad`, and implements the system calls, file system, networking, graphics and JNI glue the client needs.

Files, locks, time, `dlopen` and related functions, and basic NDK calls are implemented. Socket support is partial. Some functions are still stubs that log their name when called.

## Building from source

You only need this section if you want to compile spiked yourself.

### Requirements

- devkitPro, the Rust toolchain in `rust-toolchain.toml`, and `cargo-nxrs`.
- A Vulkan SDK (for example at `~/mesa-switch/switch/stage-vk`). You can use a mesa-switch build or [Turbo Switch Vulkan](https://github.com/kkozhelin/turbo-switch-vulkan). Remember to apply `patches/mesa-switch-etc2.patch` to mesa-switch and rebuild it first.
- The lock signing public key in `lock/public.key` (32 raw bytes).

### Build

    cargo nxrs doctor
    NVK_SDK=/path/to/your/vulkan/sdk cargo nxrs run spiked --icon spiked/icon.jpg

If you maintain a fork, use your own signing key, sign your own lock file and point `LOCK_URL` in `spiked/src/update.rs` to your repository.

### Tests

`cargo test` runs on a PC and needs `gcc-aarch64-linux-gnu` and `lld`. The syscall test only runs on arm64. Under qemu:

    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64 -L /usr/aarch64-linux-gnu" \
    CARGO_PROFILE_DEV_PANIC=unwind RUSTC_BOOTSTRAP=1 \
    cargo test -p compat --target aarch64-unknown-linux-gnu -Zbuild-std

## Credits

spiked is based on the approach of [Mocktail](https://github.com/komaruworld/mocktail), which does the same on Linux, and uses code derived from it.

GPU support uses [Turbo Switch Vulkan](https://github.com/kkozhelin/turbo-switch-vulkan) by kkozhelin, or a patched mesa-switch build.

## AI usage

Parts of the code, comments and documentation were written or edited with the help of AI coding assistants. The author reviews and tests the changes, but AI can make mistakes.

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
