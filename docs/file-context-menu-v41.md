# Контекстные меню «Файлов»

Правый клик в сетке и списке открывает контекстное меню в материале V41.
Добавленные действия создания и переименования повторяют поведение Finder,
а не неизменённый HTML V41: в его исходном меню этих действий нет.

- Обычный файл (184×151): «Открыть», «Быстрый просмотр», разделитель,
  «Переименовать», «Свойства», «Копировать», «В корзину».
- Папка (184×107): «Открыть», разделитель, «Переименовать», «Свойства»,
  «Копировать».
- Пустое место в области файлов (184×160): «Новая папка», разделитель,
  «Значками», «Списком», разделитель, «Поиск в папке», «Вставить»,
  «Переместить сюда». Галочка справа показывает текущий вид.
- Запись «Корзины» (184×32): «Возвратить». Пустая область в самой
  «Корзине» (184×85) предлагает только «Значками», «Списком» и
  «Поиск в папке». Действия с данными описаны в [руководстве](files-trash.md).

Клик по файлу или папке выделяет объект. Левый клик по пустому месту снимает
выделение; правый открывает меню без смены выбора. «Открыть» на папке переходит в неё внутри «Файлов»; «Свойства»
показывают штатную панель сведений об объекте, включая имя, тип и размер.
«Значками» и «Списком» переключают текущий вид. «Быстрый просмотр» открывает
существующий нативный предпросмотр (для неподдерживаемых форматов только
метаданные), не запуская внешних приложений. Асинхронный результат от
закрытого или предыдущего предпросмотра не отображается. «Поиск в папке»
активирует штатный поиск по именам в текущей папке: без учёта регистра
и крайних пробелов, без обхода вложенных папок. Повторная активация
не очищает запрос. «Открыть» для обычного файла и двойной клик передают
выбранный локальный файл зарегистрированному приложению по умолчанию
через GIO/XDG. Папки по-прежнему открываются внутри «Файлов».
Команда выполняется, только если кнопка мыши нажата и отпущена на одной
строке. Разделитель не действует.
Тулбар, боковая панель, заголовки списка и нижние панели не считаются
пустой областью файлов.

Геометрия V41: строки по 22 логических px, радиус 11 px, старт у курсора,
отступ от краёв не менее 7 px. При открытии мышью строка не подсвечена.
Escape, выход указателя из окна, потеря фокуса или клик снаружи закрывают
меню, не передавая клик под него.

Отправка идёт в отдельном рабочем потоке. В строке состояния виден результат
или сообщение об отсутствии приложения. «Файлы» не меняют системные
ассоциации, не запускают путь как shell-команду и отказываются передавать
исполняемые файлы, ярлыки запуска, ссылки и специальные объекты.
Обработчик получает исходный путь, поэтому может работать с документом
как обычно: Veyra не ограничивает права внешнего приложения после запуска.

«Новая папка» (или Super+Shift+N при фокусе на «Файлах») сразу создаёт
«папка без названия», затем при совпадении — «папка без названия 2» и далее.
Она выделяется, прокручивается в видимую часть окна, а её имя выделено
прямо в списке или под значком. Enter сохраняет имя; Esc оставляет уже
созданную папку под текущим именем. Никакого отдельного окна ввода нет.

«Переименовать», Return либо F2 для выбранного объекта начинают редактирование
на месте. У файла выделяется только основная часть имени. Изменение
расширения пока блокируется со статусом; Esc не меняет имя. Чтобы не
принять случайный клик за согласие с переименованием, клик вне поля
отменяет редактирование и не проходит в элементы под ним. Отправленный
Enter уже не отменяет выполняемую операцию. Текущий поиск сохраняется:
редактируемая запись раскрывается временно, результат снова следует фильтру.
«Новая папка» и «Переименовать» также доступны в верхнем меню «Файл»
при фокусе «Файлов».

Запись происходит в фоне, с проверкой исходной записи и каталога, через
`mkdirat` и `renameat2(RENAME_NOREPLACE)`: существующая цель не
перезаписывается. Если ядро/файловая система не поддерживают безопасный
вариант переименования, операция отклоняется. Символьные ссылки, специальные
объекты и небезопасные имена отклоняются. Это не блокировка каталога от
других процессов: Linux не привязывает исходное имя переименования к
номеру inode атомарно, поэтому конкурентная подмена после проверки
остаётся ограничением системного вызова.

Материал взят из отдельного контекстного меню V41, а не из меню верхней
панели. Стекло учитывает пиксели реального окна под панелью. Приближение
гауссова размытия — три коротких разделимых прохода по локальной области,
которые кешируются между сменами подсветки. Светлая и тёмная темы
имеют измеренные отдельные заливки и цвета наведения. Из соображений
изоляции окно не читает обои и другие окна; ограничение от края
применяется к окну «Файлы», тогда как браузерный V41 ограничивает по
всему рабочему столу. Размытие и нативный Inter не обещают
попиксельного совпадения. HTML не изменён.

