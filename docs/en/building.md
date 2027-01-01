# Building

[Русский](../ru/building.md) | [README](../../README.md)

Cargo builds omni-fetch. Backends live in `src/platform/`: Linux, macOS, Windows, Android, FreeBSD, NetBSD, OpenBSD, and DragonFly. iOS, iPadOS, and tvOS reuse the macOS Darwin collectors. The crate graph is `libc` plus the Rust standard library. On macOS the collectors talk to sysctl, IOKit, and POSIX APIs instead of procfs and sysfs. On Windows they talk to Win32 (RtlGetVersion, the registry, SMBIOS, GlobalMemoryStatusEx, Toolhelp32, drive letters), not procfs. DXGI, SetupAPI, and similar libraries are loaded only when those modules are selected. The BSD backends read sysctl nodes, statvfs or statfs, and the system package database. Rows without a readable source stay empty.

If you don't want to compile, [GitHub Releases](https://github.com/Zukioralian/omni-fetch/releases) has Linux tarballs, macOS tarballs for Apple Silicon and Intel, `omni-fetch-windows-x86_64-msvc.zip`, `omni-fetch-android-aarch64.tar.gz`, iOS and tvOS tarballs for jailbroken devices, and `omni-fetch-freebsd-x86_64.tar.gz`. NetBSD, OpenBSD, and DragonFly have no release archive yet. Build those from source on the system itself, or cross-check them the way CI does. Tagged `v*` builds attach the archive names from CI. The v0.1.1 archives still used the old `omnifetch-*` filenames.

## Prerequisites

You need a Rust toolchain that supports the 2024 edition. The 0.1.0 checks used `rustc 1.100.1` and `cargo 1.100.1`. `cargo` and `rustup` must be on `PATH`. A static musl artifact also needs the musl target installed for the toolchain you pass to the command.

## Local release build

From the repository root:

```sh
cargo build --release
./target/release/omni-fetch
```

The binary lands at `target/release/omni-fetch`.

`.cargo/config.toml` sets `-C target-cpu=native` for the default target on this host. That binary may use instructions the build CPU has, and it can refuse to run on an older CPU. Build on a machine whose baseline matches the machines you care about, or use the musl flags below when the file has to run on other x86-64 boxes.

The release profile in `Cargo.toml` sets `opt-level = "s"`, fat link-time optimization, one codegen unit, `panic = "abort"`, and symbol stripping. `build.rs` bakes logo art from `assets/` into generated tables at compile time. Touching files under `assets/` or editing `build.rs` rebuilds that logo data.

## Static musl build

This path is Linux. Install the musl target and build:

```sh
rustup +nightly target add x86_64-unknown-linux-musl
cargo +nightly build --release --target x86_64-unknown-linux-musl
```

The artifact is `target/x86_64-unknown-linux-musl/release/omni-fetch`. That command was used for the 0.1.0 checks and passed.

For the musl target, `.cargo/config.toml` sets different flags from the default build:

- `target-cpu=x86-64-v2` lifts instruction selection above generic x86-64 without taking every feature of the build host. The artifact needs an x86-64-v2 CPU.
- `relocation-model=static` links an `ET_EXEC` image without dynamic relocations. The main executable loses ASLR; stack and mmap ASLR stay. Drop this flag and you get a static PIE layout again.
- `--gc-sections`, `-z noseparate-code`, and `--build-id=none` cut unused sections and image overhead.
- `force-unwind-tables=no` and `--no-eh-frame-hdr` drop unwind metadata from the musl release image. Host `cargo test` stays on the GNU target and keeps the default tables.

The musl artifact is statically linked. It doesn't need a dynamic loader or a system libc. At runtime it still reads local procfs, sysfs, and other system files.

## Checks

These commands pass on the current tree:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The suite covers the library and the binary. Format and lint checks don't replace looking at real output, config diagnostics, JSON, privacy masking, and cache behavior. Linux CI stays on Ubuntu. macOS and Windows jobs compile their backends, run the tests, and pack the release archives. Android and iOS jobs cross-build their tarballs. The FreeBSD job cross-checks `x86_64-unknown-freebsd` with tests, then builds the release binary with clang and lld against a FreeBSD 15.2 sysroot. NetBSD, OpenBSD, and DragonFly jobs cross-check their targets with tests and build no archive. OpenBSD and DragonFly are low-tier targets, so CI checks them with nightly `-Z build-std=std,panic_abort`.

A quick local smoke test:

```sh
cargo run --release -- --list-modules
cargo run --release -- --help
cargo run --release -- --gen-config - > /tmp/omni-fetch-example.toml
cargo run --release -- --config /tmp/omni-fetch-example.toml --check-config
cargo run --release -- --json
```

`--gen-config -` writes the example template to standard output. That generated file should pass `--check-config`.

## Benchmarking

Full process timings, stdout comparison, and the limits of `--timing` live in [Benchmarking](benchmarking.md). Build the C harness and time the musl binary:

```sh
clang -O2 -Wall -Wextra -o bench/harness bench/harness.c
bench/harness --warmup 50 --runs 200 -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none
```

On macOS this musl target does not apply: there you use ordinary `cargo build --release` and the same harness, without `--cpu`. Windows is the same idea: `cargo build --release` writes `target/release/omni-fetch.exe`. The C spawn harness is POSIX, so Windows timings use `--timing` or an external stopwatch.
