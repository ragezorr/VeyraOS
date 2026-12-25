# Finder — коллекции тегов и групповая маркировка

Новые теги в боковой панели показывают реальные объекты выбранного цвета из наблюдаемой домашней области. Старая база сохраняется: записи привязаны к непрозрачному идентификатору файловой системы (export handle с поколением, типом, FSID и временем рождения), а не имени или пути.

- Семь цветных строк доступны прокруткой боковой панели. Выбор цвета запрашивает фонового работника; собственный процесс обхода не запускается, нет опроса файловой системы по кадрам.
- В карточке результатов видны имя и реальный родительский путь. «Показать в папке» / Enter повторно проверяет наблюдаемую запись, текущий тег и исходный идентификатор. Подмена по тому же имени и снятый тег отклоняются; можно обновить коллекцию.
- Поиск ограничен 50 000 наблюдений, 2 048 результатов, глубиной 32 и кооперативным бюджетом 4 секунды. Результаты неполные при лимите/ошибках чтения; новые запросы отменяют старый и публикуют только последнюю генерацию. Обход только метаданных, без чтения содержимого, символических ссылок, пересечения mount ID или защищённых транзакционных каталогов.
- Меню ПКМ различает общее наличие цвета у всего выделения и смешанное состояние (белая черта). Щелчок по смешанному цвету назначает его всем наблюдаемым объектам; по общему — снимает у всех. Группы 1–64, все объекты повторно проверяются перед единственной атомарной публикацией. Подмена одного объекта отменяет всю запись.
- Коллекция не является виртуальным изменяемым каталогом: фактическая строка выделяется в её реальной папке после проверки. Не поддерживающие устойчивые файловые идентификаторы внешние файловые системы не подключаются.

## Проверки
- `cargo test -p veyra-files --offline --locked tags::`: 12/12 (4 новых сценария плюс 8 существующих).
- `tests/files_tag_collections_ui_smoke.py --theme light|dark --out DIR`: настоящий Finder в отдельном Xvfb :129/:130, частичный/общий выбор по реальным пикселям и групповые записи, прокрутка до седьмого цвета, пустая/двойная/вложенная коллекция, отказ при подмене и переход к исходному переименованному объекту.
- Все операции только в временных тестовых областях, реальные пользовательские данные и физические тома не затронуты.

## Inline Finder locations (follow-up)

A single click on a sidebar tag now uses `Browser::go_collection`, not a
modal results panel. It is a distinct history location per tab. A fresh
worker query is bound to the navigation-specific `CollectionTicket` and
worker generation; `CollectionProof::Tag` preserves the complete tagged
identity. Rows in the main view carry no conventional mutation authority.
Double-click / Enter can open the original scoped item; the result-specific
context menu offers an exact "Показать в папке" action.

The active visible tag view refreshes after 5 s following completed scans.
Background refresh preserves rows while searching and skips all paint/state
changes when the proof set is unchanged. Unfocused or busy windows and
ordinary folders have no tag refresh timeout. F5 explicitly starts a new
navigation incarnation; stale results, reused paths, renamed sources and
tab/history switches cannot resolve to an unrelated file.

Updated isolated native smoke:
`tests/files_tag_collections_ui_smoke.py --theme light|dark`; direct palette
assignment still works, tag rows appear in the main list, Back restores prior
folder/collection, stale exact action is refused, F5 and bounded live refresh
reveal the renamed original. Module regression `cargo test -p veyra-files
--offline --locked tags::`: 12 passed.

Final actual nested GUI regression passed both light and dark on private
Xvfb :138/:139 (exit 0). The extended test verifies two same-named tagged
files in different parents with distinct exact reveal results; Enter on a
tagged folder opens its real directory directly. The earlier active 5 s
rename refresh, stale path replacement refusal, history, F5, and direct
multi-selection palette scenarios all still pass. Final screenshots and
native traces: `target/files-audit-20261225/tag-inline-final-1798203918/{light,dark}`.
No system/user files, native physical disks or ISO were touched.
