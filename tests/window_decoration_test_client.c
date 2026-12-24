/* Disposable native Wayland client for window_decoration_live_smoke.py. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/input-event-codes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include "xdg-shell-client-protocol.h"
#include "xdg-decoration-client-protocol.h"

static struct wl_display *display;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct wl_surface *surface;
static struct wl_buffer *buffer;
static struct wl_pointer *pointer;
static struct wl_keyboard *keyboard;
static struct xdg_wm_base *wm;
static struct xdg_toplevel *top;
static struct zxdg_decoration_manager_v1 *manager;
static FILE *events;
static int width = 316, height = 210, buffer_width, buffer_height;
static bool running = true, wants_full, maximized, fullscreen, resizing, activated;
static unsigned expected_mode, agreed_mode;
static wl_fixed_t px, py;
static uint32_t content;

static void note(const char *msg)
{
    fprintf(events, "%s pid=%ld\n", msg, (long)getpid());
    fflush(events);
}
#ifdef VEYRA_QA_POPUP
#include "window_damage_popup_fixture.h"
#endif
static void ping(void *u, struct xdg_wm_base *xdg, uint32_t serial)
{
    xdg_wm_base_pong(xdg, serial);
}
static const struct xdg_wm_base_listener wm_listener = { .ping = ping };

static void pointer_enter(void *u, struct wl_pointer *p, uint32_t serial, struct wl_surface *s, wl_fixed_t x, wl_fixed_t y)
{
#ifdef VEYRA_QA_POPUP
    pointer_role=surface_role(s);
#endif
    px=x; py=y;
}
static void pointer_leave(void *u, struct wl_pointer *p, uint32_t serial, struct wl_surface *s) {}
static void pointer_motion(void *u, struct wl_pointer *p, uint32_t tm, wl_fixed_t x, wl_fixed_t y)
{
    px=x; py=y;
}
static void pointer_button(void *u, struct wl_pointer *p, uint32_t serial, uint32_t tm, uint32_t button, uint32_t state)
{
#ifdef VEYRA_QA_POPUP
    fprintf(events,"hit-role=%d state=%u button=%u\n",pointer_role,state,button);fflush(events);
    if(button==BTN_RIGHT && state==WL_POINTER_BUTTON_STATE_PRESSED && pointer_role>=-1 && pointer_role<=0)
        create_popup(pointer_role+1,true,serial);
#endif
    fprintf(events, "content-button state=%u button=%u at=%d,%d\n", state, button,
            wl_fixed_to_int(px), wl_fixed_to_int(py));
    fflush(events);
}
static void pointer_axis(void *u, struct wl_pointer *p, uint32_t time, uint32_t axis, wl_fixed_t value) {}
static const struct wl_pointer_listener pointer_listener = {
    .enter=pointer_enter, .leave=pointer_leave, .motion=pointer_motion,
    .button=pointer_button, .axis=pointer_axis,
};
static void keymap(void *u, struct wl_keyboard *k, uint32_t fmt, int32_t fd, uint32_t size)
{
    close(fd);
}
static void enter(void *u, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s, struct wl_array *keys)
{
#ifdef VEYRA_QA_POPUP
    keyboard_role=surface_role(s);
#endif
    note("focused");
}
static void leave(void *u, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s)
{
    note("unfocused");
}
static void key(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t time, uint32_t code, uint32_t state)
{
    if (state != WL_KEYBOARD_KEY_STATE_PRESSED)
        return;
#ifdef VEYRA_QA_POPUP
    if (code == KEY_F7) toggle_test_popup();
    popup_keys(code);
#endif
    if (code == KEY_F8)
        note("received-f8");
    if (code == KEY_F6) {
        wants_full = !wants_full;
        if (wants_full)
            xdg_toplevel_set_fullscreen(top, NULL);
        else
            xdg_toplevel_unset_fullscreen(top);
        note(wants_full ? "request-fullscreen" : "request-unfullscreen");
    }
    if (code == KEY_ESC)
        running = false;
}
static void mods(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t d, uint32_t l, uint32_t s, uint32_t g) {}
static const struct wl_keyboard_listener keyboard_listener = {
    .keymap=keymap, .enter=enter, .leave=leave, .key=key, .modifiers=mods,
};
static void seat_caps(void *u, struct wl_seat *seat, uint32_t caps)
{
#ifdef VEYRA_QA_POPUP
    popup_seat=seat;
#endif
    if (!keyboard && (caps & WL_SEAT_CAPABILITY_KEYBOARD)) {
        keyboard=wl_seat_get_keyboard(seat);
        wl_keyboard_add_listener(keyboard,&keyboard_listener,NULL);
    }
    if (!pointer && (caps & WL_SEAT_CAPABILITY_POINTER)) {
        pointer=wl_seat_get_pointer(seat);
        wl_pointer_add_listener(pointer,&pointer_listener,NULL);
    }
}
static const struct wl_seat_listener seat_listener={ .capabilities=seat_caps };
static void global(void *u, struct wl_registry *r, uint32_t n, const char *name, uint32_t v)
{
    if (!strcmp(name,wl_compositor_interface.name))
        compositor=wl_registry_bind(r,n,&wl_compositor_interface,1);
    else if (!strcmp(name,wl_shm_interface.name))
        shm=wl_registry_bind(r,n,&wl_shm_interface,1);
    else if (!strcmp(name,xdg_wm_base_interface.name)) {
        #ifdef VEYRA_QA_POPUP
        wm=wl_registry_bind(r,n,&xdg_wm_base_interface,v<3?v:3);
#else
        wm=wl_registry_bind(r,n,&xdg_wm_base_interface,1);
#endif
        xdg_wm_base_add_listener(wm,&wm_listener,NULL);
    } else if (!strcmp(name,zxdg_decoration_manager_v1_interface.name)) {
        manager=wl_registry_bind(r,n,&zxdg_decoration_manager_v1_interface,1);
    } else if (!strcmp(name,wl_seat_interface.name)) {
        struct wl_seat *seat=wl_registry_bind(r,n,&wl_seat_interface,1);
        wl_seat_add_listener(seat,&seat_listener,NULL);
    }
}
static void global_remove(void *u, struct wl_registry *r, uint32_t n) {}
static const struct wl_registry_listener registry_listener={ .global=global, .global_remove=global_remove };

static const int def_width=316, def_height=210;
static void configure(void *unused, struct xdg_surface *xdg, uint32_t serial)
{
    xdg_surface_ack_configure(xdg,serial);
#ifdef VEYRA_QA_POPUP
    if(parent_hold_unmapped)return;
#endif
    xdg_surface_set_window_geometry(xdg,0,0,width,height);
    if (!buffer || width!=buffer_width || height!=buffer_height) {
        int stride=width*4;
        size_t length=(size_t)height*stride;
        int fd=memfd_create("veyra-decorations-test",MFD_CLOEXEC);
        if (fd<0 || ftruncate(fd,(off_t)length)!=0)
            exit(2);
        uint32_t *pixel=mmap(NULL,length,PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
        if (pixel==MAP_FAILED)
            exit(2);
        for (int y=0; y<height; y++) {
            for (int x=0; x<width; x++) {
                uint32_t ink=content;
                /* Distinguish client-owned titlebar layout and visible corner. */
                if (expected_mode==1 && y<28)
                    ink=0xff184471;
                if (x>=9 && x<22 && y>=4 && y<17)
                    ink=0xfffaf1d5;
                if (x>=26 && x<53 && y>=20 && y<26)
                    ink=0xff1c2940;
                pixel[y*width+x]=ink;
            }
        }
        struct wl_shm_pool *pool=wl_shm_create_pool(shm,fd,(int)length);
        struct wl_buffer *next=wl_shm_pool_create_buffer(pool,0,width,height,stride,WL_SHM_FORMAT_XRGB8888);
        wl_shm_pool_destroy(pool);
        munmap(pixel,length);
        close(fd);
        if (buffer)
            wl_buffer_destroy(buffer);
        buffer=next;
        buffer_width=width;
        buffer_height=height;
    }
    wl_surface_attach(surface,buffer,0,0);
    wl_surface_damage(surface,0,0,width,height);
    wl_surface_commit(surface);
    fprintf(events,"commit mode=%u size=%dx%d max=%d full=%d resizing=%d active=%d\n",
            agreed_mode,width,height,maximized,fullscreen,resizing,activated);
    fflush(events);
}
static const struct xdg_surface_listener surface_listener={ .configure=configure };
static void top_configure(void *u, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *states)
{
    uint32_t *v;
    maximized=fullscreen=activated=resizing=false;
    wl_array_for_each(v,states) {
        maximized|=*v==XDG_TOPLEVEL_STATE_MAXIMIZED;
        fullscreen|=*v==XDG_TOPLEVEL_STATE_FULLSCREEN;
        activated|=*v==XDG_TOPLEVEL_STATE_ACTIVATED;
        resizing|=*v==XDG_TOPLEVEL_STATE_RESIZING;
    }
    /* Preserve last explicit size on focus-only events while arranged. */
    width=w>0&&w<=2048?w:(maximized||fullscreen||resizing?width:def_width);
    height=h>0&&h<=1600?h:(maximized||fullscreen||resizing?height:def_height);
}
static void top_close(void *u, struct xdg_toplevel *t) { note("close-event"); running=false; }
static const struct xdg_toplevel_listener top_listener={ .configure=top_configure, .close=top_close };
static void decor_configure(void *u,struct zxdg_toplevel_decoration_v1 *deco,uint32_t mode)
{
    agreed_mode=mode;
    fprintf(events,"decoration mode=%u\n",mode);
    fflush(events);
}
static const struct zxdg_toplevel_decoration_v1_listener decoration_listener={ .configure=decor_configure };

