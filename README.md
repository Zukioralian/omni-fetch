# omni-fetch

![omni-fetch](docs/images/banner-table.svg)

[Русский](README.ru.md)

The module registry has 89 entries: OS and boot, desktop and terminal, hardware, peripherals, network, storage, and custom rows. Linux, macOS, and Windows are first-class targets (`cfg(target_os)`), not a Linux build with extra ifdefs. Android (aarch64, Termux) reuses the Linux collectors where the kernel interfaces match. iOS, iPadOS and tvOS (aarch64, jailbroken devices only, experimental and untested on real hardware) reuse the macOS Darwin collectors: sysctl and IOKit where the device exposes them, empty rows where it does not. FreeBSD (x86_64) has its own backend in `src/platform/freebsd/`: sysctl for OS, CPU, memory, processes, battery and temperature, SMBIOS kenv variables for host, BIOS and chassis, statfs for disks, the pkg SQLite database for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. The session cache honours `XDG_CACHE_HOME`. NetBSD (x86_64) has its own backend in `src/platform/netbsd/`: sysctl for OS, CPU, memory, swap, processes and security, `machdep.dmi` sysctl nodes for host, board and BIOS, statvfs for disks, the pkgsrc package database for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. Battery, CPU temperature and chassis type have no readable sysctl source there, so those rows stay empty. OpenBSD (x86_64) has its own backend in `src/platform/openbsd/`: sysctl by numeric MIB for OS, CPU, memory, swap, processes, host and security, statvfs for disks, the pkg_add package database for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. Battery and CPU temperature sit behind the hw.sensors interface, and board, BIOS and chassis data have no sysctl nodes, so those rows stay empty. DragonFly (x86_64) has its own backend in `src/platform/dragonfly/`: sysctl for OS, CPU, memory, swap, processes, security, battery and temperature, SMBIOS kenv variables for host, BIOS and chassis, statvfs for disks, the pkg SQLite database for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. Rows without a readable source stay empty. illumos (x86_64) has its own backend in `src/platform/illumos/`: the distribution name from `/etc/release`, platform and provider from sysinfo, the CPU brand from CPUID, memory from sysconf page counters, swap from swapctl, processes from procfs, statvfs for disks, the IPS or pkgsrc package database for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. Board, BIOS, chassis, battery and CPU temperature have no plain readable source there, so those rows stay empty. Haiku (x86_64) has its own backend in `src/platform/haiku/`: `get_system_info` for CPU count, memory, swap and team count, `get_cpu_info` for the current frequency, the CPU brand from CPUID, statvfs on the boot volume for disks, `.hpkg` files in the packages directories for the package count, and the shared POSIX collectors for shell, terminal, locale, DNS and local IP. Board, BIOS, chassis, battery, CPU temperature and load average have no plain readable source there, so those rows stay empty. The iOS split of what works and what stays empty follows fastfetch's iOS port, adapted under the MIT license with attribution in the code. Device name, SoC, GPU family and Android version come from system properties, because Android does not expose the desktop files those rows read on Linux. omni-fetch prints a compact table in the terminal. JSON is an extra output mode, and `--export` writes SVG, HTML, PNG, JPG, GIF, BMP, PPM or plain text. The code is Rust. The crate graph has one dependency, `libc`.

