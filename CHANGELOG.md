# Changelog

## Unreleased

### English

- Release packages: deb, rpm and apk for Linux amd64 and arm64.
- Release package: pkg for FreeBSD x86-64.
- Release installers: pkg and dmg for macOS, msi for Windows. Both installers are unsigned.
- Archives and packages carry the man page, shell completions and example presets.
- Release files carry Sigstore build provenance. The release page holds an SPDX SBOM.
- FreeBSD `disk` percentage follows df. FreeBSD `swap` reports used space from `vm.swap_info`. Hidden directories no longer count as FreeBSD packages in the fallback layout.
- OpenBSD runs no longer abort in `current_exe` when an unknown logo is requested.
- FreeBSD `swap` reads used space through the `vm.swap_info` MIB with the device index appended, and the 64-bit `xswdev` record layout.
- External text stripping removes APC, DCS, PM and SOS string sequences and the 8-bit C1 forms of CSI, OSC, DCS, SOS, PM and APC, payloads included.
- An explicit `--image` with declared dimensions past 16,777,216 pixels is an error. The same cap applies before an image reaches a terminal protocol.
- A character cut in half by the `command` output cap no longer prints as U+FFFD.
- An explicit `--quotes-file` must be a readable regular file. `--json` cannot be combined with `--border`, `--border-title` or `--export`. Control characters in the `Warnings` row are escaped.
- A UTF-8 BOM no longer breaks the config, a `--logo-file` or the first `nameserver` in `/etc/resolv.conf`. Link-local IPv6 nameservers with a zone ID are accepted.
- An explicit `--image` rejects PNG files with a duplicate IHDR, a missing PLTE, an invalid bit depth or IDAT data that inflates past the declared scanlines. Interlaced Adam7 PNG files decode in the built-in decoder and pass the explicit check.
- The border frame caps at the terminal width, or 120 cells in a pipe, and wraps long rows inside the frame. A key wider than the frame wraps too, with the value below it. Wrapped values keep runs of spaces, and a style left open by a value is reset before the right edge.

### Русский

- Пакеты релиза: deb, rpm и apk для Linux amd64 и arm64.
- Пакет релиза: pkg для FreeBSD x86-64.
- Установщики релиза: pkg и dmg для macOS, msi для Windows. Оба установщика без подписи.
- В архивах и пакетах лежат man-страница, дополнения для шеллов и примеры пресетов.
- У файлов релиза есть provenance с подписью Sigstore. На странице релиза лежит SBOM в формате SPDX.
- Процент `disk` на FreeBSD считается по формуле df. `swap` на FreeBSD показывает занятое место из `vm.swap_info`. Скрытые каталоги больше не считаются пакетами FreeBSD в запасной раскладке.
- Запуск на OpenBSD больше не падает в `current_exe` при запросе неизвестного логотипа.
- `swap` на FreeBSD читает занятое место через MIB `vm.swap_info` с добавленным индексом устройства и 64-битной раскладкой записи `xswdev`.
- Очистка внешнего текста убирает строковые последовательности APC, DCS, PM и SOS и 8-битные C1-формы CSI, OSC, DCS, SOS, PM и APC вместе с payload.
- Явный `--image` с заявленными размерами больше 16 777 216 пикселей теперь ошибка. Тот же предел действует до передачи картинки протоколу терминала.
- Символ, разрезанный пределом вывода `command`, больше не печатается как U+FFFD.
- Явный `--quotes-file` должен быть читаемым обычным файлом. `--json` нельзя сочетать с `--border`, `--border-title` и `--export`. Управляющие символы в строке `Warnings` экранируются.
- UTF-8 BOM больше не ломает конфиг, `--logo-file` и первый `nameserver` в `/etc/resolv.conf`. Link-local IPv6 nameserver с zone ID принимается.
- Явный `--image` отклоняет PNG с дублем IHDR, без PLTE, с неверной глубиной бита и с IDAT, который разворачивается дальше заявленных строк пикселей. PNG с interlacing Adam7 декодируется встроенным декодером и проходит явную проверку.
- Рамка ограничена шириной терминала, а в pipe шириной 120 ячеек, и переносит длинные строки внутри рамки. Ключ шире рамки тоже переносится, значение идёт под ним. При переносе значения серии пробелов сохраняются, а незакрытый стиль значения сбрасывается перед правым краем.

## 0.2.3 - 2027-01-01

### English

