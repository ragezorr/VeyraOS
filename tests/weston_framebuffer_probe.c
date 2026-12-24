/* Private test-only client of the public Weston output-capture protocol.
 * No discovery of sockets: Python verifies the two private compositor PIDs and
 * passes an already-connected Unix fd. No image or captured pixels leave RAM. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wayland-client.h>
#include "capture.h"

#define FOUR(a,b,c,d) ((uint32_t)(a) | ((uint32_t)(b)<<8) | ((uint32_t)(c)<<16) | ((uint32_t)(d)<<24))
struct state {
    struct wl_shm *shm; struct wl_output *out; struct weston_capture_v1 *factory;
    struct weston_capture_source_v1 *source; struct wl_buffer *buffer;
    int w,h,status,format_score; uint32_t shmfmt, mask;
};
static void global(void *data, struct wl_registry *r, uint32_t name, const char *iface, uint32_t version) {
    struct state *s=data;
    if (!strcmp(iface, "wl_shm"))s->shm=wl_registry_bind(r,name,&wl_shm_interface,1);
    else if (!strcmp(iface,"wl_output") && !s->out)s->out=wl_registry_bind(r,name,&wl_output_interface,1);
    else if (!strcmp(iface,"weston_capture_v1"))s->factory=wl_registry_bind(r,name,&weston_capture_v1_interface,version<2?version:2);
}
static void removed(void *d,struct wl_registry *r,uint32_t id) {(void)d;(void)r;(void)id;}
static void fmt(void *data,struct weston_capture_source_v1 *src,uint32_t f) {
    (void)src;struct state *s=data; int score=0;uint32_t shmfmt=f,mask=0xffffff;
    if (f==FOUR('X','R','2','4')){score=4;shmfmt=WL_SHM_FORMAT_XRGB8888;}
    else if (f==FOUR('A','R','2','4')){score=3;shmfmt=WL_SHM_FORMAT_ARGB8888;}
    else if (f==FOUR('X','B','2','4') || f==FOUR('A','B','2','4'))score=2;
    else if(f==FOUR('X','R','3','0') || f==FOUR('X','B','3','0') || f==FOUR('A','R','3','0') ||f==FOUR('A','B','3','0')){score=1;mask=0x3fffffff;}
    if(score>s->format_score){s->format_score=score;s->shmfmt=shmfmt;s->mask=mask;}
}
static void size_ev(void *p,struct weston_capture_source_v1 *src,int32_t w,int32_t h){(void)src;struct state*s=p;s->w=w;s->h=h;}
static void complete(void *p,struct weston_capture_source_v1 *src){(void)src;((struct state*)p)->status=1;}
static void retry(void *p,struct weston_capture_source_v1 *src){(void)src;((struct state*)p)->status=-1;}
static void failed(void *p,struct weston_capture_source_v1 *src,const char *msg){(void)src;fprintf(stderr,"private capture failed: %.180s\n", msg?msg:"unknown");((struct state*)p)->status=-1;}
static void formats_done(void *p,struct weston_capture_source_v1 *src){(void)p;(void)src;}
int main(int argc,char **argv){
    if(argc!=4)return 2;
    int fd=atoi(argv[1]),w=atoi(argv[2]),h=atoi(argv[3]);
    if(fd<3 || w<64 || h<64 || w>4096 || h>4096)return 2;
    struct state s={0};struct wl_display*d=wl_display_connect_to_fd(fd);if(!d)return 3;
    struct wl_registry*r=wl_display_get_registry(d);
    const struct wl_registry_listener reg={.global=global,.global_remove=removed};
    if(wl_registry_add_listener(r,&reg,&s)<0||wl_display_roundtrip(d)<0||!s.factory||!s.shm||!s.out)return 4;
    s.source=weston_capture_v1_create(s.factory,s.out,WESTON_CAPTURE_V1_SOURCE_FRAMEBUFFER);
    const struct weston_capture_source_v1_listener cb={.format=fmt,.size=size_ev,.complete=complete,.retry=retry,.failed=failed,.formats_done=formats_done};
    if(weston_capture_source_v1_add_listener(s.source,&cb,&s)<0 || wl_display_roundtrip(d)<0)return 5;
    if(s.w!=w||s.h!=h||!s.format_score){fprintf(stderr,"mismatched dimensions or no known 32-bit format: %dx%d score=%d\n",s.w,s.h,s.format_score);return 5;}
    int bytes=4*w*h;int mem=memfd_create("veyra-private-output-probe",MFD_CLOEXEC);
    if(mem<0||ftruncate(mem,bytes)<0)return 6;
    uint32_t*rgb=mmap(NULL,bytes,PROT_READ|PROT_WRITE,MAP_SHARED,mem,0);
    if(rgb==MAP_FAILED)return 6;
    struct wl_shm_pool*pool=wl_shm_create_pool(s.shm,mem,bytes);
    s.buffer=wl_shm_pool_create_buffer(pool,0,w,h,4*w,s.shmfmt);wl_shm_pool_destroy(pool);close(mem);
    uint32_t *base=calloc((size_t)w*h,4);if(!base)return 6;
    int bx=-1,by=-1,bw=-1,bh=-1;char line[128],cmd;int x,y,rw,rh;
    puts("READY");fflush(stdout);
    while(fgets(line,sizeof(line),stdin)){
        if(sscanf(line," %c %d %d %d %d",&cmd,&x,&y,&rw,&rh)!=5 || (cmd!='B'&&cmd!='P'&&cmd!='C') || x<0||y<0||rw<=0||rh<=0||rw>w||rh>h||x>w-rw||y>h-rh)return 7;
        if(cmd!='B'&&(x!=bx||y!=by||rw!=bw||rh!=bh))return 7;
        s.status=0;weston_capture_source_v1_capture(s.source,s.buffer);
        while(!s.status && wl_display_dispatch(d)>=0){}
        if(s.status!=1)return 8;
        int changed=0;
        for(int j=0;j<rh;j++){for(int i=0;i<rw;i++){
            uint32_t pixel=rgb[(y+j)*w+x+i]&s.mask;
            if(cmd=='B')base[j*rw+i]=pixel;
            else if(cmd=='C'){
                changed|=base[j*rw+i]!=pixel;
                base[j*rw+i]=pixel;
            }else if(base[j*rw+i]!=pixel){changed=1;break;}
        }if(changed&&cmd=='P')break;}
        if(cmd=='B'){bx=x;by=y;bw=rw;bh=rh;}
        printf("%d\n",changed);fflush(stdout);
    }
    free(base);wl_buffer_destroy(s.buffer);weston_capture_source_v1_destroy(s.source);
    munmap(rgb,bytes);wl_display_disconnect(d);return 0;
}
