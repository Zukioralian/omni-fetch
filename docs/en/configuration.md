# Configuration

[Русский](../ru/configuration.md) | [README](../../README.md)

omni-fetch reads an optional config file in a small TOML subset. The file can pick modules, a theme, a logo, row labels, format templates, network settings, and display options. Command-line flags override the file. Preset loading is in [Presets](presets.md). `[format]` syntax is in [Templates](templates.md).

## File discovery

`-c` / `--config PATH` names a file directly. Without it, omni-fetch walks these locations in order and uses the first file that exists:

1. `$OMNI_FETCH_CONFIG`
2. `$XDG_CONFIG_HOME/omni-fetch/config.toml`
3. `$HOME/.config/omni-fetch/config.toml`
4. `%APPDATA%\omni-fetch\config.toml` on Windows

Missing candidates are skipped. An explicit `--config` path that can't be read stops the run with status 2. A discovered file that exists but can't be read prints a warning and the built-in defaults apply for that run. No file at all means the same defaults.

The usual path is `~/.config/omni-fetch/config.toml` on Unix and `%APPDATA%\omni-fetch\config.toml` on Windows.

## Syntax

The parser understands a subset of TOML:

- `key = value` assignments and `[section]` headers. Supported sections are `bar`, `border`, `style`, `keys`, `format`, `values`, `network`, `command`, `media`, and `units`.
- Comments start with `#` outside quoted strings and run to the end of the line.
- Bare values need no quotes. Double-quoted strings support `\"`, `\\`, `\n`, `\t`, and `\r` escapes. Single-quoted strings are literal.
- Booleans are the unquoted words `true` and `false`. Integers are unquoted decimal numbers.
- Lists such as `modules = [title, os, memory]` use commas and can span several lines. Bare and quoted module IDs are accepted.
- Module IDs are case-insensitive and stored in lowercase. Unknown module IDs are errors.
- Unknown sections or setting names inside a section are errors. Nested tables and inline tables aren't supported.

An unquoted top-level `theme` selects a built-in theme. A quoted top-level `theme = "Adwaita Dark"` is treated as a `[values]` override for the `theme` module, matching older configs. Put the palette under `[style]` as `theme = nord` instead.

`--check-config` parses the file without collecting data. Errors go to stderr and exit with status 1. Warnings, such as unused layout templates or unknown template variables, also go to stderr but keep status 0. A normal run uses the default for each invalid setting and continues. Ordinary text and export output collect empty selected modules into one `Unavailable: ...` row and non-fatal diagnostics into one `Warnings: ...` row. JSON keeps its old shape and a clean stderr. `--show-errors` prints the detailed reason for each empty module on stderr. Unknown command-line options and missing option values are errors with exit status 2; the supplied value is not echoed.

```sh
omni-fetch --config ~/.config/omni-fetch/config.toml --check-config
```

## Example

```toml
logo = auto
color = true
cache = true
modules = [
    title, separator, os, host, kernel, uptime,
    memory, disk, colors
]

[bar]
width = 16
fill = "█"
empty = "░"

[style]
theme = nord
bold_key = true
key_color = "#88c0d0"
title_color = "#81a1c1"

[keys]
memory = "RAM"
disk = "Storage"

[format]
memory = "{used} / {total} {bar} {pct}%"
disk = "{mount} {used} / {total} ({pct}%)"

[network]
timeout_ms = 2000
foreground_timeout_ms = 200

[units]
binary_prefix = iec
space_before_unit = true
```

