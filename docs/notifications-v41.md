# Центр уведомлений: визуальный перенос из V41

В Rust-оболочке Veyra кнопка даты и часов открывает отдельную колонку справа.
Список содержит встроенные примеры, не читает историю хоста и не подключается
к D-Bus-сервису уведомлений. Календарь и часы берут локальную дату и время из
того же поминутного обновления, что и верхняя панель.

## Состояния и оптика

- Обычная история: срочная карточка, свёрнутая стопка сообщений, почта, два виджета.
- Развёрнутая история: три сообщения по отдельности, кнопка «Свернуть».
- Очистка убирает обычную историю; срочная карточка, календарь и часы остаются.
- Снимок GPU берётся только справа. Размытие 7 CSS px (6 на узком окне)
  маскируется с левого, верхнего и нижнего края. Два GPU-прохода учитывают
каждый пиксель в радиусе фильтра, а не только редко расположенные точки,
поэтому в просветах между карточками не остаются дубли мелких букв.
Поверх него карточки используют
  независимое размытие 13 CSS px, насыщенность 1.2 и преломление у кромки.
  Статусная строка, остальная область рабочего стола и клиентский ввод не
  затемняются и не изменяются. Escape и внешний клик закрывают панель, не
  передавая этот клик в приложение или Dock.
