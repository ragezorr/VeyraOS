/* Passive private-test X Present completion observer: does not submit or repaint. */
#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <xcb/xcb.h>
#include <xcb/present.h>
int main(int argc,char **argv){
    if(argc!=2 || !getenv("VEYRA_HEADLESS_GPU_RUNTIME") || !getenv("VEYRA_TEST_XVFB"))return 2;
    xcb_connection_t *c=xcb_connect(NULL,NULL);if(xcb_connection_has_error(c))return 2;
    xcb_window_t w=(xcb_window_t)strtoul(argv[1],NULL,10);
    xcb_present_event_t eid=xcb_generate_id(c);
    xcb_generic_error_t *err=xcb_request_check(c,xcb_present_select_input_checked(c,eid,w,XCB_PRESENT_EVENT_MASK_COMPLETE_NOTIFY|XCB_PRESENT_EVENT_MASK_IDLE_NOTIFY));
    if(err){free(err);return 3;}xcb_flush(c);puts("ready");fflush(stdout);
    xcb_generic_event_t *r;
    while((r=xcb_wait_for_event(c))){
        if((r->response_type&127)==XCB_GE_GENERIC){
            xcb_present_generic_event_t *h=(void*)r;struct timespec ts;clock_gettime(CLOCK_MONOTONIC,&ts);
            if(h->evtype==XCB_PRESENT_COMPLETE_NOTIFY){xcb_present_complete_notify_event_t *a=(void*)r;
                printf("%ld.%09ld complete serial=%u kind=%u mode=%u ust=%"PRIu64" msc=%"PRIu64"\n",
                 ts.tv_sec,ts.tv_nsec,a->serial,a->kind,a->mode,(uint64_t)a->ust,(uint64_t)a->msc);}
            if(h->evtype==XCB_PRESENT_IDLE_NOTIFY){xcb_present_idle_notify_event_t *a=(void*)r;
                printf("%ld.%09ld idle serial=%u pixmap=%u\n",ts.tv_sec,ts.tv_nsec,a->serial,a->pixmap);}
            fflush(stdout);
        }free(r);
    }xcb_disconnect(c);return 0;
}
