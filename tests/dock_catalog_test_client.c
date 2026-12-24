/* Disposable client for dock_catalog_live_smoke.py. Paints an opaque fixture
 * Wayland window. No application commands, user data, network or host bus. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <gio/gio.h>
#include <linux/input-event-codes.h>
#include <poll.h>
#include <time.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wayland-client.h>
#include "xdg-shell-client-protocol.h"

static struct wl_display *display;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct wl_keyboard *keyboard;
static struct wl_pointer *pointer;
static int pointer_window;
static struct xdg_wm_base *wm;
static bool running = true;
static const char *desktop_id, *primary_title;
static int active_window;
static bool confirm_close_locally;
#ifdef VEYRA_QA_LAUNCHER_HANDOFF
static int launcher_lifetime = -1;
#endif
static uint64_t repaint_due_ms;
static int repaint_id;
static struct fixture_win {
    struct wl_surface *surface;
    struct xdg_surface *xdg;
    struct xdg_toplevel *top;
    struct wl_buffer *buffer;
    uint32_t ink;
    int id;
} windows[2];

static void add_window(struct fixture_win *, int, const char *);
static void remove_window(struct fixture_win *);
static void repaint_window(struct fixture_win *);

static uint64_t monotonic_ms(void)
{
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0)
        exit(2);
    return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}

static GDBusConnection *notification_bus;
static FILE *logfile;
static const int width = 308, height = 164;

static void note(const char *msg)
{
    fprintf(logfile, "%s pid=%ld\n", msg, (long)getpid());
    fflush(logfile);
}

static void window_note(const char *msg, int id)
{
    fprintf(logfile, "%s id=%d pid=%ld\n", msg, id, (long)getpid());
    fflush(logfile);
}

static int surface_id(struct wl_surface *s)
{
    for (unsigned i=0; i<2; i++) {
        if (s != NULL && windows[i].surface == s)
            return windows[i].id;
    }
    return 0;
}

/* Only a valid test session bus can receive a fixture notification; this
 * path never joins the usual per-user bus. The process itself sends Notify,
 * so a helper cannot accidentally substitute its credentials. */
static bool notify_fixture(void)
{
    static const char prefix[] = "unix:path=/tmp/veyra-notify.";
    const char *bus = getenv("DBUS_SESSION_BUS_ADDRESS");
    if (!bus || strncmp(bus, prefix, sizeof(prefix)-1) != 0)
        return false;
    const char *socket = bus + strlen("unix:path=");
    const char *slash = strrchr(socket, '/');
    if (!slash || strcmp(slash, "/bus") || strchr(bus + sizeof(prefix)-1, '/') != slash)
        return false;
    char *parent = strndup(socket, slash - socket);
    struct stat directory, endpoint;
    bool private = parent && lstat(parent, &directory) == 0 && S_ISDIR(directory.st_mode)
        && (directory.st_mode & 0777) == 0700 && directory.st_uid == geteuid()
        && lstat(socket, &endpoint) == 0 && S_ISSOCK(endpoint.st_mode) && endpoint.st_uid == geteuid();
    free(parent);
    if (!private)
        return false;
    if (!notification_bus) {
        notification_bus = g_dbus_connection_new_for_address_sync(bus,
            G_DBUS_CONNECTION_FLAGS_AUTHENTICATION_CLIENT |
            G_DBUS_CONNECTION_FLAGS_MESSAGE_BUS_CONNECTION, NULL, NULL, NULL);
        if (!notification_bus)
            return false;
    }
    GVariantBuilder hints;
    g_variant_builder_init(&hints, G_VARIANT_TYPE("a{sv}"));
    g_variant_builder_add(&hints, "{sv}", "desktop-entry", g_variant_new_string(desktop_id));
    g_variant_builder_add(&hints, "{sv}", "suppress-sound", g_variant_new_boolean(TRUE));
    GVariant *reply = g_dbus_connection_call_sync(notification_bus, "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify",
        g_variant_new("(susss@as@a{sv}i)", "Fixture Dock source", 0u, "", "Fixture test only",
            "Temporary notification from a disposable Wayland client.",
            g_variant_new_strv(NULL, 0), g_variant_builder_end(&hints), 0),
        G_VARIANT_TYPE("(u)"), G_DBUS_CALL_FLAGS_NO_AUTO_START, 1300, NULL, NULL);
    if (!reply)
        return false;
    g_variant_unref(reply);
    return true;
}

static void ping(void *unused, struct xdg_wm_base *xdg, uint32_t serial)
{
    xdg_wm_base_pong(xdg, serial);
}
static const struct xdg_wm_base_listener wm_listener = { .ping = ping };

