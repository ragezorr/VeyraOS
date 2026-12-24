/* Disposable legitimate xdg-shell clients, no access to host display or services. */
static struct xdg_surface *popup_parent;
static struct wl_seat *popup_seat;
static bool parent_hold_unmapped;
struct popup_slot { struct wl_surface *wl; struct xdg_surface *xdg; struct xdg_popup *role; struct wl_buffer *buf; int idx; bool hold_unmapped, first_ready; struct wl_callback *pending_frame; };
static struct popup_slot slots[2]={{.idx=0},{.idx=1}};
static int pointer_role=-2,keyboard_role=-2;
static int surface_role(struct wl_surface *s) {
    if(s==surface)return -1;
    for(int i=0;i<2;i++) if(slots[i].wl==s)return i;
    return -2;
}
static void sync_done(void *v,struct wl_callback *callback,uint32_t time) {note(v);wl_callback_destroy(callback);}
static const struct wl_callback_listener sync_listener={.done=sync_done};
static void mark_sync(const char *label) {
    struct wl_callback *c=wl_display_sync(display);wl_callback_add_listener(c,&sync_listener,(void *)label);
    wl_display_flush(display);
}
static void remove_slot(int i) {
    if(!slots[i].role)return;
    if(i==0)remove_slot(1);
    struct popup_slot *p=&slots[i];if(p->pending_frame){wl_callback_destroy(p->pending_frame);p->pending_frame=NULL;}
    xdg_popup_destroy(p->role);p->role=NULL;
    xdg_surface_destroy(p->xdg);p->xdg=NULL;wl_surface_destroy(p->wl);p->wl=NULL;
    if(p->buf){wl_buffer_destroy(p->buf);p->buf=NULL;}
    note(i?"nested-destroyed":"popup-destroyed");mark_sync(i?"sync-nested-destroy":"sync-popup-destroy");
}
static void popup_config(void *v,struct xdg_popup *role,int32_t x,int32_t y,int32_t w,int32_t h) {}
static void popup_done(void *v,struct xdg_popup *role) {
    struct popup_slot *p=v;note(p->idx?"nested-done":"popup-done");remove_slot(p->idx);
}
static void repositioned(void *v,struct xdg_popup *role,uint32_t token) {
    fprintf(events,"repositioned-token=%u\n",token);fflush(events);
}
static const struct xdg_popup_listener popup_listener={.configure=popup_config,.popup_done=popup_done,.repositioned=repositioned};
static void popup_paint(struct popup_slot *p,bool transparent) {
    const int w=p->idx?55:96,h=p->idx?31:54,n=w*h*4;
    if(!p->buf){int fd=memfd_create("veyra-popup-fixture",MFD_CLOEXEC);
        if(fd<0||ftruncate(fd,n))exit(2);
        uint32_t *a=mmap(NULL,n,PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
        if(a==MAP_FAILED)exit(2);
        for(int j=0;j<w*h;j++)a[j]=transparent?0:(p->idx?0xff27ac34:0xffeb258e);
        struct wl_shm_pool *sh=wl_shm_create_pool(shm,fd,n);
        p->buf=wl_shm_pool_create_buffer(sh,0,w,h,w*4,transparent?WL_SHM_FORMAT_ARGB8888:WL_SHM_FORMAT_XRGB8888);
        wl_shm_pool_destroy(sh);munmap(a,n);close(fd);}
    wl_surface_attach(p->wl,p->buf,0,0);wl_surface_damage(p->wl,0,0,w,h);wl_surface_commit(p->wl);
    if(transparent){mark_sync(p->idx?"sync-nested-transparent":"sync-root-transparent");return;}
    note(p->idx?"nested-buffer-committed":"popup-buffer-committed");
    mark_sync(p->idx?"sync-nested-map":"sync-popup-map");
}
static void popup_frame_done(void *arg,struct wl_callback *c,uint32_t time) {
    struct popup_slot *p=arg;wl_callback_destroy(c);p->pending_frame=NULL;p->first_ready=true;
    note(p->idx?"nested-frame-done":"root-frame-done");
    if(!p->role||p->hold_unmapped)return;
    if(p->buf)wl_buffer_destroy(p->buf);
    p->buf=NULL;popup_paint(p,false);
}
static const struct wl_callback_listener popup_frame_listener={.done=popup_frame_done};
static void popup_ack(void *v,struct xdg_surface *xs,uint32_t serial) {
    struct popup_slot *p=v;xdg_surface_ack_configure(xs,serial);if(p->hold_unmapped)return;
    if(getenv("VEYRA_QA_POPUP_FRAMES")&&!p->first_ready) {
        if(!p->pending_frame) {p->pending_frame=wl_surface_frame(p->wl);wl_callback_add_listener(p->pending_frame,&popup_frame_listener,p);
            note(p->idx?"nested-frame-request":"root-frame-request");}
        popup_paint(p,true);
    } else popup_paint(p,false);
}
static const struct xdg_surface_listener popup_surface_listener={.configure=popup_ack};
static void create_popup(int i,bool grab,uint32_t serial) {
    struct popup_slot *p=&slots[i];if(p->role||(i&&!slots[0].role))return;
    p->hold_unmapped=false;p->first_ready=false;
    struct xdg_positioner *pos=xdg_wm_base_create_positioner(wm);
    xdg_positioner_set_size(pos,i?55:96,i?31:54);xdg_positioner_set_anchor_rect(pos,i?68:46,i?18:36,1,1);
    xdg_positioner_set_anchor(pos,XDG_POSITIONER_ANCHOR_BOTTOM_RIGHT);xdg_positioner_set_gravity(pos,XDG_POSITIONER_GRAVITY_BOTTOM_RIGHT);
    p->wl=wl_compositor_create_surface(compositor);p->xdg=xdg_wm_base_get_xdg_surface(wm,p->wl);
    xdg_surface_add_listener(p->xdg,&popup_surface_listener,p);
    p->role=xdg_surface_get_popup(p->xdg,i?slots[0].xdg:popup_parent,pos);xdg_popup_add_listener(p->role,&popup_listener,p);
    if(grab){xdg_popup_grab(p->role,popup_seat,serial);note(i?"nested-grab-request":"popup-grab-request");}
    xdg_positioner_destroy(pos);wl_surface_commit(p->wl);wl_display_flush(display);
}
static void toggle_test_popup(void){if(slots[0].role)remove_slot(0);else create_popup(0,false,0);}
static void popup_keys(uint32_t code) {
    if(code==KEY_R&&slots[0].role&&xdg_popup_get_version(slots[0].role)>=3){
        struct xdg_positioner *p=xdg_wm_base_create_positioner(wm);
        xdg_positioner_set_size(p,96,54);xdg_positioner_set_anchor_rect(p,158,95,1,1);
        xdg_positioner_set_anchor(p,XDG_POSITIONER_ANCHOR_BOTTOM_RIGHT);
        xdg_positioner_set_gravity(p,XDG_POSITIONER_GRAVITY_BOTTOM_RIGHT);
        xdg_popup_reposition(slots[0].role,p,73);xdg_positioner_destroy(p);mark_sync("sync-reposition-request");
    }
    if(code==KEY_F4){
        if(slots[1].role)remove_slot(1);else if(slots[0].role)create_popup(1,false,0);}
    if(code==KEY_F5&&slots[0].role){slots[0].hold_unmapped=true;wl_surface_attach(slots[0].wl,NULL,0,0);
        wl_surface_commit(slots[0].wl);mark_sync("sync-popup-unmap");}
    if(code==KEY_F9){parent_hold_unmapped=true;wl_surface_attach(surface,NULL,0,0);wl_surface_commit(surface);mark_sync("sync-parent-unmap");}
    if(code==KEY_F10){xdg_toplevel_destroy(top);top=NULL;
        xdg_surface_destroy(popup_parent);popup_parent=NULL;wl_surface_destroy(surface);surface=NULL;mark_sync("sync-parent-close");}
    if(code==KEY_F8){fprintf(events,"key-role=%d\n",keyboard_role);fflush(events);}
}
