# Veyra

Собственный прототип Wayland-композитора на Rust + Smithay 0.7.0. Работает только как вложенное окно текущего сеанса, ничего не устанавливает и не выбирает Veyra сеансом входа. [Архитектура и дальнейшие этапы](ARCHITECTURE.md).

```sh
cargo build --locked --offline
bash scripts/demo-nested.sh
```

В демонстрации открываются два существующих GTK-диалога Zenity. Щелчок меняет фокус; Alt + левая кнопка мыши перемещает внутреннее окно. Закрытие внешнего окна завершает только Veyra и подключённые демо-окна. Если Zenity не установлен, можно запустить только бинарник `./target/debug/veyra-compositor` и задать выведенный абсолютный путь `WAYLAND_DISPLAY` только выбранному Wayland-клиенту. Не экспортируйте его во весь сеанс.

Если cargo не настроен глобально, не нужно взаимодействовать с Rustup-состоянием. Для машины разработки использована уже установленная версия `1.100.1`; локальный запуск сборки:
```sh
RUSTUP_TOOLCHAIN=1.100.1-x86_64-unknown-linux-gnu \
  "$HOME/.cargo/bin/cargo" build --locked --offline
```
Cargo.lock фиксирует разрешённые зависимости. Если на другой машине кэш ещё не заполнен, первая сборка потребует загрузки зависимостей, поэтому используйте `cargo build --locked` без `--offline`.

## Рабочий стол и Dock

```sh
cargo build --locked --offline
bash scripts/demo-nested.sh --desktop
```

Фон, верхняя панель и Dock рисуются внутри тестового окна. Иконки открывают «Файлы», «Заметки» и «Настройки»; повторный клик поднимает существующее окно, а точки снизу показывают открытые приложения. Тема «Оформления» меняется одновременно в приложениях и на рабочем столе этого сеанса. Чтобы выйти, закройте внешнее окно Veyra. Сохраните текст в «Заметках» через Ctrl+S перед выходом.

В Dock перенесены геометрия V41, векторные рисунки трёх приложений, расширение подложки и облачко названия. Стекло сохраняет чёткий центр и преломляет изображение у кромки; над окном используется мягкое размытие, как в V41. Фон взят из SVG макета. Подробности и отличия: [сверка Dock с V41](docs/dock-v41.md). Запасной режим включается через `VEYRA_DOCK_GLASS=off`. Раскрывающихся меню пока нет. `veyra-shell` пока библиотека вложенного композитора.

## Уведомления приложений

```sh
bash scripts/demo-notifications.sh
```

Это отдельное тестовое окно с временной D-Bus шиной. Уведомления текущего рабочего стола Arch не перехватываются. Для сборки на Arch нужен пакет `dbus`. [Как отправить тестовое уведомление и что поддерживается](docs/notification-service.md).

## Шрифт интерфейса

Верхняя панель, меню и нативные приложения используют встроенный Inter 4.1
(Regular 400, Medium 500 для часов и SemiBold 600, включая кириллицу). Это открытая альтернатива SF Pro,
а не его копия. Системные шрифты Arch и HTML-эталон не меняются. Для тестового
запуска можно переопределить шрифт через `VEYRA_UI_FONT` (один файл для всех начертаний).
[Лицензия SIL OFL 1.1](crates/veyra-ui/assets/inter/LICENSE.txt).

## Нативные настройки

```sh
cargo build --locked --offline
bash scripts/demo-nested.sh --settings
```

В отдельном окне Veyra открывается «Оформление». Тему можно выбрать мышью или клавишами 1 (светлая), 2 (тёмная), 3 (авто). Тема сразу меняется в «Настройках», «Заметках» и «Файлах» того же оконного сеанса Veyra; настройки Arch остаются как есть. Режим «Авто» использует переданное при запуске значение `VEYRA_SYSTEM_THEME=light|dark`, затем подсказку `GTK_THEME`, иначе светлый вариант. Это первый нативный экран V41, а не готовые системные настройки: выбор действует до закрытия сеанса Veyra, остальные разделы не работают.

## Нативные заметки

```sh
bash scripts/demo-nested.sh --settings --notes
```

Для запуска только «Заметок» оставьте `--notes`. Щёлкните по тексту и печатайте; Ctrl+A выделяет весь текст, Ctrl+S сохраняет, Esc закрывает окно. Пока это одна локальная заметка и простой редактор с курсором в конце. Без Ctrl+S изменения не попадут на диск. Путь заметки: `$XDG_DATA_HOME/veyra/notes/note.txt` (обычно `~/.local/share/veyra/notes/note.txt`). Оба приложения используют общий Rust-компонент рамки, заголовка, кнопок и палитры; при смене темы черновик заметки не теряется и не сохраняется автоматически. Для общей тёмной темы в режиме «Авто» при запуске можно указать `VEYRA_SYSTEM_THEME=dark`.

## Нативные файлы

```sh
bash scripts/demo-nested.sh --desktop --open-files
```