static void keymap(void *u, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size)
{
    close(fd);
}
static void enter(void *u, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s, struct wl_array *keys)
{
    active_window=surface_id(s);
    note("focused");
    window_note("window-focused",active_window);
}
static void leave(void *u, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s)
{
    note("unfocused");
    window_note("window-unfocused",surface_id(s));
    active_window=0;
}
static void key(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t time, uint32_t code, uint32_t state)
{
    fprintf(logfile, "window-key id=%d code=%u state=%u pid=%ld\n",
            active_window, code, state, (long)getpid());
    fflush(logfile);
    if (state != WL_KEYBOARD_KEY_STATE_PRESSED)
        return;
#ifdef VEYRA_QA_LAUNCHER_HANDOFF
    if (code == KEY_F5 && launcher_lifetime != -1) {
        close(launcher_lifetime);
        launcher_lifetime = -1;
        note("launcher-released");
    }
#endif
    if (code == KEY_F6 && active_window >= 1 && active_window <= 2) {
        // Later independent buffer commit: prove an already opened
        // compositor preview follows real client content changes.
        repaint_id=active_window;
        repaint_due_ms=monotonic_ms()+2300;
        window_note("window-repaint-armed",active_window);
    }
    if (code == KEY_F7 && !windows[1].surface) {
        confirm_close_locally=true;
        windows[1].ink=0xffa257dc;
        add_window(&windows[1],2,"Veyra QA Second Window");
    }
    if (code == KEY_F8) {
        note("received-f8");
        window_note("window-f8",active_window);
    }
    if (code == KEY_F10 && active_window >= 1 && active_window <= 2)
        remove_window(&windows[active_window-1]);
    if (code == KEY_F11 && active_window >= 1 && active_window <= 2) {
        struct fixture_win *win=&windows[active_window-1];
        window_note("window-minimize-request",win->id);
        xdg_toplevel_set_minimized(win->top);
    }
    if (code == KEY_F9)
        note(notify_fixture() ? "notification-sent" : "notification-unavailable");
    if (code == KEY_ESC)
        running = false;
}
static void mods(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t d, uint32_t l, uint32_t s, uint32_t g)
{
}
static const struct wl_keyboard_listener keyboard_listener = {
    .keymap = keymap, .enter = enter, .leave = leave, .key = key, .modifiers = mods,
};
/* Observe actual protocol button delivery; overview/modal tests can distinguish
 * an intercepted selector click from an accidental click into a client. */
static void pointer_enter(void *u, struct wl_pointer *p, uint32_t serial,
                          struct wl_surface *surface, wl_fixed_t x, wl_fixed_t y)
{
    pointer_window=surface_id(surface);
}
static void pointer_leave(void *u, struct wl_pointer *p, uint32_t serial, struct wl_surface *surface)
{
    pointer_window=0;
}
static void pointer_motion(void *u, struct wl_pointer *p, uint32_t time, wl_fixed_t x, wl_fixed_t y) {}
static void pointer_button(void *u, struct wl_pointer *p, uint32_t serial, uint32_t time,
                           uint32_t button, uint32_t state)
{
    fprintf(logfile, "window-button id=%d code=%u state=%u pid=%ld\n",
            pointer_window, button, state, (long)getpid());
    fflush(logfile);
}
static void pointer_axis(void *u, struct wl_pointer *p, uint32_t time, uint32_t axis, wl_fixed_t value) {}
static const struct wl_pointer_listener pointer_listener = {
    .enter = pointer_enter, .leave = pointer_leave, .motion = pointer_motion,
    .button = pointer_button, .axis = pointer_axis,
};
static void seat_caps(void *u, struct wl_seat *seat, uint32_t caps)
{
    if (!keyboard && (caps & WL_SEAT_CAPABILITY_KEYBOARD)) {
        keyboard = wl_seat_get_keyboard(seat);
        wl_keyboard_add_listener(keyboard, &keyboard_listener, NULL);
    }
    if (!pointer && (caps & WL_SEAT_CAPABILITY_POINTER)) {
        pointer = wl_seat_get_pointer(seat);
        wl_pointer_add_listener(pointer, &pointer_listener, NULL);
    }
}
static const struct wl_seat_listener seat_listener = { .capabilities = seat_caps };

