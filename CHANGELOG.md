# Changelog

## 0.1.1 — 2026-12-27

### English

- Added Windows as a first-class target (`cfg(target_os = "windows")`).
- Added a `windows-latest` CI job (clippy, tests, release smoke).
- Added `omnifetch-windows-x86_64-msvc.zip` to the GitHub release, next to the Linux tarballs.
- On Windows, `packages` now counts winget, Chocolatey, Scoop, MSYS2, and Microsoft Store.
- On Windows, config is `%APPDATA%\omnifetch\config.toml` and the session cache is `%TEMP%\omnifetch`.
- On Windows, `btrfs`, `zpool`, and `lm` are `[Linux only]` and drop out of the table, JSON, and `--all`. `loadavg` is `[Unix only]`.
- macOS binaries are not attached to this tag; they can be uploaded to the same release later.

### Русский

- Добавлена полноценная цель Windows (`cfg(target_os = "windows")`).
- Добавлена CI-джоба `windows-latest` (clippy, тесты, дымовой release).
- В GitHub Release добавлен `omnifetch-windows-x86_64-msvc.zip` рядом с Linux-тарболами.
- На Windows `packages` считает winget, Chocolatey, Scoop, MSYS2 и Microsoft Store.
- На Windows конфиг: `%APPDATA%\omnifetch\config.toml`, кэш сессии: `%TEMP%\omnifetch`.
- На Windows `btrfs`, `zpool` и `lm` помечены `[Linux only]` и не попадают в таблицу, JSON и `--all`. `loadavg` — `[Unix only]`.
- Сборки macOS в этом теге нет; их можно долить в тот же релиз позже.