- FreeBSD port (x86_64). A dedicated backend in `src/platform/freebsd/` reads `os` from `kern.osrelease`, `cpu` from `hw.model` and `hw.ncpu`, `memory` from `hw.physmem` and the `vm.stats.vm` page counters, `processes` from the `vm.vmtotal` thread queues, `host` from the SMBIOS kenv variables, `battery` and `cputemp` from the ACPI and CPU temperature sysctl nodes when present, `security` from `kern.securelevel`, and `disk` through statfs. Shell, terminal, editor, locale, users, datetime, load average, uptime, DNS, local IP, git, quote and devenv reuse the shared POSIX collectors. `packages` counts rows in the `packages` table of `/var/db/pkg/local.sqlite` through the built-in read-only SQLite parser, WAL sidecar included, and falls back to counting package directories in `/var/db/pkg` on layouts without that file. Rows without a readable source stay empty and join the `Unavailable` row. CI gained a FreeBSD job that cross-checks `x86_64-unknown-freebsd`.

- Fixes from the FreeBSD live test, most of them cross-platform: the border frame's bottom edge matches the top, `colors` prints plain blocks under `--no-color`, `NO_COLOR`, `TERM=dumb` and in JSON, `--gen-config-force` without `--gen-config` is an error, an unknown theme prints one hint, an unknown `--logo` name is an error instead of the generic art, the title falls back to the passwd user name under an empty environment, and `--network` puts `publicip` and `weather` with the network rows of `--all`. Counting SQLite rows no longer parses every record, so the pkg count skips the description overflow pages.

- More fixes from the same test series: an explicit `--image` file must be structurally valid, so header-plus-garbage GIF and JPEG files and truncated PNG files are errors; escape sequences in `$EDITOR` are stripped before display; a `command` that produces only whitespace prints no row; `--list-presets` marks an empty user preset invalid; a background grandchild left by `command` is killed with its process group instead of holding the run open; terminal names from the environment are capped at 64 characters.

- Linux test fixes: logo colour placeholders are only `$0` to `$7`, so `$99` in a custom logo stays literal; the `wm` row recognizes a MangoWC session instead of reporting a background compositor process; a pointing stick is not a touchpad, an accelerometer is not a gamepad, and one keyboard registering several input devices prints once; font names lose the doubled space after a comma; the `btrfs` percentage uses the same df formula as `disk`.

- The `command` shell now starts in its own session through `setsid` instead of a spawn-time process group, and whatever is left in that group after the shell exits is killed and waited out before the run returns. A background grandchild on FreeBSD no longer holds the output pipe open after the result has printed.

- Last fixes before the merge: plain custom logo art no longer ends with a stray colour reset after its raw escapes are stripped; `bios` and `chassis` read the SMBIOS kenv variables on FreeBSD; the FreeBSD session cache honours `XDG_CACHE_HOME`; `--show-errors` on a repeat `--all` run prints the absence reason first and the negative-cache note after it; the `shell` row follows the parent shell, so a run inside `csh` or `tcsh` reports that shell instead of the login shell; `--export` creates missing parent directories, like `--gen-config` already did. The FreeBSD CI job now cross-checks the tests as well.

- The release page carries a ready-made FreeBSD x86-64 archive, `omni-fetch-freebsd-x86_64.tar.gz`, built in CI against the FreeBSD 15.2 base system libraries. The install script picks it on FreeBSD amd64.

### Русский

- Порт на FreeBSD (x86_64). Отдельный бэкенд в `src/platform/freebsd/` читает `os` из `kern.osrelease`, `cpu` из `hw.model` и `hw.ncpu`, `memory` из `hw.physmem` и счётчиков страниц `vm.stats.vm`, `processes` из очередей потоков `vm.vmtotal`, `host` из SMBIOS-переменных kenv, `battery` и `cputemp` из sysctl-узлов ACPI и температуры CPU, когда они есть, `security` из `kern.securelevel`, а `disk` через statfs. Shell, терминал, редактор, локаль, пользователи, дата и время, load average, uptime, DNS, локальный IP, git, quote и devenv берут общие POSIX-коллекторы. `packages` считает строки таблицы `packages` в `/var/db/pkg/local.sqlite` встроенным read-only парсером SQLite, включая WAL-файл рядом, а на раскладках без этого файла считает каталоги пакетов в `/var/db/pkg`. Строки без читаемого источника остаются пустыми и попадают в строку `Unavailable`. В CI появилась FreeBSD-джоба с кросс-проверкой `x86_64-unknown-freebsd`.