static void global(void *u, struct wl_registry *r, uint32_t n, const char *name, uint32_t v)
{
    if (strcmp(name, wl_compositor_interface.name) == 0)
        compositor = wl_registry_bind(r, n, &wl_compositor_interface, 1);
    else if (strcmp(name, wl_shm_interface.name) == 0)
        shm = wl_registry_bind(r, n, &wl_shm_interface, 1);
    else if (strcmp(name, xdg_wm_base_interface.name) == 0) {
        wm = wl_registry_bind(r, n, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(wm, &wm_listener, NULL);
    } else if (strcmp(name, wl_seat_interface.name) == 0) {
        struct wl_seat *seat = wl_registry_bind(r, n, &wl_seat_interface, 1);
        wl_seat_add_listener(seat, &seat_listener, NULL);
    }
}
static void global_remove(void *u, struct wl_registry *r, uint32_t n) {}
static const struct wl_registry_listener registry_listener = {
    .global = global, .global_remove = global_remove
};

static struct wl_buffer *paint_buffer(struct fixture_win *win)
{
    int stride = width * 4;
    size_t length = (size_t)height * stride;
    int fd = memfd_create("veyra-dock-qa", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, (off_t)length) != 0)
        exit(2);
    uint32_t *pixel = mmap(NULL, length, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixel == MAP_FAILED)
        exit(2);
    for (int y = 0; y < height; y++) {
        for (int x = 0; x < width; x++) {
            bool marker = (x >= 26 && x <= 281 && y >= 50 && y <= 118)
                || (x > 10 && x < 26 && y < 36);
            pixel[y * width + x] = marker ? win->ink : 0xff273349;
        }
    }
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, (int)length);
    struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, width, height, stride, WL_SHM_FORMAT_XRGB8888);
    wl_shm_pool_destroy(pool);
    munmap(pixel, length);
    close(fd);
    return buffer;
}

static void attach_buffer(struct fixture_win *win)
{
    wl_surface_attach(win->surface, win->buffer, 0, 0);
    wl_surface_damage(win->surface, 0, 0, width, height);
    wl_surface_commit(win->surface);
}

static void repaint_window(struct fixture_win *win)
{
    if (!win->surface || !win->buffer)
        return;
    struct wl_buffer *old=win->buffer;
    win->ink ^= 0x00ffffff;
    win->buffer=paint_buffer(win);
    attach_buffer(win);
    wl_buffer_destroy(old);
    window_note("window-repaint",win->id);
}

static void configure(void *data, struct xdg_surface *xdg, uint32_t serial)
{
    struct fixture_win *win=data;
    xdg_surface_ack_configure(xdg, serial);
    xdg_surface_set_window_geometry(xdg, 0, 0, width, height);
    if (!win->buffer) {
        win->buffer=paint_buffer(win);
        note("ready");
        window_note("window-ready",win->id);
    }
    attach_buffer(win);
}
static const struct xdg_surface_listener surface_listener = { .configure = configure };
static void toplevel_configure(void *u, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *states) {}
static void toplevel_close(void *u, struct xdg_toplevel *t)
{
    struct fixture_win *win=u;
    window_note("window-close-request",win->id);
    // A multi-window fixture represents an app which must confirm closing
    // documents. The real xdg-close requests are visible independently of
    // whether the client accepts them (it closes the active window on F10).
    if (!confirm_close_locally)
        running=false;
}
static const struct xdg_toplevel_listener toplevel_listener = {
    .configure = toplevel_configure, .close = toplevel_close
};

static void add_window(struct fixture_win *win, int id, const char *title)
{
    win->id=id;
    win->surface=wl_compositor_create_surface(compositor);
    win->xdg=xdg_wm_base_get_xdg_surface(wm,win->surface);
    xdg_surface_add_listener(win->xdg,&surface_listener,win);
    win->top=xdg_surface_get_toplevel(win->xdg);
    xdg_toplevel_add_listener(win->top,&toplevel_listener,win);
    xdg_toplevel_set_app_id(win->top,desktop_id);
    xdg_toplevel_set_title(win->top,title);
    wl_surface_commit(win->surface);
}

static void remove_window(struct fixture_win *win)
{
    if (!win->surface)
        return;
    window_note("window-closed",win->id);
    xdg_toplevel_destroy(win->top);
    xdg_surface_destroy(win->xdg);
    wl_surface_destroy(win->surface);
    if (win->buffer)
        wl_buffer_destroy(win->buffer);
    win->surface=NULL;
    win->buffer=NULL;
    if (active_window==win->id)
        active_window=0;
    if (!windows[0].surface && !windows[1].surface)
        running=false;
}

/* Wayland's standard single-threaded prepare/read/cancel dispatch pattern,
 * only waking early for the explicitly armed one-shot synthetic repaint. */
