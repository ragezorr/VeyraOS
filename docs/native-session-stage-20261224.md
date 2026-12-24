# Veyra: первый этап самостоятельного графического сеанса

**Целевой сценарий:** полноценная Arch-based Veyra на самостоятельном диске
x86_64/UEFI. Существующий системный диск не является целью установки.
Новый диск получит собственные GPT, ESP FAT32, корневую ext4 и загрузчик;
чужую EFI-разметку не монтировать на запись и не использовать для загрузчика.
Сначала проверять на двух виртуальных дисках (целевой и неизменяемый свидетель).
Перед любым реальным форматированием требуются точный идентификатор диска,
проверка графа зависимостей и отдельное подтверждение потери данных.

## Сделано

- Общая сцена Veyra и Wayland-сервер отделены от оконного Winit-бэкенда;
  одинаковый код Dock, окон, меню, установщика и безопасных modal rules.
- Экспериментальный feature `native-drm`: прямой Smithay DRM/KMS, libseat
  (unprivileged seat0), GBM dma-buf + EGL/GLES, libinput; без X11, родительского
  Wayland-compositor или Winit-окна. Выбор ровно одного подключённого выхода,
  CRTC и предпочтительного режима; неоднозначные цели и другие активные
  CRTC отвергаются. GPU sync и подтверждённый page-flip нужного CRTC
  перед повторным использованием буфера и callbacks.
- Относительные события мыши имеют общий с абсолютными событиями путь
  фокуса/drag/resize/Dock, координаты ограничены размером экрана.
  Базовый программный курсор отрисовывается в framebuffer; полная перерисовка,
  пока не доказана корректность damage для курсора и GBM swapchain.
- Без автоматического переключения VT, root-запуска или захвата активного
  хостового окна; отдельный активный kernel TTY, явный opt-in.
  При утрате seat первый вариант завершает сеанс, не пытается вернуть
  чужой VT или автоматически возобновить вывод.
- Сборка обычного preview остаётся оконной. В CI проверяем также feature
  нативного режима, а не публикуем непроверенный установочный образ.

## Подтверждено в отдельной VM

QEMU 11.2.0 (официальные подписанные пакеты распакованы в локальный target,
не установлены в Arch), TCG, Linux 7.3.9-arch1-1, виртуальный virtio-vga,
Mesa kms_swrast, seatd, 1280×800 при 75 Гц. Загрузка собственного
RAM-only тестового initramfs без каких-либо дисков и сети. Veyra и installer
не root. В журнале выбран настоящий card0/connector/CRTC, события page flip
с возрастающими sequence; настоящий Wayland installer зарегистрирован
в Dock. Клавиша Enter из эмулятора перевела Splash в Welcome, относительная
виртуальная мышь изменила положение программного курсора и кадр.
Скриншоты QMP сняты с framebuffer VM, не с Xvfb и не визуальный мокап. Повторный автоматический прогон: 6 подтверждённых flip, keyboard_welcome=true, relative_mouse_changed_pixels=true, no_disks=true, no_network=true.

`cargo test --workspace --locked --offline --features veyra-compositor/native-drm -- --test-threads=1`
прошёл: **684 passed, 0 failed, 22 ignored**, плюс 4 теста обновления. 5 новых тестов (relative motion и native output discovery).
Прежний installer/Dock live smoke в аутентифицированном Xvfb также прошёл,
включая reject spoof app-id, same-PID restore, Live, close и Spotlight reopen.

## Повторить безопасно

```sh
cargo build --workspace --locked --features veyra-compositor/native-drm
python scripts/build-native-vm-fixture.py --out target/native-guest-a
python tests/native_drm_vm_smoke.py --kernel /boot/vmlinuz-linux \
  --initrd target/native-guest-a/native-smoke.cpio.gz --out target/native-vm-a
```

Нужен локальный Arch с подходящим к ядру набором modules, Mesa, QEMU
с virtio-vga/virtio-input, seatd и Python, cpio, gzip, strip, ldd.
Это тестовый fixture только из известных общедоступных системных файлов,
без копирования хостовых учётных записей, домашней папки или конфигурации.
Не запускать экспериментальный режим на физическом дисплее до отдельной
проверки и согласования. Обычный режим `--desktop` не изменён.

## Оставшиеся этапы до установки на отдельный диск

1. Доработка native backend: аппаратное ускорение на реальном Intel,
   правильные DPI/refresh, смена режима, аппаратный курсор, восстановление
   после seat pause, hotplug, измерение FPS. VM с software-renderer
   не подтверждает FPS, физический вывод или macOS glass; в VM использовался
   безопасный matte fallback. Compose locale в RAM fixture отсутствовал,
   полноценный Arch rootfs должен включать locale gen и XKB compose.
2. Настоящий live Arch ISO + автономный payload, boot UEFI.
3. Отдельный privileged installer worker с обязательным exact disk
   fingerprint, операциями только над выбранным новым диском; защищаем
   существующий диск и его ESP. Создание пользователя (не root),
   hostname, locale, network, initramfs, собственный systemd-boot и
   EFI fallback path на выбранном диске, без неявной записи в чужую NVRAM.
4. Два виртуальных диска, offline install, фактический reboot в новый root,
   проверка неизменности диска-свидетеля, отказы и безопасное завершение.
5. Только после этих gates выпуск установочного ISO на GitHub и установка
   на физический дополнительный диск. Secure Boot, multiboot на одном
   диске и шифрование не заявлены как готовые.

Ни один физический диск, EFI/NVRAM, хостовые службы, VT и пакеты Arch
в этой итерации не изменялись. Установщик пока остаётся в режиме
тестового sparse image; RAM guest не является установочным ISO.
