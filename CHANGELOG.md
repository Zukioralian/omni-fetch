# Changelog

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
