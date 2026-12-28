# omni-fetch

![omni-fetch](docs/images/banner-table.svg)

[Русский](README.ru.md)

The module registry has 86 entries: OS and boot, desktop and terminal, hardware, peripherals, network, storage, and custom rows. Linux, macOS, and Windows are first-class targets (`cfg(target_os)`), not a Linux build with extra ifdefs. omni-fetch prints a compact table in the terminal. JSON, SVG, and HTML are extra output modes. The code is Rust. The crate graph is one dependency, `libc`.

[Releases](https://github.com/Zukioralian/omni-fetch/releases) ship Linux tarballs, `omni-fetch-macos-aarch64.tar.gz` (Apple Silicon), and `omni-fetch-windows-x86_64-msvc.zip`. Intel Macs are not in that drop; build those from source. The v0.1.1 archives still used the old `omnifetch-*` filenames.

## Features

![omni-fetch features](docs/images/banner-feature-grid.svg)

- A terminal table with themes, gradients, a border, optional Nerd Font icons, and row labels in Russian or English.
- JSON for scripts, and SVG or HTML when you want a snapshot you can share.
- ASCII distro logos, plus image logos in terminals that speak Kitty graphics or iTerm2 images; other terminals get the text logo.
- Built-in presets including `minimal`, `hardware`, `detailed`, and `fastfetch`. User presets live in the config directory.
- A TOML-subset config: format templates, progress bars, conditional blocks, unit settings.
- Session cache in `/dev/shm` on Linux, `/tmp` on macOS, and `%TEMP%\omni-fetch` on Windows. Network modules stay behind `--network`. `--privacy` masks fields for screenshots.

Modules read local kernel interfaces and system files. Only `publicip` and `weather` talk to the network. Without `--network` they send nothing, though a still-fresh cache entry can print. Cache and privacy limits are in [Configuration](docs/en/configuration.md).

`btrfs`, `zpool`, and `lm` read Linux procfs/sysfs. On macOS and Windows they are skipped: no table row and no JSON field. `--list-modules` marks them `[Linux only]`. `--all` drops them instead of printing empty rows. `loadavg` is Unix-only, so Windows lists it as `[Unix only]` and skips it the same way.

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

Ready-made archives are on the [releases page](https://github.com/Zukioralian/omni-fetch/releases).

From source:

```sh
git clone https://github.com/Zukioralian/omni-fetch
cd omni-fetch
cargo build --release
```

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

`omni-fetch --help` prints every flag. `omni-fetch --list-modules`, `--list-presets`, and `--list-themes` print the IDs, presets, and palettes the binary knows.

## Configuration

The config file is optional. The usual path is `~/.config/omni-fetch/config.toml` on Unix and `%APPDATA%\omni-fetch\config.toml` on Windows. You can also pick a file with `$OMNI_FETCH_CONFIG`, `$XDG_CONFIG_HOME`, or `--config`. A small example:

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
