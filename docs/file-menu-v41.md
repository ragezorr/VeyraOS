# Меню «Файл» — визуальный перенос V41

Нативный Rust/GLES, только верхнее меню «Файл». Цель — утверждённый
`AstraOS_Desktop_Concept_v41.html`, а не новая интерпретация macOS.

- Ширина 192,172 CSS px, высота 79 px, три строки по 23 px и отступ 5 px.
  Капсула появляется только у открытого «Файла». Порядок «Открыть выбранное»,
  «Предпросмотр · Пробел», «Поиск в папке · Ctrl+K», без разделителей.
- Светлое стекло: радиус 11 px, живое размытие 21 px, насыщенность 1,28,
  холодная заливка и светлый верхний блик. Тёмное: радиус 13 px, размытие
  15 px, насыщенность 1,08, измеренные RGB- и яркостные кривые SVG V41,
  разные цвета четырёх сторон. Преломления геометрии в этом SVG нет.
- Синяя подсветка только под указателем. Esc, повторный клик и клик снаружи закрывают
  меню. Клик по строке закрывает меню, но не выполняет команду: это визуальный этап.

Снимки Chromium и настоящего окна Veyra сделаны поверх одного фона и без
перемасштабирования: 1000×670 при 1× и 2×, 390×670 при 1×, обе темы. Сравниваются
обычное состояние и наведение; интеграционный тест проходит мышью по всем трём
строкам обеих тем поверх живых «Файлов». Снаружи области меню фон не меняется.

Уточнение кромки: Chromium рисует границу, рассчитанную от y=25,5,
с y=26 в обоих масштабах. Нативная заливка и область выборки GPU теперь
начинаются на этой же линии. В светлой теме блик идёт после рамки, а не
смешивается с ней. Размер области ввода, строки, подсветка, цвет заливки
и параметры размытия не изменились. Визуальная проверка измеряет верхнюю
и нижнюю кромку независимо от текста.

Сравнение относится к V41. В проверенной записи macOS 27 видно соседнее меню
Finder «Вид», но читаемых кадров открытого «Файла» в обеих темах пока нет.
Поэтому цвет и сила размытия не менялись по этому видео.

Эксперимент с тёмной кромкой: вместо однотонной внутренней линии
композитор рисует блик шириной 1 CSS px из уже размытого фона, с более
сильным светом сверху и снизу и плавным переходом в углах. Дополнительного
прохода GPU нет. Внешняя тёмная линия тоньше и слабее, широкая мягкая тень
осталась прежней. Остальное меню не изменилось. Режим
`VEYRA_FILE_MENU_RIM_V41=1` оставляет точную предыдущую кромку; она также
используется как запасная, если новую кромку не удалось нарисовать.
Ориентиры: [тёмный Finder «Файл» в бете macOS 27](https://www.reddit.com/r/MacOSBeta/comments/1vm4g4g/macos_27_dark_mode_broken_liquid_glass_tint/)
и [тёмные Notes на macOS 27.0](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/).
Это визуальное приближение, не подтверждённое попиксельное совпадение
с релизным «Файлом». Сохранённый HTML V41 не изменён.

Оставшиеся отличия: Inter и нативный растеризатор отличаются от системного
шрифта Chromium; горизонтальная привязка следует нативному триггеру, поэтому
она может отличаться на несколько пикселей в компактном окне. Растушёвка
теней и сглаживание кромки приближены, не побайтовая копия CSS. Навигация и
настоящие команды, прочие выпадающие и контекстные меню не входят в этот этап.

```sh
cargo build --locked --offline
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_menu_smoke.py
python3 -B tests/file_menu_visual_gate.py --out /tmp/veyra-file-menu-evidence
```

## Native Files actions

When the compositor-managed Files window is active, the «Файл» flyout adds
«Новая папка» and «Переименовать…» in the approved Finder order. The immutable
HTML V41 flyout remains the material/shortcut reference; these two actions
are native additions. Other apps retain the original menu. Rename is grey
and cannot be invoked without one selected entry. Only these two new actions
are connected; existing entries keep their previous behavior.

The existing Files inline editor handles both actions, including immediate
collision-safe default folder creation, Escape preserving a newly created
folder, extension protection, and no-overwrite rename. The native launcher
hands Files a nonblocking private Unix datagram endpoint (no named listener
or shells). Requests carry only action and a client-reported generation.
The compositor checks the active mapped Wayland window's PID/app ID,
checks generation on both pointer edges, and Files validates the generation
and current operation availability again. Standalone/untracked Files clients
have no channel. Native checks above use only temporary Xvfb Files fixtures.