static int dispatch_next(void)
{
    while (wl_display_prepare_read(display) != 0) {
        if (wl_display_dispatch_pending(display) < 0)
            return -1;
        if (!running)
            return 0;
    }
    struct pollfd fd={.fd=wl_display_get_fd(display),.events=POLLIN};
    if (wl_display_flush(display) < 0) {
        if (errno == EAGAIN)
            fd.events |= POLLOUT;
        else {
            wl_display_cancel_read(display);
            return -1;
        }
    }
    int timeout=-1;
    if (repaint_due_ms) {
        uint64_t now=monotonic_ms();
        timeout=now>=repaint_due_ms ? 0 : (int)(repaint_due_ms-now);
    }
    int ready=poll(&fd,1,timeout);
    if (ready>0 && (fd.revents & POLLIN)) {
        if (wl_display_read_events(display)<0)
            return -1;
    } else {
        wl_display_cancel_read(display);
        if ((ready<0 && errno!=EINTR) || (ready>0 && (fd.revents & (POLLHUP|POLLERR|POLLNVAL))))
            return -1;
    }
    if (wl_display_dispatch_pending(display)<0)
        return -1;
    if (running && repaint_due_ms && monotonic_ms()>=repaint_due_ms) {
        repaint_due_ms=0;
        if (repaint_id>=1 && repaint_id<=2)
            repaint_window(&windows[repaint_id-1]);
    }
    return 0;
}

int main(int argc, char **argv)
{
    static const struct {
        const char *basename, *id, *title;
        uint32_t ink;
    } fixture[] = {
        {"veyra-dock-test-client",   "org.veyra.qa.Cobalt", "Veyra QA Cobalt", 0xff2677bf},
        {"veyra-dock-test-client-2", "org.veyra.qa.Amber",  "Veyra QA Amber",  0xffda8d1e},
        {"veyra-dock-test-client-3", "org.veyra.qa.Jade",   "Veyra QA Jade",   0xff189e76},
        {"veyra-dock-test-client-4", "org.veyra.qa.Rose",   "Veyra QA Rose",   0xffdf578e},
        {"veyra-dock-test-client-5", "org.veyra.qa.Pearl",  "Veyra QA Pearl",  0xfff1ebd9},
        {"veyra-dock-test-peer",     "org.veyra.qa.Cobalt", "Veyra QA Other Peer", 0xffcf5029},
    };
    if (argc != 1 || strncmp(argv[0], "/tmp/veyra-dock-catalog.", sizeof("/tmp/veyra-dock-catalog.") - 1) != 0)
        return 2;
    const char *base = strrchr(argv[0], '/');
    if (!base)
        return 2;
    ++base;
    unsigned i = 0;
    for (; i < sizeof(fixture) / sizeof(*fixture) && strcmp(base, fixture[i].basename); i++) {}
    if (i >= sizeof(fixture) / sizeof(*fixture))
        return 2;
    const char *wayland = getenv("WAYLAND_DISPLAY");
    /* Refuse any default, borrowed or host display. */
    if (!wayland || strncmp(wayland, "/tmp/veyra-dock-catalog.", sizeof("/tmp/veyra-dock-catalog.") - 1) != 0
        || getenv("WAYLAND_SOCKET") || getenv("DISPLAY"))
        return 2;
    char *logpath = NULL;
    if (asprintf(&logpath, "%s.events", argv[0]) < 0)
        return 2;
    int fd = open(logpath, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC | O_NOFOLLOW, 0600);
    free(logpath);
    if (fd < 0 || !(logfile = fdopen(fd, "a")))
        return 2;
#ifdef VEYRA_QA_LAUNCHER_HANDOFF
    // The original launched executable stays alive until the tested, already
    // mapped same-executable GUI child explicitly releases it (F5).
    if (i == 0) {
        int lifetime[2];
        if (pipe2(lifetime, O_CLOEXEC) < 0)
            return 2;
        note("launcher-start");
        pid_t child = fork();
        if (child < 0)
            return 2;
        if (child > 0) {
            char byte;
            close(lifetime[1]);
            while (read(lifetime[0], &byte, 1) < 0 && errno == EINTR) {}
            close(lifetime[0]);
            _exit(0);
        }
        close(lifetime[0]);
        launcher_lifetime = lifetime[1];
    }
#endif
    windows[0].ink = fixture[i].ink;
    desktop_id = fixture[i].id;
    primary_title = fixture[i].title;
    display = wl_display_connect(wayland);
    if (!display)
        return 2;
    note("start");
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !compositor || !shm || !wm)
        return 2;
    add_window(&windows[0],1,primary_title);
    while (running && dispatch_next() >= 0) {}
    note("exit");
    remove_window(&windows[1]);
    remove_window(&windows[0]);
    wl_display_flush(display);
    wl_display_disconnect(display);
    if (notification_bus)
        g_object_unref(notification_bus);
    fclose(logfile);
    return 0;
}