## Top-level settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `logo` | `auto` | `auto`, `none`, `mini`, `top`, or a distro ID. `top` places the logo above the table. An oversized normal logo (over 32 lines or 65 cells wide, e.g. Void) is shown as the same distro's mini variant when one exists; on a narrow terminal the mini variant is used too, and dropped when even that leaves no room for the text. |
| `fast` | `false` | Select the built-in `minimal` module set when no higher-priority selection applies. |
| `cache` | `true` | Use the module data cache (`/dev/shm/omni-fetch` on Linux, `/tmp/omni-fetch` on macOS, `$XDG_CACHE_HOME/omni-fetch` on FreeBSD, NetBSD, OpenBSD, and DragonFly with a `/tmp/omni-fetch` fallback, `%TEMP%\omni-fetch` on Windows, `$PREFIX/tmp/omni-fetch` in Termux on Android). `false` disables cache reads and writes. |
| `color` | `true` | Emit colors. `--no-color` and a present `NO_COLOR` environment variable also disable them. |
| `preset` | unset | Select a built-in or user preset. See [Presets](presets.md). |
| `description` | unset | Description shown for a user preset by `--list-presets`. Ignored in the main config. |
| `modules` | 14 default modules | Ordered module list selection. |
| `privacy` | `false` | Mask identity data, addresses, serials, and home paths in output. `--privacy` enables it; `--no-privacy` overrides `privacy = true`. |
| `show_errors` | `false` | Explain on stderr why requested modules were empty or skipped. `--show-errors` enables it. |
| `disk_folders` | empty | Absolute mountpoints to consider for the `disk` module, for example `["/", "/home"]`. Trailing slashes are removed and duplicates dropped. |
| `disk_show_removable` | `true` | Include removable filesystems in `disk`. |
| `disk_show_btrfs_subvolumes` | `false` | Include Btrfs subvolumes in `disk`. No effect on macOS or Windows. |
| `gpu_hide_integrated` | `false` | Hide integrated GPUs from the `gpu` module. |
| `gpu_hide_discrete` | `false` | Hide discrete GPUs from the `gpu` module. |
| `title_fqdn` | `false` | Show the fully qualified host name in `title` instead of the short name. |
| `logo_padding_left` | `0` | Spaces before the ASCII logo, from 0 to 64. |
| `logo_padding_right` | `3` | Gap between a side logo and the text column, from 0 to 64. |
| `logo_padding_top` | `0` | Blank lines above the logo, from 0 to 64. |
| `logo_padding_bottom` | unset | Blank lines below the logo, from 0 to 64. The unset default keeps one blank line below a top logo and none beside the table. |
| `logo_file` | unset | Path to a custom ASCII logo text file, `$1`..`$7` colour placeholders. `--logo-file` overrides it. See [Export and logos](export.md). |
| `image` | unset | Path to a logo image. PNG, GIF, and APNG work everywhere, interlaced Adam7 PNG included; JPEG only on iTerm2. Animated GIF/APNG animate on kitty and iTerm2 and show their first frame on sixel and chafa. An empty value means no image. |
| `image_cols` | unset | Image width in terminal cells, from 1 to 200. |
| `image_rows` | unset | Image height in terminal cells, from 1 to 100. |
| `image_protocol` | `auto` | `auto`, `kitty`, `iterm2`, `sixel`, `chafa`, or `none`. Auto detects kitty/Ghostty/WezTerm, iTerm2, and sixel terminals such as foot and mlterm, and falls back to chafa (braille/half-block text cells) everywhere else, including tmux. |
| `border` | `false` | Boolean alias for `[border] enabled`. |
| `theme` | unset | Unquoted built-in palette name, equivalent to `[style] theme`. |

The default `modules` list is `title, separator, os, host, kernel, uptime, packages, shell, terminal, cpu, gpu, memory, disk, colors`.

A logo image is shown only in a color terminal table. Piped output, JSON, exports, `logo = none`, and `--no-color` don't show the image. A file format that the selected protocol doesn't accept falls back to the ASCII logo. `--image` overrides the configured path; `--image-cols`, `--image-rows`, and `--image-protocol` override the matching settings. A border hides the image unless the logo uses the `top` layout.

## `[bar]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `width` | `16` | Bar width in cells. The template renderer caps a drawn bar at 4096 cells. |
| `fill` | `"■"` | String repeated for the filled part. |
| `empty` | `" "` | String repeated for the empty part. |
| `yellow_at` | `60` | Percentage threshold for yellow `bar_color` output. |
| `red_at` | `85` | Percentage threshold for red `bar_color` output. |
| `mono` | `false` | Draw `bar_color` without ANSI colors. |

`yellow_at` must be less than `red_at`, and both must be integers from 0 to 100. `bar_color` is green below `yellow_at`, yellow from `yellow_at` through `red_at`, and red above `red_at`.

## `[border]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Wrap the table in a Unicode border. |
| `title_align` | `left` | Title alignment: `left`, `center`, or `right`. |

`--border` enables the border regardless of this setting. `--border-title` overrides the alignment. The frame is capped at the terminal width, or 120 cells in a pipe or export. Long values wrap inside the frame, continuation lines align under the value, and a label too wide for the frame wraps or moves its value to the next line. ANSI styling resets before the right edge. On a terminal narrower than 16 cells the frame title is clipped to fit. Under five cells the frame drops its inner spaces, and under three cells the wrapped rows print without a frame.

