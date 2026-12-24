/* Isolated synthetic foreign Wayland DnD peer; no actual file or network I/O. */
#include <gtk/gtk.h>
#include <stdio.h>
static void data_get(GtkWidget*w,GdkDragContext*c,GtkSelectionData*d,guint info,guint time,gpointer u){
    const guchar payload[]="forged-not-a-veyra-lease";
    gtk_selection_data_set(d,gtk_selection_data_get_target(d),8,payload,sizeof(payload)-1);
    puts("foreign data requested");fflush(stdout);
}
static void receive(GtkWidget*w,GdkDragContext*c,gint x,gint y,GtkSelectionData*d,guint info,guint time,gpointer u){
    puts("foreign received data");fflush(stdout);gtk_drag_finish(c,FALSE,FALSE,time);
}
static void begin(GtkWidget*w,GdkDragContext*c,gpointer u){puts("foreign drag begin");fflush(stdout);}
int main(int argc,char**argv){
    if(!g_getenv("VEYRA_TEST_XVFB")||!g_getenv("WAYLAND_DISPLAY")||g_getenv("DISPLAY"))return 2;
    gdk_set_allowed_backends("wayland");if(!gtk_init_check(&argc,&argv))return 3;
    GtkWidget*w=gtk_window_new(GTK_WINDOW_TOPLEVEL);gtk_window_set_title(GTK_WINDOW(w),"Foreign DnD test peer");
    gtk_window_set_default_size(GTK_WINDOW(w),240,130);
    GtkWidget* box=gtk_event_box_new();gtk_container_add(GTK_CONTAINER(w),box);
    gtk_container_add(GTK_CONTAINER(box),gtk_label_new("Synthetic drag peer"));
    GtkTargetEntry targets[]={{"application/vnd.veyra.files-lease-v1",0,0},{"text/uri-list",0,1}};
    gtk_drag_source_set(box,GDK_BUTTON1_MASK,targets,2,GDK_ACTION_COPY|GDK_ACTION_MOVE);
    gtk_drag_dest_set(box,GTK_DEST_DEFAULT_ALL,targets,2,GDK_ACTION_COPY|GDK_ACTION_MOVE);
    g_signal_connect(box,"drag-begin",G_CALLBACK(begin),NULL);
    g_signal_connect(box,"drag-data-get",G_CALLBACK(data_get),NULL);
    g_signal_connect(box,"drag-data-received",G_CALLBACK(receive),NULL);
    g_signal_connect(w,"destroy",G_CALLBACK(gtk_main_quit),NULL);
    gtk_widget_show_all(w);puts("mapped");fflush(stdout);gtk_main();return 0;
}