- Исправления по живому тесту на FreeBSD, большинство кроссплатформенные: нижний край рамки совпадает с верхним, `colors` печатает обычные блоки при `--no-color`, `NO_COLOR`, `TERM=dumb` и в JSON, `--gen-config-force` без `--gen-config` теперь ошибка, неизвестная тема печатает одну подсказку, неизвестное имя `--logo` ошибка вместо общего арта, заголовок берёт имя пользователя из passwd при пустом окружении, а `--network` ставит `publicip` и `weather` к сетевым строкам `--all`. Подсчёт строк SQLite больше не парсит каждую запись, поэтому подсчёт pkg пропускает overflow-страницы описаний.

- Ещё исправления из той же серии тестов: явный файл `--image` должен быть структурно валидным, поэтому GIF и JPEG из заголовка с мусором и обрезанные PNG теперь ошибки; escape-последовательности в `$EDITOR` вырезаются перед выводом; `command`, давший только пробелы, не печатает строку; `--list-presets` помечает пустой пользовательский пресет как invalid; фоновый внук от `command` убивается вместе с группой процессов и не держит запуск открытым; имена терминала из окружения ограничены 64 символами.

- Исправления по тесту на Linux: плейсхолдеры цвета в логотипе только от `$0` до `$7`, поэтому `$99` в пользовательском логотипе остаётся как есть; строка `wm` узнаёт сессию MangoWC и не показывает фоновый процесс другого композитора; pointing stick не тачпад, акселерометр не геймпад, а одна клавиатура с несколькими input-устройствами печатается один раз; в именах шрифтов нет двойного пробела после запятой; процент `btrfs` считается по той же формуле df, что и `disk`.

- Shell модуля `command` теперь запускается в своей сессии через `setsid`, а не в группе процессов при спавне, и остаток этой группы после выхода shell убивается и дожидается перед завершением запуска. Фоновый внук на FreeBSD больше не держит выходной pipe открытым после печати результата.

- Последние исправления перед мержем: обычный пользовательский логотип больше не заканчивается лишним сбросом цвета после вырезания сырых escape-последовательностей; `bios` и `chassis` читают SMBIOS-переменные kenv на FreeBSD; кэш сессии на FreeBSD учитывает `XDG_CACHE_HOME`; `--show-errors` при повторном `--all` печатает сначала причину отсутствия, а пометку про negative cache после неё; строка `shell` следует за родительским shell, поэтому запуск внутри `csh` или `tcsh` показывает этот shell, а не логин-shell; `--export` создаёт недостающие родительские каталоги, как это уже делал `--gen-config`. FreeBSD-джоба в CI теперь кросс-проверяет и тесты.

- На странице релиза есть готовый архив для FreeBSD x86-64, `omni-fetch-freebsd-x86_64.tar.gz`, собранный в CI с библиотеками базовой системы FreeBSD 15.2. Установщик выбирает его на FreeBSD amd64.

## 0.2.2 - 2026-12-30

### English

- iOS, iPadOS and tvOS port (aarch64, jailbroken devices only). Experimental and untested on real hardware; support is not guaranteed. The Darwin backend shared with macOS does the work: `os` reads the marketing version from `kern.osproductversion` and names iPadOS by the device identifier, `host` and `chassis` read `hw.machine`, `packages` counts dpkg stanzas in the jailbreak bootstrap (`/var/jb` rootless or `/` rootful), `de` and `wm` print SpringBoard, and battery, GPU, disks, network and processes come from the same IOKit and sysctl sources as on macOS. Rows with no readable source on these devices stay empty and join the `Unavailable` row: Wi-Fi SSID, Bluetooth, camera, HID, display and resolution, brightness, CPU temperature, media and player, security, theme, icons, font, cursor, wallpaper, terminal font and theme, codec, containers, OpenCL and Vulkan. The split of what works and what stays empty follows fastfetch's iOS port, adapted under the MIT license with attribution in the code. CI gained iOS and tvOS jobs on macOS runners; archives are ad-hoc signed for jailbroken terminals and upload into the release on a tag without holding it up.

- Release archives grew variants: Windows aarch64 and x86 next to x86_64, each with a UPX build; Android armv7 and x86_64 next to aarch64; Linux riscv64 and armv7 musl and an x86_64 musl v4 nightly. macOS keeps plain archives, UPX does not work there.

### Русский