```sh
cargo build --locked --offline
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_context_smoke.py --out /tmp/veyra-file-context-native
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_open_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_mutation_smoke.py
python3 -B tests/v41_file_context_capture.py --theme dark --backdrop /tmp/veyra-file-context-native/dark/native-base.png --compare-at 350 146 --out /tmp/veyra-file-context-v41
```

## Nested Wayland file clipboard

For a single regular file, use «Копировать» in its context menu (or Ctrl+C), then go to
another folder and use «Вставить» in the empty area's menu (or Ctrl+V).
These commands are not in the top bar, and do not take text shortcuts away
from Search or the inline name editor. When the nested compositor launches
Files through its own menu channel, its Wayland socket peer must also be the
parent process: only that seat's standard clipboard is used. A standalone
Files client retains its own internal clipboard; there is no host clipboard
bridge or primary-selection access. A deliberate copy publishes a local
`text/uri-list` and `x-special/gnome-copied-files` descriptor; it does not
read file contents or copy anything yet. Ctrl+X marks regular files for an
internal move on paste, without removing anything at cut time. Replacing or
clearing the seat selection invalidates Files' old ownership. Normal paste
of another application's supported file list is always copy-only, even for
its `cut` hint; Ctrl+Shift+V never moves an external offer. External text,
remote URI authorities, non-file schemes and mixed/invalid URI lists are
not accepted. Import is on explicit paste, bounded to 64 KiB, 64 distinct
entries from one directory under the active Files root and at most 256 MiB
of observed regular data; a group must consist of regular files. The
copier rechecks the source identities and scoped destination; stale
selection, focus or navigation cancels pending import. Directory trees
retain the separate limits below. No clipboard manager persistence after
owner exit is provided. A normal single-file paste creates a new regular file and leaves the original
untouched. A collision preserves the destination; Paste does not invent
a suffix, replace, or move files. The copied file is selected if its
destination is still open and the active filter shows it. Pasting while
another change runs is refused.

The asynchronous copier verifies the rooted directory descriptors and the
source before publishing under the original name; symlinks, directories and
stale source identity are not followed. It creates a private non-executable
destination. This is distinct from the bounded folder copy and file move below; it does
not implement metadata-preserving archives, a system clipboard, or the Trash. These are
native additions to the existing V41-style menu, not controls present in V41.

Test in a private nested Xvfb session with temporary destinations:
```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_copy_smoke.py
```

## Copy one folder

Select one folder and choose «Копировать» in its context menu or Ctrl+C.
Open another folder and choose «Вставить» in its empty-area menu or Ctrl+V.
A folder can be copied over the nested clipboard but not cut. Folder Move stays disabled; folders cannot
participate in a multi-file copy. The existing popup material,
row height and type style are reused. The V41 HTML has no native clipboard
or copy progress state; these actions use the existing Files status line.

Paste copies the contents on the Files worker and then publishes the complete
folder at the original name in one no-replace rename. A conflict preserves
both entries. Copy refuses a destination inside the source, symbolic links,
special files, and mount crossings within the authorized root. It verifies
source metadata during the operation and rechecks the tree before publishing.
This is not a filesystem snapshot; concurrent writers are not locked out.
The first release limits a tree to 4,096 entries including its root, a depth
of 32, and 256 MiB of regular file data. The destination parent must be owned
by the current user and not writable by group or others. Original permissions,
ACLs, hard-link relationships and sparse layout are not preserved.

A killed process can leave private staging data, but not a partial copy at
the final name. A separate worker checks only the authorized directory
being opened, including the initial directory. It does not recursively scan
descendants or keep polling while idle. An active copy locks its private
recovery area; Files can retry on a later visit. Cleanup checks its own
transaction and recorded objects before removal. Legacy unmarked copies,
foreign contents, changed files and objects without sufficient identity
evidence are retained. An interruption before there is enough information to
prove ownership can still leave private residue. No system Trash, source or
final destination is a recovery target. Process-crash tests are not proof
of recovery after power loss.

The new folder is selected only if it is visible in the current destination
and the user has not changed the selection since starting the copy.

```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_folder_copy_smoke.py
```

The recovery smoke uses a deliberately stopped disposable Rust test worker.
Build its executable with `cargo test -p veyra-files --locked --offline --no-run`
and pass the exact test executable path emitted by Cargo:

```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 \
  python3 -B tests/file_folder_recovery_smoke.py --crash-worker /path/emitted/by/cargo/veyra_files-REPLACE_ME
```

## Move one regular file

After using Files' «Копировать», you can explicitly choose «Переместить сюда»
in the empty area's menu or press Ctrl+Shift+V. Ctrl+V still copies. Move keeps
the same regular-file inode via atomic no-replace Linux rename on the same
filesystem. It does not fall back to copy-and-delete on another filesystem.
A name collision or stale source only shows an error; the original and any
existing destination are preserved. The same-folder action changes nothing.
Success consumes that file from Files' clipboard (without clearing a newer
copy), and selects the resulting file if its destination is still open and
visible under the current search filter. No system clipboard, directory
moves, multi-selection or Trash action is included.

