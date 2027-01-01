# omni-fetch

<img src="docs/images/banner-table.svg" alt="omni-fetch">

[English](README.md)

В реестре 89 модулей: система и загрузка, рабочий стол и терминал, оборудование, периферия, сеть, накопители и свои строки. Linux, macOS и Windows собраны как отдельные `cfg(target_os)`, не как Linux с заплатками. Android (aarch64, Termux) берёт Linux-коллекторы там, где интерфейсы ядра совпадают. iOS, iPadOS и tvOS (aarch64, только с джейлбрейком, экспериментально и без теста на реальном железе) берут Darwin-коллекторы macOS: sysctl и IOKit там, где устройство их отдаёт, и пустые строки там, где не отдаёт. Разделение на работающее и пустое повторяет iOS-порт fastfetch, адаптировано по лицензии MIT с указанием авторства в коде. У FreeBSD (x86_64) свой бэкенд в `src/platform/freebsd/`: sysctl для ОС, CPU, памяти, процессов, батареи и температуры, SMBIOS-переменные kenv для хоста, BIOS и корпуса, statfs для дисков, база pkg в SQLite для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. Кэш сессии учитывает `XDG_CACHE_HOME`. У NetBSD (x86_64) свой бэкенд в `src/platform/netbsd/`: sysctl для ОС, CPU, памяти, swap, процессов и безопасности, sysctl-узлы `machdep.dmi` для хоста, платы и BIOS, statvfs для дисков, база пакетов pkgsrc для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. У батареи, температуры CPU и типа корпуса читаемого sysctl-источника там нет, эти строки остаются пустыми. У OpenBSD (x86_64) свой бэкенд в `src/platform/openbsd/`: sysctl по числовому MIB для ОС, CPU, памяти, swap, процессов, хоста и безопасности, statvfs для дисков, база пакетов pkg_add для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. Батарея и температура CPU живут за интерфейсом hw.sensors, а для платы, BIOS и корпуса sysctl-узлов нет, эти строки остаются пустыми. У DragonFly (x86_64) свой бэкенд в `src/platform/dragonfly/`: sysctl для ОС, CPU, памяти, swap, процессов, безопасности, батареи и температуры, SMBIOS-переменные kenv для хоста, BIOS и корпуса, statvfs для дисков, база pkg в SQLite для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. Строки без читаемого источника остаются пустыми. У illumos (x86_64) свой бэкенд в `src/platform/illumos/`: название дистрибутива из `/etc/release`, платформа и производитель из sysinfo, модель CPU из CPUID, память из счётчиков страниц sysconf, swap из swapctl, процессы из procfs, statvfs для дисков, база пакетов IPS или pkgsrc для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. Для платы, BIOS, корпуса, батареи и температуры CPU простого читаемого источника там нет, эти строки остаются пустыми. У Haiku (x86_64) свой бэкенд в `src/platform/haiku/`: `get_system_info` для числа CPU, памяти, swap и числа команд, `get_cpu_info` для текущей частоты, модель CPU из CPUID, statvfs на загрузочном томе для дисков, файлы `.hpkg` в каталогах пакетов для подсчёта пакетов и общие POSIX-коллекторы для shell, терминала, локали, DNS и локального IP. Для платы, BIOS, корпуса, батареи, температуры CPU и load average простого читаемого источника там нет, эти строки остаются пустыми. Название устройства, SoC, семейство GPU и версию Android он читает из системных свойств: файлов, по которым эти строки собираются на Linux, Android обычному приложению не отдаёт. omni-fetch рисует компактную таблицу в терминале. JSON идёт отдельным режимом, а `--export` пишет SVG, HTML, PNG, JPG, GIF, BMP, PPM или обычный текст. Код на Rust. Внешняя зависимость одна, крейт `libc`.