- Порт на iOS, iPadOS и tvOS (aarch64, только с джейлбрейком). Экспериментально и без теста на реальном железе, работа не гарантируется. Работу делает Darwin-бэкенд, общий с macOS: `os` читает маркетинговую версию из `kern.osproductversion` и называет iPadOS по идентификатору устройства, `host` и `chassis` читают `hw.machine`, `packages` считает записи dpkg в джейлбрейк-бутстрапе (`/var/jb` для rootless, `/` для rootful), `de` и `wm` печатают SpringBoard, а батарея, GPU, диски, сеть и процессы берутся из тех же источников IOKit и sysctl, что на macOS. Строки без читаемого источника на этих устройствах остаются пустыми и попадают в строку `Unavailable`: SSID Wi-Fi, Bluetooth, камера, HID, дисплей и разрешение, яркость, температура CPU, media и player, security, тема, иконки, шрифт, курсор, обои, шрифт и тема терминала, codec, containers, OpenCL и Vulkan. Разделение на работающее и пустое повторяет iOS-порт fastfetch, адаптировано по лицензии MIT с указанием авторства в коде. В CI появились iOS- и tvOS-джобы на macOS-раннерах; архивы подписываются ad-hoc для терминалов с джейлбрейком и на теге сами заливаются в релиз, не задерживая его.

- У релизных архивов появились варианты: Windows aarch64 и x86 рядом с x86_64, каждая сборка ещё и в UPX; Android armv7 и x86_64 рядом с aarch64; Linux riscv64 и armv7 musl и x86_64 musl v4 nightly. У macOS архивы обычные, UPX там не работает.

## 0.2.1 - 2026-12-30

### English

- Android port (aarch64, Termux). Where Android exposes the same kernel interfaces as Linux (`/proc`, `/sys`, `uname`, `statvfs`), the Linux collectors run as they are. Desktop session rows have no Android counterpart, so `wm`, `de`, `theme`, `icons`, `cursor`, `wallpaper`, `bootmgr`, `bios`, `tpm`, `chassis`, `containers` and `displayserver` print nothing. The Linux-only `btrfs`, `zpool` and `lm` stay skipped, and `media`/`player` are empty too: Android has no MPRIS session bus. The `[format] command` module works, Termux runs subprocesses fine.
- `os` prints `Android <release> [aarch64]` and puts the SDK level in `{sdk}`. `host` uses the marketing name when the vendor publishes one and keeps the model code in `{model}`. `board` names the SoC and platform. These rows read system properties: `__system_property_get` first, then `getprop`, then the build.prop files. The Android logo picks itself.
- `packages` counts Termux packages from dpkg under `$PREFIX`, and the cache now tracks that dpkg file for invalidation. `initsystem` prints `init`. `cpu` names the SoC and core layout, `cpuusage` falls back to `sysinfo` when `/proc/loadavg` is denied, and `disk` reports the `/data` volume instead of read-only system partitions. GPU, Vulkan and OpenGL ES rows read the driver properties. Battery, brightness, display and CPU temperature try direct sysfs paths; when SELinux denies them, the rows stay empty. On every OS, ordinary text and export output now collect empty selected modules into one `Unavailable: ...` row and non-fatal diagnostics into one `Warnings: ...` row, instead of separate stderr warnings. JSON keeps its old shape and a clean stderr. `--show-errors` still prints a reason per module, and `-m` with `--show-errors` rechecks the collector instead of answering from the negative cache.
- The session cache sits in `$PREFIX/tmp/omni-fetch` under Termux, and in `$HOME/.cache/omni-fetch` outside it.
- Internally, each OS backend now lives in its own `src/platform/<os>/` folder behind one dispatch interface, so the coming BSD and other ports add a folder instead of cfg branches across the shared code. Output does not change.
- CI gained an Android job (NDK r27). It builds `omni-fetch-android-aarch64.tar.gz` and, on a tag, uploads the archive into the release itself, so the release never waits for it. Same trick the macOS job already uses.

- Bug fixes across all platforms, found by audit before release. Windows: Winsock now initializes (public IP and weather were dead), Windows 11 no longer reports as Windows 10, monitors and Wi-Fi SSID come from the right APIs, touchpad/gamepad matching works, and GPU, disk, SMBIOS, battery and power-scheme rows stop inventing values. macOS: real SIP state, process lists past 512, 64-bit network counters without virtual-interface double counting, Retina pixel sizes, and no invented chassis, firmware, SSID or GPU. Linux: `/proc` files read to EOF, the disk row picks the best mount, git/quote/version are no longer cached as static, session and hotplug rows expire, FIFOs cannot hang a run, SQLite and HTTP/DNS answers are validated and capped, and external text is stripped of terminal escapes. Android: `top` is honestly unavailable under hidepid, display prefers DRM modes, CPU frequency is the maximum rather than the idle clock. CLI: unknown flags and missing values are errors instead of silence, invalid config values do not apply, and `--git` works with presets. Templates cap nesting depth, raster export caps dimensions instead of wrapping headers, and logo/image reads are size-capped.

