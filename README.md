# omnifetch

![omnifetch](docs/images/banner-table.svg)

[Русский](README.ru.md)

The module registry has 86 entries: OS and boot, desktop and terminal, hardware, peripherals, network, storage, and custom rows. Linux, macOS, and Windows are first-class targets (`cfg(target_os)`), not a Linux build with extra ifdefs. omnifetch prints a compact table in the terminal. JSON, SVG, and HTML are extra output modes. The code is Rust. The crate graph is one dependency, `libc`.

[v0.1.1](https://github.com/Zukioralian/omnifetch/releases/tag/v0.1.1) ships Linux tarballs, `omnifetch-macos-aarch64.tar.gz` (Apple Silicon), and `omnifetch-windows-x86_64-msvc.zip`. Intel Macs are not in that drop; build those from source.

## Features

![omnifetch features](docs/images/banner-feature-grid.svg)

- A terminal table with themes, gradients, a border, optional Nerd Font icons, and row labels in Russian or English.
- JSON for scripts, and SVG or HTML when you want a snapshot you can share.
- ASCII distro logos, plus image logos in terminals that speak Kitty graphics or iTerm2 images; other terminals get the text logo.
- Built-in presets including `minimal`, `hardware`, `detailed`, and `fastfetch`. User presets live in the config directory.
- A TOML-subset config: format templates, progress bars, conditional blocks, unit settings.
- Session cache in `/dev/shm` on Linux, `/tmp` on macOS, and `%TEMP%\omnifetch` on Windows. Network modules stay behind `--network`. `--privacy` masks fields for screenshots.

Modules read local kernel interfaces and system files. Only `publicip` and `weather` talk to the network. Without `--network` they send nothing, though a still-fresh cache entry can print. Cache and privacy limits are in [Configuration](docs/en/configuration.md).

`btrfs`, `zpool`, and `lm` read Linux procfs/sysfs. On macOS and Windows they are skipped: no table row and no JSON field. `--list-modules` marks them `[Linux only]`. `--all` drops them instead of printing empty rows. `loadavg` is Unix-only, so Windows lists it as `[Unix only]` and skips it the same way.

## Install

Unpack a release archive and put `omnifetch` (or `omnifetch.exe`) on `PATH`:

| Archive | Runs on |
| --- | --- |
| [omnifetch-linux-x86_64-musl-stable.tar.gz](https://github.com/Zukioralian/omnifetch/releases/download/v0.1.1/omnifetch-linux-x86_64-musl-stable.tar.gz) | Linux x86-64, static musl |
| [omnifetch-macos-aarch64.tar.gz](https://github.com/Zukioralian/omnifetch/releases/download/v0.1.1/omnifetch-macos-aarch64.tar.gz) | macOS arm64 |
| [omnifetch-windows-x86_64-msvc.zip](https://github.com/Zukioralian/omnifetch/releases/download/v0.1.1/omnifetch-windows-x86_64-msvc.zip) | Windows x86-64 |

GNU and musl Linux builds, plus checksums, sit on the same [release page](https://github.com/Zukioralian/omnifetch/releases/tag/v0.1.1).

## Build and run

```sh
cargo build --release
./target/release/omnifetch
```

On Windows the binary is `target/release/omnifetch.exe`. The static musl build and the flags tied to the host CPU are in [Building](docs/en/building.md). Full process timings use the C harness in [Benchmarking](docs/en/benchmarking.md).

## Usage examples

```sh
omnifetch
omnifetch --preset minimal
omnifetch --json
omnifetch -m os,memory,disk
omnifetch --theme nord --logo mini
omnifetch --network -m localip,publicip,weather
omnifetch --privacy
omnifetch --config ~/.config/omnifetch/config.toml --check-config
```

`omnifetch --help` prints every flag. `omnifetch --list-modules`, `--list-presets`, and `--list-themes` print the IDs, presets, and palettes the binary knows.

## Configuration

The config file is optional. The usual path is `~/.config/omnifetch/config.toml` on Unix and `%APPDATA%\omnifetch\config.toml` on Windows. You can also pick a file with `$OMNIFETCH_CONFIG`, `$XDG_CONFIG_HOME`, or `--config`. A small example:

```toml
modules = [title, separator, os, kernel, memory, disk, colors]

[style]
theme = nord

[format]
memory = "{used} / {total} {bar} {pct}%"
```

A bad value prints a warning and the default wins. `--check-config` validates a file without collecting data. `--gen-config -` prints the example template.

## Documentation

| Document | Contents |
| --- | --- |
| [Configuration](docs/en/configuration.md) | File discovery, syntax, settings, network, units, cache, and privacy |
| [Templates](docs/en/templates.md) | Expressions, filters, bars, conditionals, arithmetic, and validation |
| [Presets](docs/en/presets.md) | Built-in presets, user preset files, selection order, and merging |
| [Building](docs/en/building.md) | Release, static musl, checks, and benchmark commands |
| [Benchmarking](docs/en/benchmarking.md) | C spawn harness, stdout checks, and `--timing` |

Russian pages live under [docs/ru/](docs/ru/configuration.md).