- Исключение к визуальному переносу V41: после сверки с [macOS 27 поверх окна
  «Заметок», 2:21](https://www.youtube.com/watch?v=qRZpdZSdygI&t=141s)
  у заголовка оставлена мягкая направленная вниз тень, без обводки.
  У карточек и виджетов собственные плавно затухающие тени. Текст внутри
  карточек, обводка стекла, координаты и фоновый GPU-фильтр не изменены.

## Демобаннер

Кнопка «Показать демобаннер» внизу Центра закрывает панель и показывает
локальное уведомление справа сверху. Стекло ограничено самой карточкой;
за пределами карточки и её тени нет дополнительного размытия. После
8,5 секунды без наведения баннер закрывается. При наведении отсчёт
останавливается и начинается заново после ухода указателя. Крестик
появляется в левом верхнем углу при наведении и не передаёт клик в приложение
под ним. Клик по телу открывает Центр; демосообщение остаётся в истории
в одном экземпляре, пока история не очищена.

Внешний вид и таймер сверены с утверждённым V41, а не выведены из видео
macOS. [Изображения Apple](https://developer.apple.com/documentation/appkit/managing-ongoing-background-processes-in-your-mac)
показывают отдельное системное предупреждение о фоновых приложениях в
обеих темах; это дополнительный визуальный референс, а не доказательство
таймингов или анимации обычного временного баннера. Надпись «Демо Veyra»
заменяет название макета намеренно. Въезд демобаннера повторяет V41:
220 мс, 17 CSS px справа, cubic-bezier(.2,.8,.2,1), без общего затухания.
Обычный временный баннер macOS покадрово не подтверждён.

## Движение Центра

По согласованию движение Центра отличается от V41: вся колонка входит
из-за правой границы за 400 мс и плавно замедляется. Это приближение по
[записи macOS 27](https://www.youtube.com/watch?v=qRZpdZSdygI&t=140s),
а не параметры Apple. Размытие остаётся на итоговой области и нарастает
параллельно приблизительно 300 мс; баннер не добавляет регионального слоя.
Стекло обрезается границей экрана без изменения геометрии, а клики
используют положение последнего показанного кадра. После остановки нет
анимационной перерисовки.

При обычном закрытии Центр уезжает вправо примерно за 230 мс, а размытие
на неподвижной области ослабевает примерно за 300 мс. Кривые приближены к
покадровому замеру [записи macOS 27](https://github.com/thaw-app/Thaw/issues/1152)
(около 33 мс между кадрами); тайминг не заявлен как идентичный системному.
Панель не тухнет целиком, её интерактивные элементы недоступны при уходе,
а клики в пределах видимой панели не проходят сквозь неё. Повторный клик
по часам разворачивает движение с последнего показанного положения.
Открытие другой панели и вызов демобаннера заменяют Центр без ожидания выхода;
анимация и таймер баннера не изменены. Для отключения анимации Центра
и въезда баннера используется `VEYRA_REDUCE_MOTION=1`.

## Проверка

```sh
cargo build --locked --offline
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notifications_smoke.py
python3 -B tests/notifications_visual_gate.py --out /tmp/veyra-notifications-evidence
python3 -B tests/notification_banner_visual_gate.py --out /tmp/veyra-banner-evidence
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notification_banner_smoke.py --out /tmp/veyra-banner-app-evidence
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notification_motion_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notification_exit_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 -B tests/notification_app_blur_smoke.py --out /tmp/veyra-notification-app-evidence
```

Стенд снимает 1000×670 CSS px при 1× и 2×, 390×670 при 1×, две темы и
три состояния на одном фоне. Колонки V41 и Veyra сравниваются в исходном
масштабе, без ресайза; отдельная колонка показывает усиленную разницу.
Числа являются измерением отличий, а не автоматическим утверждением
попиксельного совпадения. Положение часов в эталонном захвате не измеряется:
верхняя панель оригинала скрыта поверх общего нативного фона.

## Что ещё отличается

Не перенесены скрытие отдельных карточек истории по кнопке,
наведение на карточки истории и прокрутка при очень низком окне. В рабочей сборке
используется Inter; ширина букв и антиалиасинг могут отличаться от Chromium.
Размытие GLES реализовано отдельным ядром, поэтому переходы стекла, некоторые
тени и тонкие обводки не совпадают с CSS побайтно. Тень заголовка не
применяется к часам или меню. Отдельный тест ставит нативные «Файлы» и «Заметки» под Центр,
проверяет сглаживание границы окна, отсутствие изменений вне панели и
побайтовое восстановление рабочего стола ниже верхней панели после Escape.
Тесты не измеряют частоту
физического экрана и не меняют основной сеанс Arch.

## Native live notification state

The ordinary Veyra desktop starts with an empty center. The historical V41 demo
cards and button are confined to explicit debug Xvfb test fixtures.
The live Center displays the service-unavailable state when the isolated
notification worker is not running; Veyra never acquires the host session's
notification service. Incoming notifications are plain text. A verified local
application PNG/SVG icon may accompany the notification; the generic bell is
used if the sender cannot be matched to a trusted installed desktop entry or
the icon is unavailable. Client-supplied paths, URLs and image buffers are
never loaded. See [notification service](notification-service.md).

Up to 64 entries are held in memory for the session only, grouped by the
D-Bus-authenticated unique sender and displayed app name. Equal displayed names
from two peers do not merge. Entries can be expanded, collapsed, scrolled and
cleared. Do Not Disturb only changes Veyra's session: it suppresses banners,
without changing Linux settings or discarding ordinary notifications.
Transient notifications are not retained in history.

A banner doesn't activate an app or move keyboard focus. Clicking its body
opens the Center; closing it explicitly removes the entry. If another popup
is already open, new entries are recorded and only the latest can become a
banner after that popup closes; with the Center open no second overlay appears.
A new visible notification can replace the current banner without letting a
press on the older banner activate the new one. The visual animation and maximum
unhovered banner timer are taken from the V41 reference (8.5 seconds, apart from
a shorter client protocol deadline). A requested timeout of zero has no protocol
expiry. Protocol expiry retires the original active request but ordinary cards
remain in the Center. Archived cards do not emit another close signal on clear.
No notification body, app name or sender is written to diagnostics or disk.

## Live cards: hierarchy and disclosure

- Message title and body are preserved as separate visual fields. The app source
  is separate quiet metadata when it fits, and shown in detail when it cannot
  fit; it is never prepended to the title or body. The short banner is still
  330×58 logical px (64 px high at narrow widths), capped at two body lines.
- Session-local delivery age uses monotonic time (`сейчас`, `2 мин`, `1 ч`,
  `1 дн`). The Center refreshes on opening and schedules the next age boundary
  only while it is open. There is no continuous age animation. A replacement
  receives its own delivery time.
- A disclosure arrow opens the accepted plain text (including the retained
  title and body), scrollable where needed. Back restores the prior timeline.
  On hover a separate dismiss affordance removes one card; expanded stacks
  have an explicit group-only clear control. A separately pinned priority card
  is not part of the expanded normal stack. Press/release is matched to the
  presented revision, and archived cards emit no duplicate close signal.
- The immutable V41 demo geometry and its material are retained; the new live
  source/disclosure/clear states extend the reference. Apple's versioned [Mac
  User Guide](https://support.apple.com/en-euro/guide/mac-help/mchl2fb1258f/27/mac/27)
  documents expanding, clearing, and disclosing notifications, but does not
  establish exact dark/light pixels or the full timing of every card style.
  Existing text-free banner interior error at matching background is under
  one RGB channel level on average; the top edge still differs. No claim of
  exact macOS 27 rendering. No app actions or deep links are advertised yet.

## Interactive notifications and preferences

Named action controls appear only for live app-declared actions, on hover or disclosure.
The default body click dispatches the actual `default` action when declared; otherwise
normal banner-to-Center behavior is retained. Actions and new badge visuals are not
part of the approved V41 fixture. The no-action fixture stays unchanged.
The new Settings pages use the shared Veyra window chrome and measured released
[macOS 27.2 overview](https://en.wadadigitallab.com/assets/blog-shots/mac-notifications-off-show-en.webp)
and [per-app settings](https://en.wadadigitallab.com/assets/blog-shots/mac-notifications-off-messages-en.webp)
light references at the same logical scale: 20 px panel inset, 12 px radius,
37 px controls, 53 px app rows, 88×58 px destination previews. Apple-only
lock screen, Focus exceptions and mirroring controls are not shown as fictitious
functions. Dark settings use the existing approved theme, not a verified exact
macOS 27 dark capture. The Apple user guide documents action hover and click,
but the native Veyra pill geometry is an approximation where direct rendered
references were unavailable. See [service semantics](notification-service.md).