### Русский

- Порт на Android (aarch64, Termux). Где у Android те же интерфейсы ядра, что у Linux (`/proc`, `/sys`, `uname`, `statvfs`), Linux-коллекторы работают как есть. Строкам рабочего стола на Android соответствовать нечему, поэтому `wm`, `de`, `theme`, `icons`, `cursor`, `wallpaper`, `bootmgr`, `bios`, `tpm`, `chassis`, `containers` и `displayserver` ничего не печатают. Linux-only `btrfs`, `zpool` и `lm` по-прежнему пропускаются, `media` и `player` тоже пустые: сессионной шины MPRIS на Android нет. Модуль `[format] command` работает, подпроцессы в Termux запускаются нормально.
- `os` печатает `Android <release> [aarch64]`, уровень SDK лежит в `{sdk}`. В `host` теперь маркетинговое название, если производитель его публикует, а код модели остался в `{model}`. `board` называет SoC и платформу. Эти строки читают системные свойства: сначала `__system_property_get`, потом `getprop`, потом файлы build.prop. Логотип Android выбирается сам.
- `packages` считает пакеты Termux по dpkg под `$PREFIX`, а кэш теперь следит за этим файлом dpkg и сбрасывается после установки пакетов. `initsystem` печатает `init`. `cpu` называет SoC и раскладку ядер, `cpuusage` берёт нагрузку из `sysinfo`, когда `/proc/loadavg` закрыт, а `disk` показывает том `/data` вместо системных разделов только для чтения. Строки GPU, Vulkan и OpenGL ES читают свойства драйвера. Батарея, яркость, дисплей и температура CPU пробуют прямые пути в sysfs; если SELinux их закрыл, строки остаются пустыми. На всех ОС обычный текстовый вывод и экспорт теперь собирают пустые выбранные модули в одну строку `Unavailable: ...`, а нефатальные предупреждения в одну строку `Warnings: ...`, вместо отдельных предупреждений в stderr. JSON сохраняет прежнюю форму и чистый stderr. `--show-errors` по-прежнему печатает причину по каждому модулю, а `-m` вместе с `--show-errors` перепроверяет коллектор, а не отвечает из негативного кэша.
- Сессионный кэш в Termux лежит в `$PREFIX/tmp/omni-fetch`, вне Termux в `$HOME/.cache/omni-fetch`.
- Внутри бэкенд каждой ОС теперь живёт в своей папке `src/platform/<os>/` за одним интерфейсом диспетчеризации, поэтому будущие порты на BSD и другие системы добавят папку, а не ветки cfg по общему коду. Вывод не меняется.
- В CI появилась Android-джоба (NDK r27). Собирает `omni-fetch-android-aarch64.tar.gz` и на теге сама заливает архив в релиз, релиз её не ждёт. Тот же приём, что уже работает у macOS-джобы.

- Исправления багов на всех платформах, найденные аудитом перед релизом. Windows: Winsock теперь инициализируется (публичный IP и погода были мертвы), Windows 11 больше не называется Windows 10, мониторы и Wi-Fi SSID берутся из правильных API, тачпад и геймпад снова матчатся, а строки GPU, диска, SMBIOS, батареи и схемы питания перестали выдумывать значения. macOS: настоящее состояние SIP, списки процессов дальше 512, 64-битные сетевые счётчики без двойного подсчёта виртуальных интерфейсов, пиксельные размеры Retina и никакого выдуманного шасси, прошивки, SSID или GPU. Linux: файлы `/proc` читаются до EOF, строка диска выбирает лучший mount, git/quote/version больше не кэшируются как статика, сессионные и hotplug-строки протухают, FIFO не вешает запуск, ответы SQLite и HTTP/DNS проверяются и ограничены, а из внешнего текста вырезаются терминальные escape-последовательности. Android: `top` честно недоступен под hidepid, дисплей предпочитает режимы DRM, частота CPU максимальная, а не idle. CLI: неизвестные флаги и пропущенные значения теперь ошибки, а не молчание, неверные значения конфига не применяются, `--git` работает с пресетами. Шаблоны ограничивают глубину вложенности, растровый экспорт ограничивает размеры вместо переполнения заголовков, чтение логотипов и картинок ограничено по размеру.

## 0.2.0 — 2026-12-29

### English

