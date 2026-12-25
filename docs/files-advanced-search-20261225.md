# Finder: advanced recursive search

The existing Ctrl+Shift+F workflow stays metadata-only. Its original fields
(name, category and minimum MiB) and Find/Reveal button positions remain
unchanged. A separate leading “Фильтры” button shows a second, two-column
form for maximum MiB, modified-from/to calendar dates and a hidden-name
checkbox. The number of active extra filters is shown on the button after
application. Tab/Shift+Tab and click focus fields; Space toggles the
checkbox. “Сбросить” resets only the advanced draft, “Готово” validates and
applies it, and Escape discards the draft and restores previous filters.
The user's basic typed query is retained.

Size bounds are integral MiB with checked byte conversion (zero is valid).
Date syntax is strict Gregorian YYYY-MM-DD; UI explicitly uses UTC, with
inclusive first midnight and final 23:59:59 (including subsecond values).
Invalid calendar dates, reversed ranges, overflow and size filters applied
to folders are rejected. Hidden inclusion is opt-in, and is not by itself
a search criterion. Search does not read file contents.

Opening filters cancels the active generation and invalidates prior
selection/results. Changes to the basic query do the same. Asynchronous
replies continue to be checked against exact scope, current tab and
generation. A hidden search hit may be revealed individually only after
revalidating its original raw source identity, metadata stamp, parent,
and eligible mount. The model retains just that explicit hidden row while
its directory and exact stamp match; other hidden names remain excluded.
Navigating or switching tabs drops it, and a modified/replaced file loses
the reveal on refresh. Internal .veyra-* and .Trash* entries and
.storage-fixtures are refused. No host-wide hidden preference is enabled.

Tests: strict calendar and MiB boundaries/overflow/reversed bounds,
single hidden reveal and stale replacement/navigation/tab invalidation,
normal/compact layout shared hit geometry. GUI:
`tests/files_advanced_search_ui_smoke.py` on isolated Xvfb displays.
Fixture has different sizes, date boundary timestamps, hidden and
ordinary objects, and an identical file outside the chosen scope.
Assertions cover real result counts and exact hidden/normal reveal,
invalid inputs and cancel, stale selection, unchanged fixture bytes and
metadata. No installed system or physical drives are touched.
