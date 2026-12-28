# Сборка

[English](../en/building.md) | [README](../../README.ru.md)

omni-fetch собирается через Cargo. Цели: Linux, macOS и Windows (`cfg(target_os = "linux")` / `cfg(target_os = "macos")` / `cfg(target_os = "windows")`). Внешняя зависимость одна, крейт `libc`; остальное берётся из стандартной библиотеки Rust. На macOS коллекторы ходят в sysctl, IOKit и POSIX API, а не в procfs и sysfs. На Windows коллекторы ходят в Win32: RtlGetVersion, реестр, SMBIOS, GlobalMemoryStatusEx, Toolhelp32, буквы дисков. DXGI, SetupAPI и похожие библиотеки подгружаются только если выбран соответствующий модуль.

Если собирать не хочется, в [GitHub Releases](https://github.com/Zukioralian/omni-fetch/releases) лежат Linux-тарболы, `omni-fetch-macos-aarch64.tar.gz` для Apple Silicon и `omni-fetch-windows-x86_64-msvc.zip`. Intel Mac собирается локально: `cargo build --release`. Теги `v*` CI кладёт под этими именами. В v0.1.1 архивы ещё назывались `omnifetch-*`.

## Требования

Нужен rustc и cargo с поддержкой редакции 2024. Проверки версии 0.1.0 шли на `rustc 1.100.1` и `cargo 1.100.1`. `cargo` и `rustup` должны быть в `PATH`. Для статической сборки с musl ещё нужна цель musl у того набора, которым запускаешь команду.

## Обычная сборка

Из корня репозитория:

```sh
cargo build --release
./target/release/omni-fetch
```

Готовый файл лежит в `target/release/omni-fetch`.

Файл `.cargo/config.toml` в репозитории ставит `-C target-cpu=native` для обычной цели на этой машине. Собранный файл может взять инструкции процессора, на котором его собрали, и не стартануть на более старом CPU. Собирай на машине с подходящим базовым набором или бери флаги цели musl ниже, если файл должен ездить по другим машинам x86-64.

Профиль release в `Cargo.toml` задаёт `opt-level = "s"`, полную оптимизацию на этапе компоновки, одну единицу генерации кода, `panic = "abort"` и срез символов. Скрипт `build.rs` на компиляции вшивает графику логотипов из `assets/` в сгенерированные таблицы. Правка файлов в `assets/` или самого `build.rs` пересобирает эти таблицы.

## Статическая сборка с musl

Этот путь только для Linux. Поставь цель musl и собери:

```sh
rustup +nightly target add x86_64-unknown-linux-musl
cargo +nightly build --release --target x86_64-unknown-linux-musl
```

Готовый файл лежит в `target/x86_64-unknown-linux-musl/release/omni-fetch`. Эта команда проходила проверки версии 0.1.0.

Для цели musl `.cargo/config.toml` ставит другие флаги, чем для обычной сборки:

- `target-cpu=x86-64-v2` поднимает выбор инструкций выше базового x86-64, но не забирает все фичи процессора, на котором идёт сборка. Готовому файлу нужен процессор с x86-64-v2.
- `relocation-model=static` собирает образ `ET_EXEC` без динамических релокаций. Основной исполняемый файл теряет ASLR, стек и mmap его сохраняют. Убери флаг, и вернётся статическая компоновка PIE.
- `--gc-sections`, `-z noseparate-code` и `--build-id=none` режут неиспользуемые секции и размер образа.
- `force-unwind-tables=no` и `--no-eh-frame-hdr` выкидывают метаданные раскрутки из musl-образа release. Хостовый `cargo test` остаётся на цели GNU и держит обычные таблицы.

Файл для musl слинкован статически: динамический загрузчик и системная libc ему не нужны. Во время работы он всё равно читает локальные файлы procfs, sysfs и другие системные интерфейсы.

## Проверки

В текущем дереве проходят такие команды:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Тесты покрывают библиотеку и исполняемый файл. Формат и предупреждения не заменяют живой вывод, диагностику конфига, JSON, маскировку приватности и работу кэша. Linux-джобы остаются на Ubuntu. Джоба `macos-latest` собирает Darwin-коллекторы с `target_os`, гоняет короткий дымовой запуск и пакует `omni-fetch-macos-aarch64.tar.gz`. Джоба `windows-latest` делает то же для Windows и пакует `omni-fetch-windows-x86_64-msvc.zip` с `target-cpu=x86-64-v2`. Тег `v*` на GitHub Release кладёт Linux-тарболы, macOS-тарболл и этот zip.

Быстрая локальная проверка:

```sh
cargo run --release -- --list-modules
cargo run --release -- --help
cargo run --release -- --gen-config - > /tmp/omni-fetch-example.toml
cargo run --release -- --config /tmp/omni-fetch-example.toml --check-config
cargo run --release -- --json
```

Команда `--gen-config -` печатает пример шаблона в стандартный вывод. Сгенерированный файл должен пройти `--check-config`.

## Замеры производительности

Полный замер процесса, сверка stdout и ограничения `--timing` лежат в разделе [Замеры](benchmarking.md). Собери C-харнесс и замерь musl-файл:

```sh
clang -O2 -Wall -Wextra -o bench/harness bench/harness.c
bench/harness --warmup 50 --runs 200 -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none
```

На macOS этот musl-таргет не собирается: там обычный `cargo build --release` и тот же харнесс, только без `--cpu`. На Windows то же самое: `cargo build --release` пишет `target/release/omni-fetch.exe`. C-харнесс POSIX-ный, поэтому на Windows смотри `--timing` или внешние часы.
