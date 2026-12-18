# Changelog

Изменения репозитория DDS 48–52 МГц: плата, прошивка, DDS Studio. Формат: [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/).
Версия проекта — [SemVer](https://semver.org/lang/ru/); у частей свои версии (см. [VERSION_MANAGEMENT.md](VERSION_MANAGEMENT.md)).
Подробные журналы частей: [studio/CHANGELOG.md](studio/CHANGELOG.md), [firmware/README.md](firmware/README.md), [docs/REVISION_F.md](docs/REVISION_F.md).

## [Unreleased]

### Добавлено
- Прошивка **1.1.1**: проверка КС ПЗУ при старте, как `ROMTest()` в PriborTL7 (сумма слов flash `0x00000–0x1FFFD` против эталона в `0x1FFFE`, строка лога `[rom]`, ошибка не останавливает прибор); unit-тест на ПК.
- DDS Studio **0.4.1**: экран «Правка кода» — правка, сборка и прошивка через Code Master (Windows, ярлык CodeMaster-96 с рабочего стола) или Atmel-ICE; КС ПЗУ в конце прошивки (`_csReal.bin`, `_cs.bin`). Подробно — [studio/CHANGELOG.md](studio/CHANGELOG.md).

### Исправлено
- Прошивка собирается avr-gcc 14: в `src/app/remote.c` подключён `<avr/pgmspace.h>`.

## [1.1.0] - 2026-12-12

Состав: плата **ревизия F**, прошивка **1.1.0**, DDS Studio **0.3.1**.

### Добавлено
- План развития по версиям с отметками о проверке: [ROADMAP.md](ROADMAP.md).
- DDS Studio **0.3.1**: установщик Windows с ярлыком на рабочем столе.

### Изменено
- DDS Studio **0.3.0**: настольное приложение переписано на egui (без WebView и Node), Tauri удалён, веб-режим остался. Подробно — [studio/CHANGELOG.md](studio/CHANGELOG.md).

## [1.0.0] - 2026-11-09

Первая версия проекта с единым учётом версий. Состав: плата **ревизия F**, прошивка **1.1.0**, DDS Studio **0.2.0**.

### Добавлено
- Единый источник версий `config/version.json` и `tools/update_version.py` (status, sync, bump, firmware, board, studio).
- DDS Studio 0.2.0: раздел «Ревизии платы» и разработчик в боковой панели.
- MCP-сервер Konnect для KiCad 10 описан в навыках `pcb-design-pipeline` и `pcb-revision-eco`.
- CI: ручной запуск собирает установщики macOS (universal) и Windows x64.
- Шпаргалка [ECO_STUDIO_ШПАРГАЛКА.md](ECO_STUDIO_ШПАРГАЛКА.md).
