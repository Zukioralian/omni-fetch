# omnifetch

<img src="docs/images/banner-table.svg" alt="omnifetch">

[English](README.md)

В реестре 86 модулей: система и загрузка, рабочий стол и терминал, оборудование, периферия, сеть, накопители и свои строки. omnifetch читает эти данные на Linux, macOS и Windows и рисует компактную таблицу в терминале. JSON, SVG и HTML идут отдельными режимами. Код на Rust. Внешняя зависимость одна, крейт `libc`.

## Возможности

<img src="docs/images/banner-feature-grid.svg" alt="Возможности omnifetch">

- Таблица с темами, градиентами, рамкой, значками Nerd Font и подписями строк на русском или английском.
- JSON для скриптов, SVG или HTML, если снимок нужно куда-то отдать.
- ASCII-логотипы дистрибутивов и картинки в терминалах с протоколом Kitty или iTerm2; остальные получают текстовый логотип.
- Встроенные пресеты вроде `minimal`, `hardware`, `detailed`, `fastfetch`. Свои файлы пресетов лежат в каталоге конфигурации.
- Конфиг в подмножестве TOML: шаблоны значений, полосы прогресса, условные блоки, единицы измерения.
- Сессионный кэш в `/dev/shm` на Linux, в `/tmp` на macOS и в `%TEMP%\omnifetch` на Windows. Сетевые модули только с `--network`. `--privacy` маскирует поля для скриншотов.

Модули читают локальные интерфейсы ядра и системные файлы. В сеть ходят только `publicip` и `weather`. Без `--network` запросы не уходят, но свежая запись из кэша всё равно может попасть в вывод. Ограничения кэша и приватности лежат в разделе [Конфигурация](docs/ru/configuration.md).

`btrfs`, `zpool` и `lm` читают Linux procfs/sysfs. На macOS и Windows их нет в таблице и в JSON: пустую строку программа не печатает. `--list-modules` помечает их `[Linux only]`. `--all` эти три модуля просто не берёт. `loadavg` есть только на Unix, поэтому на Windows он помечен `[Unix only]` и тоже пропускается.

## Сборка и запуск

```sh
cargo build --release
./target/release/omnifetch
```

Статическая сборка с musl и флаги под процессор хоста разобраны в разделе [Сборка](docs/ru/building.md). Полный замер процесса делает C-харнесс из раздела [Замеры](docs/ru/benchmarking.md).

## Примеры запуска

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

Полный список флагов печатает `omnifetch --help`. Команды `omnifetch --list-modules`, `--list-presets` и `--list-themes` показывают идентификаторы, пресеты и палитры, которые знает бинарник.

## Конфигурация

Файл настроек необязателен. Обычный путь: `~/.config/omnifetch/config.toml` на Unix и `%APPDATA%\omnifetch\config.toml` на Windows. Другой файл выбирают через `$OMNIFETCH_CONFIG`, `$XDG_CONFIG_HOME` или `--config`. Короткий пример:

```toml
modules = [title, separator, os, kernel, memory, disk, colors]

[style]
theme = nord

[format]
memory = "{used} / {total} {bar} {pct}%"
```

Кривое значение даёт предупреждение, и берётся значение по умолчанию. `--check-config` проверяет файл, не собирая данные. `--gen-config -` печатает пример шаблона.

## Документация

| Документ | Содержимое |
| --- | --- |
| [Конфигурация](docs/ru/configuration.md) | Поиск файла, синтаксис, параметры, сеть, единицы, кэш и приватность |
| [Шаблоны](docs/ru/templates.md) | Выражения, фильтры, полосы, условия, арифметика и проверка |
| [Пресеты](docs/ru/presets.md) | Встроенные наборы, пользовательские файлы, порядок выбора и слияние |
| [Сборка](docs/ru/building.md) | Обычная и статическая сборка, проверки и замеры |
| [Замеры](docs/ru/benchmarking.md) | C-харнесс запуска, сверка stdout и `--timing` |

Английские страницы лежат в [docs/en/](docs/en/configuration.md). Если читаешь с той стороны, факты те же, формулировки другие.