- `packages` counts many more managers, following fastfetch's methods without subprocesses: rpm and rum (own read-only SQLite parser over `rpmdb.sqlite`, `gpg-pubkey` excluded), moss, soar, nix (profile manifests, no `nix-store` call), guix, brew (Linuxbrew), cargo, pipx, am/appman, AppImage (ELF magic), install-release, crux, kiss, pkgtool, porg, opkg, sorcery, linglong, pacstall, pisi, pkgsrc, cards, tce, lpkg/lpkgbuild, paludis. Nix counts explicitly installed profile elements, not the requisites closure, so its number is lower than fastfetch's on NixOS.
- SVG/HTML export is coloured now: SGR (16/256/truecolor, bold, dim, italic, underline, backgrounds) becomes span/tspan styles, style carries across lines, SVG width follows the longest visible line.
- New `npu` module (87 modules total): accel subsystem devices from `/sys/class/accel` — AMD XDNA, Intel AI Boost, Qualcomm Cloud AI, Habana Gaudi, Apple ANE on Asahi.
- `--list-logos` prints embedded distro logos; `--completion` gained PowerShell and is documented in `--help`; man page in `docs/man/omni-fetch.1`.
- Releases: Linux aarch64 musl and Intel Mac (`omni-fetch-macos-x86_64.tar.gz`) archives added; duplicate nightly Linux variants trimmed.
- New `media` and `player` modules (89 modules total), gated behind `--media` like network modules behind `--network`: now playing via MPRIS over the session D-Bus on Linux, `playerctl` fallback, short `[media] timeout_ms` deadline, never cached, not in the default set or `--all`.
- `[format] command` now runs with a hard `[command] timeout_ms` deadline (default 1000 ms, child killed on expiry), takes the first non-empty output line, and uses `cmd /C` on Windows. Warning: a config with `[format] command` executes shell code — only use trusted configs.
- Sixel image logos: `--image-protocol sixel` (auto-detected on foot/mlterm and friends) with a built-in PNG decoder and sixel encoder, no new dependencies.
- Oversized logos (over 32 lines or 65 cells wide, e.g. Void at 36 × 82) now render as the same distro's mini variant when one exists, on wide terminals and in pipes/exports too, not only on narrow terminals.
- Chafa image logos: `--image-protocol chafa` renders a PNG/GIF/APNG logo as braille and half-block text cells with truecolor, and is now the `auto` fallback in terminals without a graphics protocol (including tmux) instead of the ASCII logo.
- Fewer Linux-only rows: `media`/`player` now work on macOS (MediaRemote; release archives embed an Info.plist and are ad-hoc signed as `com.apple.omni-fetch`, so `--media` works on macOS 15.4+ without a helper, while a from-source build needs `media-control`/`nowplaying-cli` or a manual re-sign) and Windows (SMTC); `cputemp` on macOS (SMC) and Windows (ACPI thermal zone via PerfLib); `diskio` on macOS (IOBlockStorageDriver statistics) and Windows (`IOCTL_DISK_PERFORMANCE`); `brightness` on macOS (DisplayServices) and Windows (WMI panel + DDC/CI). Still Linux-only by design: `btrfs`, `zpool`, `lm`; `loadavg` stays Unix-only (Windows has no honest equivalent).
- Windows `touchpad`/`gamepad` no longer both list the whole HID class: devices are told apart by RawInput top-level collection usage (digitizer 0x0D/0x05 touchpad, generic desktop 0x01/0x04-0x05 gamepad), generic names like "USB Input Device" are dropped, and a machine without either shows no row.
- Animated GIF/APNG logos: on kitty the frames are decoded with built-in GIF/APNG decoders, uploaded as animation frames, and played by the terminal itself; iTerm2 animates on its own; sixel and chafa show the first frame.

- Raster and text export: `--export` now writes PNG, JPG, GIF, BMP, PPM and plain text next to SVG/HTML, format by extension, bare format name to stdout. Encoders and the bitmap font are built in, still one dependency. An unknown extension is an error instead of a silent SVG file. No WebP/AVIF: those encoders are too large for the one-dependency rule.
- Custom ASCII logo from a file: `--logo-file PATH` or `logo_file` in the config, `$1`..`$7` colour placeholders, raw escapes stripped, never downgraded to a mini variant.
- Config editor hints: `omni-fetch.schema.json` plus `--print-config-schema`; `--gen-config` writes a `#:schema` comment and quoted strings so Taplo-based editors complete module IDs, themes and value ranges.
- Documentation: new Export and logos page in English and Russian, configuration pages gained the schema section and the missing `[command]`/`[media]` section names.
- Smaller binary: embedded logos are deflated per logo at build time (only the shown one is inflated), the config schema and raster export font are embedded deflated too, and so are the help text, shell completion scripts, sample config and built-in quotes (one shared blob, inflated only on demand). Preset module lists are stored as joined strings and the logo index is packed to 7 bytes per row. All hash maps use the built-in fast hasher instead of SipHash, so the SipHash and random-key code is gone. The nightly musl release variant builds std with `panic=immediate-abort`, and a separate `-upx` archive is published next to the musl stable one.