Можно также открыть «Файлы» через Dock. Приложение читает список каталогов и метаданные внутри домашней папки; оно не удаляет, не перемещает и не меняет файлы. Двойной щелчок открывает папку, стрелки тулбара возвращают к предыдущей или следующей, Ctrl+1/Ctrl+2 переключают сетку и список. Пробел и кнопка предпросмотра открывают Quick Look выбранного файла: PNG/JPEG и начальные строки обычного UTF-8 текста читаются в фоновом потоке с ограничениями размера. PDF, архивы и пункт «Сведения» показывают только метаданные. Esc закрывает предпросмотр, сохраняя выделение и прокрутку. Тестовый корень можно выбрать через `VEYRA_FILES_START_DIR=/absolute/fixture`.

Верхняя панель повторяет V41: прозрачный фон, активное приложение, локальные часы и системные иконки без пассивной подсветки. Более плотный текст не имеет тени или обводки; надписи и значки белые в обеих темах, как в V41. Индикатор батареи читает внутренний аккумулятор через Linux sysfs в фоне каждые 20 секунд, не рисуется без батареи и показывает молнию при зарядке или при полном заряде с подключённым адаптером. По нажатию на батарею открывается карточка с зарядом, источником питания и состоянием. Esc, повторный щелчок или щелчок снаружи закрывают карточку. Щелчок по Wi‑Fi показывает текущее состояние и имя подключённой сети, если система его сообщает. Меню не сканирует сети, не открывает их список и не переключает подключение. Лупа открывает [компактный Spotlight](docs/spotlight-v41.md): ввод и демонстрационные результаты работают только на фиксированном наборе макета, без индексации и запуска приложений. Пункт управления открывает нативный внешний макет V41: плитки и ползунки показывают демонстрационные состояния, не считывают системные значения и не меняют Arch. Стекло и преломление рисуются под каждой плиткой, промежутки остаются прозрачными. [Сверка стекла Пункта управления с V41](docs/control-center-v41.md). [Сверка с Golden Gate](docs/menu-bar-golden-gate.md).

Общая рамка и тема те же, что в «Настройках» и «Заметках». Стекло тулбара обрабатывает только прокручиваемые пиксели правой панели приложения, а заголовки списка рисуются поверх него. Обои рабочего стола в этот эффект не попадают.

## Проверки

```sh
bash scripts/demo-nested.sh --check
bash scripts/demo-nested.sh --settings --check
bash scripts/demo-nested.sh --settings --notes --check
bash scripts/demo-nested.sh --desktop --check
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 tests/nested_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/settings_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notes_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/theme_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/desktop_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/files_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/dock_effects_smoke.py
```
Команды с `--check` проверяют появление окон на текущем дисплее и очистку при выходе. Тесты на Xvfb отдельно проверяют ввод, фокус, перетаскивание, перезапуск и реальные пиксели трёх тем; Xvfb и ffmpeg не нужны самой Veyra.

## Диагностика оборудования (эксперимент отложен)

```sh
./target/debug/veyra-compositor --kms-preflight
```

Команда только читает сведения ядра о картах и разъёмах. Виртуальные машины и прямой вывод пока не используем: разработка и проверка идут внутри отдельного окна. См. [справку по команде](docs/kms-preflight.md) и [отдельный план проверки вывода](docs/native-display-gate.md).

Пока нет прямого DRM-вывода, полного переноса оболочки V41, полноценного менеджера всплывающих окон, реализации drag-and-drop и XWayland. Это старт композитора, не готовый рабочий стол.


## Veyra Installer (отдельный прототип будущего системного установщика)

```sh
cargo build --locked --offline -p veyra-installer
bash scripts/demo-installer.sh light
# або dark
./target/debug/veyra-installer --self-test
```

Нативный мастер на общей Veyra UI, без браузера. Тестовая установка делает
настоящую GPT-разметку и FAT32/ext4 внутри нового временного файла-образа,
проверяет данные и удаляет образ. Физические диски, загрузчик ПК и текущий
сеанс не затрагиваются. Это ещё не загрузочный Arch ISO.
[Архитектура будущего ISO, контракт установки и ограничения](docs/installer-archiso.md).

## GitHub: releases and updates

[VeyraOS releases](https://github.com/ragezorr/VeyraOS/releases) are versioned native desktop **previews** (Linux x86_64, current Arch-compatible userspace), not bootable ISOs. CI runs tests; tagged releases build and attest the exact bundle. [Update and rollback instructions](docs/github-updates.md).

```sh
python scripts/veyra-update.py check
python scripts/veyra-update.py install
"${XDG_DATA_HOME:-$HOME/.local/share}/veyra/updates/current/veyra-run" --installer
```

The updater verifies GitHub build provenance, never uses sudo, never modifies the host OS or real disks, and switches the local preview version only after verification. Rollback is supported. Source distributions omit local build caches, personal QA captures, raw benchmark logs, and the separate reference concept HTML; the required original wallpaper rasters and third-party asset license notices are included.

### Experimental native display

The optional `native-drm` feature runs Veyra directly on DRM/KMS, GBM/EGL and libinput in an explicitly authorized dedicated console. See [native display validation and diskless QEMU smoke](docs/native-session-stage-20261224.md). This is not yet an installable OS or ISO; the published preview remains nested.
