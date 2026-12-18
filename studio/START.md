# START — от нуля до прошивки из DDS Studio

Короткий путь: поставить инструменты, открыть экран **«Правка кода»**, поправить прошивку
контроллера D2 (1887ВЕ7Т), собрать её и прошить. Подробности: [EGUI.md](EGUI.md) (устройство
приложения), [../firmware/README.md](../firmware/README.md) (прошивка, первое подключение платы),
[../USER_GUIDE.md](../USER_GUIDE.md) (работа с платой).

## 1. Инструменты

| Что | macOS | Windows |
|---|---|---|
| Rust (для сборки студии) | `curl https://sh.rustup.rs -sSf \| sh` | `winget install Rustlang.Rustup` + VS Build Tools (C++) |
| CMake и Ninja | `brew install cmake ninja` | `winget install Kitware.CMake Ninja-build.Ninja` |
| avr-gcc | `brew tap osx-cross/avr`, затем `brew install osx-cross/avr/avr-gcc@14` | Microchip AVR 8-bit Toolchain; путь — в `AVR_TOOLCHAIN_DIR` |
| avrdude 7.1+ (только путь Atmel-ICE) | `brew install avrdude` | `winget install avrdudes.avrdude` |

Если Homebrew отказывается ставить avr-gcc со словами «untrusted tap», tap `osx-cross/avr`
нужно один раз пометить доверенным: решение за вами, команду Homebrew подсказывает в той же ошибке.

Студия, запущенная из Finder или Dock, не видит PATH терминала, поэтому сама ищет программы
ещё и в `/opt/homebrew/bin` и `/usr/local/bin`. Значки **cmake / avr-gcc / avrdude** вверху экрана
зелёные, когда программа найдена; кнопка ⟳ проверяет заново.

## 2. Запуск студии

```bash
cargo run --release -p dds-egui        # из папки studio
```

или установленное приложение (`python3 build_macos.py` → `release/vX.Y.Z/DDS Studio.app`).
Экран **«Правка кода»** — второй в меню (⌘/Ctrl + 2). Папку прошивки студия находит сама
(`../firmware` рядом с исходниками студии или `~/Project/DDS/firmware`); другую можно выбрать в «Настройках».

## 3. Правка

- Файлы слева: `src`, `tests`, `config`, CMake. Щелчок открывает файл в студии.
- **Правая кнопка мыши** на файле: открыть в студии, во внешнем редакторе, показать в Finder/Проводнике, скопировать путь.
  На тексте: сохранить, открыть текущую строку во внешнем редакторе, собрать, собрать и прошить.
- Внешний редактор выбирается в «Настройках»: Zed, VS Code, Cursor, TextEdit/Блокнот или своя
  команда с `{file}` и `{line}` (например `code -g {file}:{line}`).
- **Автосборка**: сборка после каждого сохранения — в студии или во внешнем редакторе
  (студия раз в секунду смотрит время изменения файлов `src` и `CMakeLists.txt`).
- ⌘/Ctrl+S — сохранить, ⌘/Ctrl+B — собрать, ⌘/Ctrl+Shift+B — главная кнопка (⚡).
- Ошибку компилятора в «Выводе сборки» можно щёлкнуть — откроется файл на этой строке.

## 4. Сборка и прошивка: два пути

Сборка всегда одна и та же — пресеты прошивки `avr-debug` (лог UART, JTAG) или `avr-release`
(серийная): `cmake --preset …` один раз и `cmake --build --preset …`. Результат —
`firmware/build/<пресет>/dds_fw.hex`, размер flash и RAM показан справа.

### Code Master (основной путь)

**⚡ Собрать для Code Master** собирает `dds_fw.hex`. Дальше:

- «Показать в Finder» / «Копировать путь» — открыть файл в Code Master вручную;
- «Папка для копии» в «Настройках» — после каждой удачной сборки `dds_fw.hex` копируется туда
  (флешка, общая папка с Windows-машиной, где стоит Code Master);
- «Команда Code Master» — своя командная строка, `{hex}` заменяется путём к файлу; кнопка
  «Запустить Code Master» выполняет её.

Прошивка и проверка записи — в Code Master, как обычно.

### Atmel-ICE (для тестов)

**⚡ Собрать и прошить**: сборка, затем цель `flash` — avrdude с профилем 1887ВЕ7Т пишет flash
**без стирания** и сразу читает её обратно, сверяя с `dds_fw.hex`. Тост «flash сверена» значит,
что avrdude подтвердил совпадение. Рядом:

- **Проверить связь** — `avrdude -v`: напряжение цели и сигнатура `1E 97 02`;
- **Сверить flash** — только чтение и сравнение, без записи;
- **Резервная копия** — flash, EEPROM, фьюзы, lock и калибровка в `firmware/backup`.

Фьюзы студия **не пишет**: ошибка в них может сделать контроллер недоступным. Для них —
задачи `FW: Read/Write fuses` в VS Code и [README прошивки, раздел 6](../firmware/README.md#6-первое-подключение-платы-новый-1887ве7т).

**Безопасность:** Atmel-ICE на X3 (JTAG) плату не питает — подайте собственное питание платы.
D2 работает от 5 В; USB-UART для X1 — 5-вольтовый, его VCC не подключать.

## 5. Тесты без платы

«Тесты на ПК» — пресет `host-tests` и `ctest`: разбор команд, DIP-код, частота, драйвер 1508ПЛ8Т
на подделках. Нужны только cmake, ninja и компилятор C для ПК.

## 6. Версия и выпуск

Версия студии — только через `python3 tools/update_version.py bump patch|minor|major`
(см. [VERSION_MANAGEMENT.md](VERSION_MANAGEMENT.md)), затем `python3 build_macos.py`
или `.\build_windows.ps1`. Публикация: `git push origin main && git push nas main`.