### Русский

- `packages` считает намного больше менеджеров, по методам fastfetch и без внешних процессов: rpm и rum (свой read-only парсер SQLite по `rpmdb.sqlite`, `gpg-pubkey` исключён), moss, soar, nix (манифесты профилей, без вызова `nix-store`), guix, brew (Linuxbrew), cargo, pipx, am/appman, AppImage (magic ELF), install-release, crux, kiss, pkgtool, porg, opkg, sorcery, linglong, pacstall, pisi, pkgsrc, cards, tce, lpkg/lpkgbuild, paludis. Nix считает явно установленные элементы профилей, а не closure зависимостей, поэтому цифра на NixOS ниже, чем у fastfetch.
- Экспорт SVG/HTML теперь цветной: SGR (16/256/truecolor, bold, dim, italic, underline, фоны) превращается в стили span/tspan, стиль переносится между строками, ширина SVG следует за самой длинной видимой строкой.
- Новый модуль `npu` (всего 87 модулей): устройства accel-подсистемы из `/sys/class/accel` — AMD XDNA, Intel AI Boost, Qualcomm Cloud AI, Habana Gaudi, Apple ANE на Asahi.
- `--list-logos` печатает встроенные логотипы; в `--completion` добавлен PowerShell, сам флаг теперь есть в `--help`; man-страница в `docs/man/omni-fetch.1`.
- Релизы: добавлены архивы Linux aarch64 musl и Intel Mac (`omni-fetch-macos-x86_64.tar.gz`); дублирующие nightly-варианты Linux урезаны.
- Новые модули `media` и `player` (всего 89 модулей), закрыты флагом `--media`, как сетевые флагом `--network`: now playing по MPRIS через сессионную D-Bus на Linux, fallback на `playerctl`, короткий тайм-аут `[media] timeout_ms`, без кэша, не в дефолтном наборе и не в `--all`.
- `[format] command` теперь выполняется с жёстким тайм-аутом `[command] timeout_ms` (по умолчанию 1000 мс, по истечении процесс убивается), берёт первую непустую строку вывода и использует `cmd /C` на Windows. Предупреждение: конфиг с `[format] command` выполняет код оболочки — только доверенные конфиги.
- Sixel-логотипы: `--image-protocol sixel` (auto определяется на foot/mlterm и подобных) со встроенным PNG-декодером и sixel-энкодером, без новых зависимостей.
- Слишком большие логотипы (больше 32 строк или 65 колонок, например Void 36 × 82) теперь рендерятся mini-вариантом того же дистрибутива, если он есть, в том числе на широком терминале и в пайпах/экспорте, а не только на узком терминале.
- Chafa-логотипы: `--image-protocol chafa` рисует PNG/GIF/APNG-логотип символами брайля и полублоками с truecolor и теперь является откатом `auto` в терминалах без графического протокола (включая tmux) вместо ASCII-логотипа.
- Меньше Linux-only строк: `media`/`player` теперь работают на macOS (MediaRemote; в релизные архивы вшит Info.plist и бинарник ad-hoc подписан как `com.apple.omni-fetch`, поэтому `--media` на macOS 15.4+ работает без helper, а сборке из исходников нужен `media-control`/`nowplaying-cli` или ручная переподпись) и Windows (SMTC); `cputemp` на macOS (SMC) и Windows (ACPI thermal zone через PerfLib); `diskio` на macOS (статистика IOBlockStorageDriver) и Windows (`IOCTL_DISK_PERFORMANCE`); `brightness` на macOS (DisplayServices) и Windows (WMI-панель + DDC/CI). Linux-only по смыслу остались `btrfs`, `zpool`, `lm`; `loadavg` по-прежнему Unix-only (честного аналога на Windows нет).
- Windows `touchpad`/`gamepad` больше не показывают оба весь HID-класс: устройства различаются по usage top-level collection RawInput (digitizer 0x0D/0x05 тачпад, generic desktop 0x01/0x04-0x05 геймпад), мусорные имена вроде "USB Input Device" отбрасываются, а на машине без того и другого строки нет.
- Анимированные GIF/APNG-логотипы: на kitty кадры декодируются встроенными GIF/APNG-декодерами, загружаются как кадры анимации и крутятся самим терминалом; iTerm2 анимирует сам; sixel и chafa показывают первый кадр.

