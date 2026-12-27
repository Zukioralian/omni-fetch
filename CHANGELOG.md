# Changelog

## 0.1.1

### English

Windows is a first-class target now, the same way macOS already was. Collectors talk to Win32 (RtlGetVersion, registry, SMBIOS, GlobalMemoryStatusEx, Toolhelp32, drive letters) instead of pretending to be Linux. The default table does not load COM, WMI, DXGI, or SetupAPI unless you ask for those modules.

Config lives in `%APPDATA%\omnifetch\config.toml`. The session cache is `%TEMP%\omnifetch`. `btrfs`, `zpool`, and `lm` stay in `--list-modules` as `[Linux only]` and drop from the table, JSON, and `--all`. `loadavg` is Unix-only. Packages count winget, Chocolatey, Scoop, MSYS2, and Store installs.

CI runs on `windows-latest` next to Ubuntu and macOS.

### Русский

Windows теперь такая же полноценная цель, как macOS. Коллекторы ходят в Win32 (RtlGetVersion, реестр, SMBIOS, GlobalMemoryStatusEx, Toolhelp32, буквы дисков) и не притворяются Linux. В обычной таблице нет COM, WMI, DXGI и SetupAPI, пока эти модули сами не выбраны.

Конфиг: `%APPDATA%\omnifetch\config.toml`. Кэш сессии: `%TEMP%\omnifetch`. `btrfs`, `zpool` и `lm` остаются в `--list-modules` как `[Linux only]` и не попадают в таблицу, JSON и `--all`. `loadavg` только для Unix. Пакеты считаются из winget, Chocolatey, Scoop, MSYS2 и Microsoft Store.

CI гоняет `windows-latest` рядом с Ubuntu и macOS.