int main(int argc,char **argv)
{
    static const char prefix[]="/tmp/veyra-dock-catalog.";
    const char *socket=getenv("WAYLAND_DISPLAY");
    if ((argc!=1 && argc!=2) || strncmp(argv[0],prefix,sizeof(prefix)-1)!=0 ||
        !socket || strncmp(socket,prefix,sizeof(prefix)-1)!=0 ||
        getenv("WAYLAND_SOCKET") || getenv("DISPLAY"))
        return 2;
    const char *title,*id,*mode=argc==2 ? argv[1] : "server";
    if (!strcmp(mode,"server")) {
        expected_mode=2; content=0xff317d87;
        title="Проверка окна"; id="org.veyra.qa.ServerDecor";
    } else if (!strcmp(mode,"client")) {
        expected_mode=1; content=0xff4a83be;
        title="Проверка клиентской рамки"; id="org.veyra.qa.ClientDecor";
    } else if (!strcmp(mode,"bare")) {
        expected_mode=0; content=0xff982c6b;
        title="Проверка без рамки"; id="org.veyra.qa.NoDecor";
    } else {
        return 2;
    }
    char *logfile=NULL;
    if (asprintf(&logfile,"%s-%s.events",argv[0],mode)<0)
        return 2;
    int fd=open(logfile,O_WRONLY|O_CREAT|O_APPEND|O_CLOEXEC|O_NOFOLLOW,0600);
    free(logfile);
    if (fd<0 || !(events=fdopen(fd,"a")))
        return 2;
    display=wl_display_connect(socket);
    if (!display)
        return 2;
    note("start");
    struct wl_registry *r=wl_display_get_registry(display);
    wl_registry_add_listener(r,&registry_listener,NULL);
    if (wl_display_roundtrip(display)<0 || !compositor || !shm || !wm)
        return 2;
    surface=wl_compositor_create_surface(compositor);
    struct xdg_surface *xdg=xdg_wm_base_get_xdg_surface(wm,surface);
#ifdef VEYRA_QA_POPUP
    popup_parent=xdg;
#endif
    xdg_surface_add_listener(xdg,&surface_listener,NULL);
    top=xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(top,&top_listener,NULL);
    xdg_toplevel_set_app_id(top,id);
    xdg_toplevel_set_title(top,title);
    struct zxdg_toplevel_decoration_v1 *decoration=NULL;
    if (expected_mode) {
        if (!manager)
            return 2;
        decoration=zxdg_decoration_manager_v1_get_toplevel_decoration(manager,top);
        zxdg_toplevel_decoration_v1_add_listener(decoration,&decoration_listener,NULL);
        zxdg_toplevel_decoration_v1_set_mode(decoration,expected_mode);
    }
    if (getenv("VEYRA_QA_INITIAL_FULLSCREEN")) {
        wants_full=true;
        xdg_toplevel_set_fullscreen(top,NULL);
    }
    wl_surface_commit(surface);
    while (running && wl_display_dispatch(display)>=0) {}
    note("exit");
    if (decoration)
        zxdg_toplevel_decoration_v1_destroy(decoration);
    if(top) {xdg_toplevel_destroy(top);xdg_surface_destroy(xdg);}
    wl_display_flush(display);
    wl_display_disconnect(display);
    fclose(events);
    return 0;
}