- Растровый и текстовый экспорт: `--export` теперь пишет PNG, JPG, GIF, BMP, PPM и обычный текст рядом с SVG/HTML, формат по расширению, голое имя формата в stdout. Энкодеры и bitmap-шрифт встроенные, зависимость по-прежнему одна. Неизвестное расширение дает ошибку вместо молчаливого SVG. WebP/AVIF нет: энкодеры слишком большие для правила одной зависимости.
- Свой ASCII-логотип из файла: `--logo-file PATH` или `logo_file` в конфиге, плейсхолдеры цвета `$1`..`$7`, сырые escape-последовательности вырезаются, на mini-вариант не меняется.
- Подсказки редактора для конфига: `omni-fetch.schema.json` и `--print-config-schema`; `--gen-config` пишет комментарий `#:schema` и строки в кавычках, чтобы редакторы на Taplo дополняли идентификаторы модулей, темы и диапазоны значений.
- Документация: новая страница про экспорт и логотипы на английском и русском, в конфигурацию добавлены раздел про схему и недостающие имена секций `[command]`/`[media]`.
- Меньше бинарник: встроенные логотипы сжимаются по одному при сборке (распаковывается только показанный), схема конфига и шрифт растрового экспорта тоже встроены сжатыми, как и текст помощи, скрипты completion, пример конфига и встроенные цитаты (один общий блоб, распаковка только по требованию). Списки модулей пресетов хранятся склеенными строками, индекс логотипов упакован до 7 байт на строку. Все хэш-карты используют встроенный быстрый хэшер вместо SipHash, код SipHash и генерации случайных ключей ушёл из бинарника. Nightly musl-вариант релиза собирает std с `panic=immediate-abort`, рядом с musl stable публикуется отдельный `-upx` архив.

## Unreleased

### English

- Renamed the binary, crate, GitHub repo, config directory, cache directory, env vars, and docs from `omnifetch` to `omni-fetch`. Repo is `https://github.com/Zukioralian/omni-fetch`. Config path is `~/.config/omni-fetch/config.toml` (or `%APPDATA%\omni-fetch\config.toml`). Cache is `/dev/shm/omni-fetch`, `/tmp/omni-fetch`, or `%TEMP%\omni-fetch`. Tagged releases pack `omni-fetch-*` archives.

### Русский

- Бинарник, крейт, GitHub-репо, каталог конфига, кэш, переменные окружения и документация переименованы из `omnifetch` в `omni-fetch`. Репо: `https://github.com/Zukioralian/omni-fetch`. Конфиг: `~/.config/omni-fetch/config.toml` (или `%APPDATA%\omni-fetch\config.toml`). Кэш: `/dev/shm/omni-fetch`, `/tmp/omni-fetch` или `%TEMP%\omni-fetch`. Теги пакуют архивы `omni-fetch-*`.

## 0.1.1 — 2026-12-27

### English

- Ported to macOS.
- Ported to Windows.
- Added a `windows-latest` CI job (clippy, tests, release smoke).
- Added `omnifetch-windows-x86_64-msvc.zip` to the GitHub release, next to the Linux tarballs.
- Added `omnifetch-macos-aarch64.tar.gz` to the GitHub release. The `macos-latest` job now packs that tarball for tagged `v*` releases.
- On Windows, `packages` now counts winget, Chocolatey, Scoop, MSYS2, and Microsoft Store.
- On Windows, config is `%APPDATA%\omnifetch\config.toml` and the session cache is `%TEMP%\omnifetch`.
- On Windows, `btrfs`, `zpool`, and `lm` are `[Linux only]` and drop out of the table, JSON, and `--all`. `loadavg` is `[Unix only]`.

### Русский

- Портирован на macOS.
- Портирован на Windows.
- Добавлена CI-джоба `windows-latest` (clippy, тесты, дымовой release).
- В GitHub Release добавлен `omnifetch-windows-x86_64-msvc.zip` рядом с Linux-тарболами.
- В GitHub Release добавлен `omnifetch-macos-aarch64.tar.gz`. Джоба `macos-latest` теперь пакует этот тарболл на тегах `v*`.
- На Windows `packages` считает winget, Chocolatey, Scoop, MSYS2 и Microsoft Store.
- На Windows конфиг: `%APPDATA%\omnifetch\config.toml`, кэш сессии: `%TEMP%\omnifetch`.
- На Windows `btrfs`, `zpool` и `lm` помечены `[Linux only]` и не попадают в таблицу, JSON и `--all`. `loadavg` — `[Unix only]`.