## `[style]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `theme` | unset | Built-in palette: `catppuccin`, `tokyo-night`, `nord`, `gruvbox`, `dracula`, or `rose-pine`. Case-insensitive. |
| `separator` | `": "` | Text between a row label and its value, up to 32 characters. An empty string is accepted. |
| `key_width` | `0` | Pad row labels to this visible width, from 0 to 64. `0` disables padding. |
| `key_padding_left` | `0` | Spaces before each row label, from 0 to 64. |
| `separator_color` | unset | Color for the separator. |
| `key_color` | unset | Color for row labels. |
| `title_color` | unset | Color for the `title` row. |
| `title_user_color` | unset | Color for the user part of `title`. |
| `title_at_color` | unset | Color for the `@` in `title`. |
| `title_host_color` | unset | Color for the host part of `title`. |
| `bold_key` | `true` | Render row labels in bold. |
| `key_language` | `en` | Default row label language: `en`, `ru`, or `auto`. `auto` selects Russian when the first nonempty of `LC_ALL`, `LC_MESSAGES`, and `LANG` is a `ru` locale. |
| `disable_linewrap` | `false` | On a terminal, clip long lines at the right edge instead of letting them wrap. No effect in pipes, JSON, or exports. |

A color is `#RRGGBB` or one of `black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, `gray`, `grey`, and `bright_red`, `bright_green`, `bright_yellow`, `bright_blue`, `bright_magenta`, `bright_cyan`, `bright_white`. Names are case-insensitive. Invalid colors are config errors.

Unset colors come from the selected theme. `title_user_color`, `title_at_color`, and `title_host_color` override `title_color` for their part of the title, and `title_color` overrides the theme. `--theme` overrides the configured theme. Row labels set in `[keys]` override generated labels. `--key-language` overrides `key_language`, and `--nerd` or `--nerd-only` changes generated labels. JSON output isn't translated by `key_language`.

## `[keys]`, `[values]`, and `[format]`

These sections map module IDs to strings. IDs are case-insensitive. They are validated at load time and by `--check-config`.

`[keys]` sets a custom row label:

```toml
[keys]
memory = "RAM"
disk = "Storage"
```

`[values]` replaces a module's collected value with a literal string. The replacement is passed to `[format]` templates as `{val}` and `{value}`. Layout modules and `title` ignore `[values]`; `--check-config` warns about ineffective entries. Literal values are user-authored text, so `--privacy` doesn't mask them. A cached collected value can shadow a `[values]` entry until the cache expires or is cleared; `--no-cache` avoids that.

`[format]` sets a template for a module's displayed value:

```toml
[format]
memory = "{used} / {total} {bar} {pct}%"
```

`separator`, `break`, and `colors` ignore format templates. If a module's format is missing, its collected display value is printed unchanged. The template language, filters, conditionals, and arithmetic are covered in [Templates](templates.md).

`[format] custom` is rendered as a template with no module variables, so it can use built-in functions such as `env()` and `date()`. `[format] command` is different: **warning — its value is executed as a shell command** (`/bin/sh -c` on Unix, `cmd /C` on Windows) every time the `command` module is collected. The first non-empty line of its standard output becomes the row value. It isn't rendered as a template and doesn't expand `{...}` itself. The command runs with the user's permissions and can read or modify anything the user can, so only use a configuration file whose `[format] command` value is trusted — a config file from someone else is code execution, not just settings. `--check-config` doesn't execute it. The hard deadline is `[command] timeout_ms` (default `1000`, from 10 to 10000); on expiry the child process is killed and the row is empty.

## `[network]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `weather_ip` | `"5.9.243.187"` | Address used for the weather request. |
| `weather_host` | `"wttr.in"` | Host name used for the weather request. |
| `weather_location` | `""` | Location passed to wttr.in. Empty lets wttr.in locate by the request's source IP. |
| `weather_format` | `"1"` | wttr.in `format` value. It is percent-encoded by the weather collector. |
| `weather_unit` | `metric` | `metric` or `imperial`. `imperial` adds `&u` to the wttr.in request. |
| `publicip_host` | `"myip.opendns.com"` | Primary public IP lookup host. |
| `publicip_fallback` | `"icanhazip.com"` | Fallback public IP lookup host. |
| `timeout_ms` | `1500` | Long network deadline in milliseconds, from 10 to 10000. Used for background refreshes and explicit `--network --no-cache`. |
| `foreground_timeout_ms` | `150` | Short foreground deadline in milliseconds, from 10 to 10000, for a cold network module without a cached value. |

The `publicip` and `weather` modules don't generate network traffic without `--network`. A fresh cached value can still be printed without the flag. With `--network`, a cached value is shown right away and stale values refresh in the background; only `--network --no-cache` waits for the long deadline. With `cache = false` or a cold failed lookup, the short foreground deadline bounds the wait. Network requests still go to the configured hosts when enabled; `--privacy` masks the displayed result, not the request.

## `[media]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `timeout_ms` | `250` | Hard deadline in milliseconds, from 10 to 10000, for one now-playing lookup. |