[Releases](https://github.com/Zukioralian/omni-fetch/releases) ship Linux tarballs (x86-64 and aarch64), `omni-fetch-macos-aarch64.tar.gz` (Apple Silicon), `omni-fetch-macos-x86_64.tar.gz` (Intel Mac), `omni-fetch-windows-x86_64-msvc.zip`, `omni-fetch-android-aarch64.tar.gz` (Android arm64, for Termux), iOS and tvOS tarballs for jailbroken devices, and `omni-fetch-freebsd-x86_64.tar.gz`. NetBSD, OpenBSD, DragonFly, illumos, and Haiku build from source. The v0.1.1 archives still used the old `omnifetch-*` filenames.

## Features

![omni-fetch features](docs/images/banner-feature-grid.svg)

- A terminal table with themes, gradients, a border, optional Nerd Font icons, and row labels in Russian or English.
- JSON for scripts. `--export shot.png` (or `.svg`, `.html`, `.jpg`, `.gif`, `.bmp`, `.ppm`, `.txt`) when you want a snapshot you can share. Encoders are built in, no image crate.
- ASCII distro logos, your own ASCII art from a file (`--logo-file`), plus image logos via Kitty graphics, iTerm2 images, or sixel; other terminals get a chafa-style rendering in braille and half-block cells. Animated GIF/APNG logos animate on kitty and iTerm2.
- Built-in presets including `minimal`, `hardware`, `detailed`, and `fastfetch`. User presets live in the config directory.
- A TOML-subset config: format templates, progress bars, conditional blocks, unit settings. A JSON Schema (`omni-fetch.schema.json`, or `--print-config-schema`) gives editor completion and validation.
- Session cache in `/dev/shm` on Linux, `/tmp` on macOS, `$XDG_CACHE_HOME/omni-fetch` on FreeBSD, NetBSD, OpenBSD, DragonFly, illumos and Haiku, `%TEMP%\omni-fetch` on Windows, and `$PREFIX/tmp/omni-fetch` in Termux on Android. Network modules stay behind `--network`, media/player behind `--media`; neither pair is in `--all`. On Android `media` and `player` print nothing, because there is no MPRIS session bus to ask. `--privacy` masks fields for screenshots.

Modules read local kernel interfaces and system files. Only `publicip` and `weather` talk to the network. Without `--network` they send nothing, though a still-fresh cache entry can print. Cache and privacy limits are in [Configuration](docs/en/configuration.md).

`btrfs`, `zpool`, and `lm` read Linux procfs/sysfs. On macOS, Windows, and Android they have no JSON field. `--list-modules` marks them `[Linux only]`. In ordinary text and export output, selected modules that produce nothing join one `Unavailable: ...` row at the end, and non-fatal diagnostics join one `Warnings: ...` row. JSON keeps its old shape and a clean stderr. `--show-errors` prints a detailed reason for each empty module. `loadavg` is Unix-only, so Windows lists it as `[Unix only]`.

## Install

The install script asks how to install it, where to put it, and whether to add the `fetch` alias:

```sh
curl -fsSL https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/install.sh | sh
```

On Windows:

```powershell
irm https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/install.ps1 | iex
```

With Cargo:

```sh
cargo install omni-fetch-rs
```

The crate is called `omni-fetch-rs`, the binary it installs is `omni-fetch`.

Homebrew:

```sh
brew install Zukioralian/tap/omni-fetch
```

mise:

```sh
mise use -g github:Zukioralian/omni-fetch
```

Scoop on Windows:

```powershell
scoop bucket add omni https://github.com/Zukioralian/scoop-bucket
scoop install omni/omni-fetch
```

Ready-made archives are on the [releases page](https://github.com/Zukioralian/omni-fetch/releases). Unpack one and put `omni-fetch` (or `omni-fetch.exe`) on `PATH`:

| Archive | Runs on |
| --- | --- |
| `omni-fetch-linux-x86_64-musl-stable.tar.gz` | Linux x86-64, static musl |
| `omni-fetch-linux-aarch64-musl-stable.tar.gz` | Linux arm64, static musl |
| `omni-fetch-macos-aarch64.tar.gz` | macOS arm64 |
| `omni-fetch-macos-x86_64.tar.gz` | macOS x86-64 (Intel) |
| `omni-fetch-windows-x86_64-msvc.zip` | Windows x86-64 |
| `omni-fetch-android-aarch64.tar.gz` | Android arm64 (Termux) |
| `omni-fetch-ios-aarch64.tar.gz` | iOS/iPadOS arm64 (jailbreak) |
| `omni-fetch-tvos-aarch64.tar.gz` | tvOS arm64 (jailbreak) |
| `omni-fetch-freebsd-x86_64.tar.gz` | FreeBSD x86-64 |

GNU and musl Linux builds, plus checksums, sit on the same page.

The release page also carries packages. Linux gets `.deb`, `.rpm` and `.apk` files for amd64 and arm64. FreeBSD gets a `.pkg` for `pkg add`. macOS gets a `.pkg` installer and a `.dmg`. Windows gets an `.msi` installer. The macOS and Windows installers are not code-signed, so the system warns about them. The archives stay the plain download. Every archive and package holds the man page, shell completions and example presets next to the binary. Release files carry Sigstore build provenance. Check one with `gh attestation verify <file> --repo Zukioralian/omni-fetch`. An SPDX SBOM sits on the release page as `omni-fetch-sbom.spdx.json`.

From source:

```sh
git clone https://github.com/Zukioralian/omni-fetch
cd omni-fetch
cargo build --release
```

On NixOS, use the flake. The GNU release archive is dynamically linked for the usual Linux layout, and NixOS does not start such binaries. Run it without installing:

```sh
nix run github:Zukioralian/omni-fetch
```

Install it into the user profile:

```sh
nix profile install github:Zukioralian/omni-fetch
```

A clone also builds from source. `nix develop` in the clone gives a shell with the Rust toolchain, and `nix build` builds the package:

```sh
git clone https://github.com/Zukioralian/omni-fetch
cd omni-fetch
nix develop
cargo build --release
./target/release/omni-fetch
```

On Android, unpack the archive inside Termux and put the binary on `PATH`, for example `tar -xzf omni-fetch-android-aarch64.tar.gz -C $PREFIX/bin`. The `os` row shows the Android version and SDK level. `host` uses the marketing name when the vendor publishes one, `board` and `cpu` name the SoC, `disk` reports the `/data` volume, and `packages` counts Termux packages.

## Build and run

```sh
cargo build --release
./target/release/omni-fetch
```

On Windows the binary is `target/release/omni-fetch.exe`. The static musl build and the flags tied to the host CPU are in [Building](docs/en/building.md). Full process timings use the C harness in [Benchmarking](docs/en/benchmarking.md).

## Usage examples

```sh
omni-fetch
omni-fetch --preset minimal
omni-fetch --json
omni-fetch -m os,memory,disk
omni-fetch --theme nord --logo mini
omni-fetch --network -m localip,publicip,weather
omni-fetch --privacy
omni-fetch --config ~/.config/omni-fetch/config.toml --check-config
```

`omni-fetch --help` prints every flag. `omni-fetch --list-modules`, `--list-presets`, `--list-themes`, and `--list-logos` print the IDs, presets, palettes, and embedded logos the binary knows. A man page lives in `docs/man/omni-fetch.1`.

## Configuration

The config file is optional. The usual path is `~/.config/omni-fetch/config.toml` on Unix and `%APPDATA%\omni-fetch\config.toml` on Windows. You can also pick a file with `$OMNI_FETCH_CONFIG`, `$XDG_CONFIG_HOME`, or `--config`. A small example:

```toml
modules = ["title", "separator", "os", "kernel", "memory", "disk", "colors"]

[style]
theme = "nord"

[format]
memory = "{used} / {total} {bar} {pct}%"
```

A bad value prints a warning and the default wins. `--check-config` validates a file without collecting data. `--gen-config -` prints the example template.

## Documentation

| Document | Contents |
| --- | --- |
| [Configuration](docs/en/configuration.md) | File discovery, syntax, settings, network, units, cache, and privacy |
| [Templates](docs/en/templates.md) | Expressions, filters, bars, conditionals, arithmetic, and validation |
| [Export and logos](docs/en/export.md) | Export formats, custom ASCII logo file, editor schema |
| [Presets](docs/en/presets.md) | Built-in presets, user preset files, selection order, and merging |
| [Building](docs/en/building.md) | Release, static musl, checks, and benchmark commands |
| [Benchmarking](docs/en/benchmarking.md) | C spawn harness, stdout checks, and `--timing` |

Russian pages live under [docs/ru/](docs/ru/configuration.md).

## Roadmap

Ports are planned one operating system per patch release. This is a plan, not a support list, and it has no dates.

| Version | Planned port | Status |
| --- | --- | --- |
| 0.2.1 | Android | Done |
| 0.2.2 | iOS, iPadOS, and tvOS, jailbroken devices only. Experimental and untested on real hardware. Platform logic adapted from fastfetch under the MIT license, with attribution. Support is not guaranteed | Done |
| 0.2.3 | FreeBSD | Done |
| 0.2.4 | NetBSD | Done |
| 0.2.5 | OpenBSD | Done |
| 0.2.6 | DragonFly BSD | Done |
| 0.2.7 | illumos | Not done |
| 0.2.8 | Haiku | Not done |
| 0.2.9 | Redox OS | Not done |
| 0.2.10 | ReactOS | Not done |
| 0.2.11 | Plan 9 / 9front | Not done |
| 0.2.12 | AROS | Not done |
| 0.3.0 | The next larger update, after the ports. The denser the forest, the if else if else | Not done |

The main optimization work targets Linux. Other systems may get no deep optimization at all. That may change in later releases if omni-fetch picks up users who can test those systems on real hardware and in their own setups. Without that testing, guessing at fast paths would be theatre.