В [релизах](https://github.com/Zukioralian/omni-fetch/releases) лежат Linux-тарболы (x86-64 и aarch64), `omni-fetch-macos-aarch64.tar.gz` (Apple Silicon), `omni-fetch-macos-x86_64.tar.gz` (Intel Mac), `omni-fetch-windows-x86_64-msvc.zip` `omni-fetch-android-aarch64.tar.gz` (Android arm64, для Termux), iOS- и tvOS-тарболы для устройств с джейлбрейком и `omni-fetch-freebsd-x86_64.tar.gz`. NetBSD, OpenBSD, DragonFly, illumos и Haiku собираются из исходников. В v0.1.1 архивы ещё назывались `omnifetch-*`.

## Возможности

<img src="docs/images/banner-feature-grid.svg" alt="Возможности omni-fetch">

- Таблица с темами, градиентами, рамкой, значками Nerd Font и подписями строк на русском или английском.
- JSON для скриптов. `--export shot.png` (или `.svg`, `.html`, `.jpg`, `.gif`, `.bmp`, `.ppm`, `.txt`), если снимок нужно куда-то отдать. Энкодеры встроенные, без image-крейта.
- ASCII-логотипы дистрибутивов, свой ASCII-арт из файла (`--logo-file`) и картинки через Kitty graphics, iTerm2 images или sixel; остальные терминалы получают chafa-рендер символами брайля и полублоками. Анимированные GIF/APNG-логотипы крутятся на kitty и iTerm2.
- Встроенные пресеты вроде `minimal`, `hardware`, `detailed`, `fastfetch`. Свои файлы пресетов лежат в каталоге конфигурации.
- Конфиг в подмножестве TOML: шаблоны значений, полосы прогресса, условные блоки, единицы измерения. JSON-схема (`omni-fetch.schema.json` или `--print-config-schema`) даёт редактору автодополнение и проверку.
- Сессионный кэш в `/dev/shm` на Linux, в `/tmp` на macOS, в `$XDG_CACHE_HOME/omni-fetch` на FreeBSD, NetBSD, OpenBSD, DragonFly, illumos и Haiku, в `%TEMP%\omni-fetch` на Windows и в `$PREFIX/tmp/omni-fetch` в Termux на Android. Сетевые модули только с `--network`, media/player только с `--media`; ни та, ни другая пара не попадает в `--all`. На Android `media` и `player` ничего не печатают: сессионной шины MPRIS там нет, спрашивать некого. `--privacy` маскирует поля для скриншотов.

Модули читают локальные интерфейсы ядра и системные файлы. В сеть ходят только `publicip` и `weather`. Без `--network` запросы не уходят, но свежая запись из кэша всё равно может попасть в вывод. Ограничения кэша и приватности лежат в разделе [Конфигурация](docs/ru/configuration.md).

`btrfs`, `zpool` и `lm` читают Linux procfs/sysfs. На macOS, Windows и Android у них нет поля в JSON. `--list-modules` помечает их `[Linux only]`. В обычном текстовом выводе и экспорте выбранные модули, которые ничего не дали, собираются в одну строку `Unavailable: ...` в конце, а нефатальные предупреждения в одну строку `Warnings: ...`. JSON сохраняет прежнюю форму и чистый stderr. Флаг `--show-errors` печатает подробную причину по каждому пустому модулю. `loadavg` есть только на Unix, поэтому на Windows он помечен `[Unix only]`.

## Установка

Скрипт установки спросит способ, папку и нужен ли алиас `fetch`:

```sh
curl -fsSL https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/install.sh | sh
```

На Windows:

```powershell
irm https://raw.githubusercontent.com/Zukioralian/omni-fetch/main/install.ps1 | iex
```

Через Cargo:

```sh
cargo install omni-fetch-rs
```

Крейт называется `omni-fetch-rs`, а ставится бинарник `omni-fetch`.

Homebrew:

```sh
brew install Zukioralian/tap/omni-fetch
```

mise:

```sh
mise use -g github:Zukioralian/omni-fetch
```

Scoop на Windows:

```powershell
scoop bucket add omni https://github.com/Zukioralian/scoop-bucket
scoop install omni/omni-fetch
```

Готовые архивы лежат на [странице релизов](https://github.com/Zukioralian/omni-fetch/releases). Распакуй архив и положи `omni-fetch` (или `omni-fetch.exe`) в `PATH`:

| Архив | Где бежит |
| --- | --- |
| `omni-fetch-linux-x86_64-musl-stable.tar.gz` | Linux x86-64, статическая musl |
| `omni-fetch-linux-aarch64-musl-stable.tar.gz` | Linux arm64, статическая musl |
| `omni-fetch-macos-aarch64.tar.gz` | macOS arm64 |
| `omni-fetch-macos-x86_64.tar.gz` | macOS x86-64 (Intel) |
| `omni-fetch-windows-x86_64-msvc.zip` | Windows x86-64 |
| `omni-fetch-android-aarch64.tar.gz` | Android arm64 (Termux) |
| `omni-fetch-ios-aarch64.tar.gz` | iOS/iPadOS arm64 (джейлбрейк) |
| `omni-fetch-tvos-aarch64.tar.gz` | tvOS arm64 (джейлбрейк) |
| `omni-fetch-freebsd-x86_64.tar.gz` | FreeBSD x86-64 |

GNU- и musl-сборки Linux и суммы лежат там же.

На странице релиза есть и пакеты. Для Linux лежат `.deb`, `.rpm` и `.apk` под amd64 и arm64. Для FreeBSD есть `.pkg` для `pkg add`. Для macOS есть установщик `.pkg` и образ `.dmg`. Для Windows есть установщик `.msi`. Установщики macOS и Windows без подписи кода, система на них ругается. Архивы остаются обычным способом скачать программу. В каждом архиве и пакете рядом с бинарником лежат man-страница, дополнения для шеллов и примеры пресетов. У файлов релиза есть provenance с подписью Sigstore. Проверка: `gh attestation verify <файл> --repo Zukioralian/omni-fetch`. SBOM в формате SPDX лежит на странице релиза как `omni-fetch-sbom.spdx.json`.

Из исходников:

```sh
git clone https://github.com/Zukioralian/omni-fetch
cd omni-fetch
cargo build --release
```

На NixOS используй флейк. GNU-архив релиза слинкован динамически под обычный Linux, и NixOS такие бинарники не запускает. Запуск без установки:

```sh
nix run github:Zukioralian/omni-fetch
```

Установка в пользовательский профиль:

```sh
nix profile install github:Zukioralian/omni-fetch
```

Клон также собирается из исходников. Команда `nix develop` в клоне даёт оболочку с Rust-тулчейном, а `nix build` собирает пакет:

```sh
git clone https://github.com/Zukioralian/omni-fetch
cd omni-fetch
nix develop
cargo build --release
./target/release/omni-fetch
```

На Android распакуй архив внутри Termux и положи бинарник в `PATH`, например `tar -xzf omni-fetch-android-aarch64.tar.gz -C $PREFIX/bin`. Строка `os` покажет версию Android и SDK level. В `host` будет маркетинговое название, если производитель его публикует, в `board` и `cpu` название SoC, `disk` покажет том `/data`, а `packages` посчитает пакеты Termux.

## Сборка и запуск

```sh
cargo build --release
./target/release/omni-fetch
```

На Windows файл называется `target/release/omni-fetch.exe`. Статическая сборка с musl и флаги под процессор хоста разобраны в разделе [Сборка](docs/ru/building.md). Полный замер процесса делает C-харнесс из раздела [Замеры](docs/ru/benchmarking.md).

## Примеры запуска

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

Полный список флагов печатает `omni-fetch --help`. Команды `omni-fetch --list-modules`, `--list-presets`, `--list-themes` и `--list-logos` показывают идентификаторы, пресеты, палитры и встроенные логотипы, которые знает бинарник. Man-страница лежит в `docs/man/omni-fetch.1`.

## Конфигурация

Файл настроек необязателен. Обычный путь: `~/.config/omni-fetch/config.toml` на Unix и `%APPDATA%\omni-fetch\config.toml` на Windows. Другой файл выбирают через `$OMNI_FETCH_CONFIG`, `$XDG_CONFIG_HOME` или `--config`. Короткий пример:

```toml
modules = ["title", "separator", "os", "kernel", "memory", "disk", "colors"]

[style]
theme = "nord"

[format]
memory = "{used} / {total} {bar} {pct}%"
```

Кривое значение даёт предупреждение, и берётся значение по умолчанию. `--check-config` проверяет файл, не собирая данные. `--gen-config -` печатает пример шаблона.

## Документация

| Документ | Содержимое |
| --- | --- |
| [Конфигурация](docs/ru/configuration.md) | Поиск файла, синтаксис, параметры, сеть, единицы, кэш и приватность |
| [Шаблоны](docs/ru/templates.md) | Выражения, фильтры, полосы, условия, арифметика и проверка |
| [Экспорт и логотипы](docs/ru/export.md) | Форматы экспорта, свой ASCII-логотип, схема для редактора |
| [Пресеты](docs/ru/presets.md) | Встроенные наборы, пользовательские файлы, порядок выбора и слияние |
| [Сборка](docs/ru/building.md) | Обычная и статическая сборка, проверки и замеры |
| [Замеры](docs/ru/benchmarking.md) | C-харнесс запуска, сверка stdout и `--timing` |

Английские страницы лежат в [docs/en/](docs/en/configuration.md). Если читаешь с той стороны, факты те же, формулировки другие.

## Роадмап

Порты запланированы по одной операционной системе на патч-релиз. Это план, а не список поддерживаемых систем, и сроков у него нет.

| Версия | Запланированный порт | Статус |
| --- | --- | --- |
| 0.2.1 | Android | Готово |
| 0.2.2 | iOS, iPadOS и tvOS, только с джейлбрейком. Экспериментально и без теста на реальном железе. Логика адаптирована из fastfetch по лицензии MIT с указанием авторства. Работа не гарантируется | Готово |
| 0.2.3 | FreeBSD | Готово |
| 0.2.4 | NetBSD | Готово |
| 0.2.5 | OpenBSD | Готово |
| 0.2.6 | DragonFly BSD | Готово |
| 0.2.7 | illumos | Не готово |
| 0.2.8 | Haiku | Не готово |
| 0.2.9 | Redox OS | Не готово |
| 0.2.10 | ReactOS | Не готово |
| 0.2.11 | Plan 9 / 9front | Не готово |
| 0.2.12 | AROS | Не готово |
| 0.3.0 | Следующее крупное обновление, после портов. Чем гуще лес, тем if else if else | Не готово |

Основной костяк оптимизации сделан под Linux. На других системах глубокой оптимизации может не быть вовсе. Она может появиться в будущих версиях, если у omni-fetch станет больше пользователей и найдутся люди, которые смогут тестировать эти системы на реальном железе и в своих окружениях. Без таких тестов угадывать быстрые пути бессмысленно.