The `media` (now playing) and `player` modules are gated behind `--media`, like `publicip`/`weather` behind `--network`: they are not in the default set, `--all` doesn't include them, and listing them in `-m` or the config without `--media` skips them with a warning. The reasons differ, though. Counting network modules in `--all` would be silly: `--all` is every local module, and public IP/weather are not local information — they generate traffic to external services. Media is local, but now-playing requires a D-Bus call to another process, which doesn't fit the project philosophy of reading local kernel interfaces and system files directly; the explicit flag is the opt-in to that IPC. With `--media` and no `-m`, both rows are appended. On Linux the lookup speaks MPRIS over the session D-Bus directly and falls back to `playerctl` when the bus is unreachable; a playing player wins over a paused one. Values are never cached. On macOS the lookup uses the private MediaRemote framework (the same source fastfetch uses; since macOS 15.4 the system only answers entitled or `com.apple.*`-signed clients, so the release archives embed an Info.plist and are ad-hoc signed as `com.apple.omni-fetch` in CI and work out of the box; a build from source stays linker-signed, so `--media` there needs an installed `media-control`/`nowplaying-cli` helper or a manual `codesign --force --sign - --identifier com.apple.omni-fetch omni-fetch`). On Windows it reads the system media transport controls (SMTC) directly. `--privacy` masks the `media` row.

## `[units]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `binary_prefix` | `iec` | `iec` uses 1024-based units and labels such as `KiB` and `GiB`. `si` uses 1000-based units and labels such as `KB` and `GB`. |
| `ndigits` | unset | Number of fractional digits for size filters and fixed-unit output, from 0 to 6. Unset keeps each place's built-in precision. |
| `space_before_unit` | `true` | Put a space between a number and its unit. |

These settings affect formatted sizes from modules and from template size filters. `gib`, `mib`, and `kib` are always binary. `gb`, `mb`, and `kb` follow `binary_prefix`. See [Templates](templates.md) for the filter table.

## Cache and privacy

Module data is cached in `/dev/shm/omni-fetch` on Linux, `/tmp/omni-fetch` on macOS, `$XDG_CACHE_HOME/omni-fetch` on FreeBSD, NetBSD, OpenBSD, and DragonFly (an unset or relative `XDG_CACHE_HOME` falls back to `/tmp/omni-fetch`), `%TEMP%\omni-fetch` on Windows, and `$PREFIX/tmp/omni-fetch` in Termux on Android (outside Termux it falls back to `$HOME/.cache/omni-fetch`, then `/data/local/tmp/omni-fetch`). The Linux path is tmpfs, so it doesn't survive a reboot. Some live modules are always collected fresh. `cache = false` or `--no-cache` disables cache reads and writes; `--no-cache` also skips freshness checks and lets `--network --no-cache` wait for the long network deadline. The cache is tied to the config file and package database state, so editing the config or installing packages invalidates affected records. Cache writes happen before output masking, so a privacy run doesn't store masked values in the cache.

`--privacy` masks the user and host name in `title`, the `users` module, IPv4, IPv6 and MAC addresses, serial numbers and other secret fields such as SSIDs and UUIDs, and home path segments in collected output and template variables. `$HOME` becomes `~`, other `/home/<name>`, `/media/<name>`, and `/run/media/<name>` segments become `***`, `env(USER)`, `env(LOGNAME)`, and `env(HOSTNAME)` become `***`, and `env(HOME)` becomes `~`. Values set directly in `[values]` and arbitrary text in the config aren't masked; `[format] command` output isn't masked either. In a `custom` template, only helper results such as `env()` pass through scrubbing, while literal template text stays as written. Masking applies to table, JSON, and export output. It doesn't hide network requests from the configured endpoints.

## Editor schema

`omni-fetch.schema.json` in the repository root is a JSON Schema for this file. `--print-config-schema` prints the same schema from the binary. Taplo-based editors (VS Code Even Better TOML, Zed, Neovim) use it for completion and validation when the config starts with a `#:schema` comment, which `--gen-config` writes for you. Quote strings and module IDs (`logo = "auto"`, `modules = ["os", "kernel"]`) so the file is valid TOML for the editor; bare values still run, they just get no hints. Details and the `[border]` caveat are in [Export and logos](export.md).

## CLI override order

CLI flags are applied after the config file and any selected user preset. Module selection has its own priority: `-m` / `--modules`, then CLI preset resolution (`-p`, `--all`, `--fast`), then config `preset`, config `fast`, and finally config `modules`. See [Presets](presets.md) for the exact order and merging rules.

`--theme`, `--logo`, `--logo-mini`, `--logo-top`, `--border`, `--border-title`, `--no-color`, `--privacy`, `--no-privacy`, `--show-errors`, `--key-language`, image flags, `--network`, `--media`, `--exclude`, and `--no-cache` control the corresponding behavior for one run.
