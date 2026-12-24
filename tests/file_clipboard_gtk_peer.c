/* Disposable, real GTK3 Wayland clipboard client. No X11 / primary selection
 * / portal / network. Files and selected bytes are synthetic test fixtures. */
#include <gtk/gtk.h>
#include <string.h>
#include <stdio.h>

static gchar *payload, *output;
static GtkClipboard *clip;
static void request_done(GtkClipboard *c, GtkSelectionData *d, gpointer u) {
    const guchar *data=gtk_selection_data_get_data(d);
    gint n=gtk_selection_data_get_length(d);
    if(n>=0 && n<=65536 && data) g_file_set_contents(output,(const gchar *)data,n,NULL);
    puts("requested");fflush(stdout);
}
static void send_bytes(GtkClipboard *c,GtkSelectionData *d,guint info,gpointer u) {
    gchar *p=NULL;gsize n=0;
    if(g_file_get_contents(payload,&p,&n,NULL) && n<=65537)
        gtk_selection_data_set(d,gtk_selection_data_get_target(d),8,(guchar*)p,(gint)n);
    g_free(p);
}
static void lost(GtkClipboard *c,gpointer u) {}
static gboolean key(GtkWidget*w,GdkEventKey*e,gpointer u) {
    if(e->keyval==GDK_KEY_F5 || e->keyval==GDK_KEY_F6) {
        gtk_clipboard_request_contents(clip,gdk_atom_intern_static_string(e->keyval==GDK_KEY_F5?"text/uri-list":"x-special/gnome-copied-files"),request_done,NULL);
    } else if(e->keyval==GDK_KEY_F7) {
        GtkTargetEntry t[]={{"x-special/gnome-copied-files",0,0}};
        if(gtk_clipboard_set_with_data(clip,t,1,send_bytes,lost,NULL)){puts("exported");fflush(stdout);}
    } else if(e->keyval==GDK_KEY_F8){gtk_clipboard_clear(clip);puts("cleared");fflush(stdout);}
    else if(e->keyval==GDK_KEY_F9){gtk_clipboard_set_text(clip,"not-files",-1);puts("text");fflush(stdout);}
    else return FALSE;
    return TRUE;
}
int main(int argc,char**argv){
    if(argc!=3 || !g_getenv("VEYRA_TEST_XVFB") || !g_getenv("WAYLAND_DISPLAY")||g_getenv("DISPLAY")||g_getenv("WAYLAND_SOCKET"))return 2;
    gdk_set_allowed_backends("wayland");
    if(!gtk_init_check(&argc,&argv))return 3;
    payload=argv[1];output=argv[2];clip=gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    GtkWidget *w=gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(w),"Clipboard test peer");gtk_window_set_default_size(GTK_WINDOW(w),240,110);
    gtk_container_add(GTK_CONTAINER(w),gtk_label_new("Synthetic clipboard peer"));
    g_signal_connect(w,"key-press-event",G_CALLBACK(key),NULL);g_signal_connect(w,"destroy",G_CALLBACK(gtk_main_quit),NULL);
    gtk_widget_show_all(w);puts("mapped");fflush(stdout);gtk_main();return 0;
}