```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_move_smoke.py
```

## Multi-selection and batch Copy

In Files, Ctrl+click (or Super+click) toggles an item. Shift+click selects the
visible range from the last ordinary/toggle anchor in list or row-major grid
order. Ctrl/Super+Shift adds a range. Ordinary click selects one item and
clicking blank content clears the selection. Grid/List changes keep the same
identities. Filtering keeps only still-visible members and does not bring back
hidden ones when cleared. Folder navigation clears the group.

With more than one item selected, Open, Quick Look, Properties, Rename,
Move and Trash stay disabled. A right click on a selected member keeps the
group; a right click on another item selects that item. New Folder,
navigation, search and view switching remain independent of selection.
Nothing automatically picks the first member for a single-file operation.

«Копировать» or Ctrl+C accepts a selection of 2–64 regular files from one
directory, up to 256 MiB in total. Folders or mixed selections are rejected
without replacing the previous clipboard. Use «Вставить» in another
directory or Ctrl+V. Veyra does not use the system clipboard for these files.
The job runs one file at a time on a worker. The compact progress window
is a separate Wayland toplevel owned by the Files window. The title shows
the number of items and destination, and the status shows measured bytes.
There is no guessed time estimate. Closing the progress window hides it
without cancelling. While that same group is active and Files is focused,
«Окно → Показать ход копирования» restores the live progress window
without resetting the transfer or its byte count. The extra command is
absent from the normal V41 Window menu; conflicts remain in Files,
including when progress was hidden. Each copy becomes visible under its final name only
when complete. At a name collision the job waits for an explicit choice:

- «Пропустить»: keep the existing entry and continue with the next file.
- «Сохранить оба»: copy under a free suffixed name, without replacing
  either the original name or an already occupied suffix.
- «Остановить»: leave previously published files intact and do not start
  the remaining files. A current step already in progress can finish;
  Escape at a conflict stops without choosing a copy or replacement.

There is no overwrite action, no group Move or Trash, and no permanent
«Результаты копирования» window or «Подробнее» button. The existing status
line retains counts and the first ordinary error when there is one.
Navigation does not change the copy target; results are reconciled only
into the matching destination and do not replace newer selection.
The existing single-file and folder copies are unchanged.

V41 has no batch progress or filename conflict dialogue. The structure of
the separate window follows the observed Finder snapshots for
[light copying, January 2026](https://extrememanual.net/58496) and
[dark copying, December 4, 2026](https://cartageapp.com/guides/back-up-mac-external-drive-without-time-machine).
The light capture predates macOS 27; the dark capture's exact OS version
is not stated. Neither confirms exact macOS 27 styling. The conflict dialog remains nested
in Files, with a compact file icon and warning badge, text column, and
three neutral buttons based on [observed Finder conflict](https://appletsukai.net/mac-finder-copy-move/)
and the [Pangalin installation guide](https://pangalin.com/help/guides/install-troubleshooting/).
The latter documents macOS 27.2 but shows a single app-copy conflict,
not this multi-file operation. Dark uses native Veyra window tokens;
an exact dark macOS 27 conflict frame was not verified. There is deliberately no Replace action.
The reopen command follows Finder’s documented-in-use
[Show Progress Window](https://sixcolors.com/member/2021/10/in-macos-monterey-finder-learns-a-few-new-tricks/)
behavior; this older source does not establish release-27 visual parity.

```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_selection_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_batch_copy_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_copy_progress_window_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_copy_progress_reopen_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_batch_copy_resilience_smoke.py
```

## Корзина: один файл

«В корзину» is explicit in one regular file's context menu. The sidebar
«Корзина» opens a logical view rather than navigating the on-disk Trash
directories. «Возвратить» restores one verified record to its original
folder and refuses to overwrite a newer file. Back/Forward, search and
Grid/List still work. Empty-space context actions in Trash only switch
the view or search; there is no permanent delete, Empty Trash, folder
trash, group operation, or shortcut which changes files.

The worker lists only records this implementation can safely verify within
the authorized local root. Other records are not guessed or acted on.
Copy, Move, Rename, regular Open, Quick Look and New Folder cannot act
on a Trash record. An uncertain result triggers only a new read-only
listing if Trash is open; it does not retry or undo disk changes.

This uses the V41 Trash sidebar, empty text and view-only context layout.
The two new file-operation rows have no counterpart in immutable V41.
All UI smoke uses private local fixture storage, not the user's Trash.

```sh
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/file_trash_smoke.py
```


### Reproduce the private clipboard interoperability check

```sh
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 tests/file_wayland_clipboard_smoke.py
```

Uses an isolated nested session, two disposable GTK/Files clients plus a standalone isolation probe, private HOME/XDG folders and temporary sample files. Requires the development headers for GTK3. It never reads or writes the host clipboard.
