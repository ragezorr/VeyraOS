// Disposable QMenu to verify the actual Qt 6 Wayland client entry point.
#include <QApplication>
#include <QAction>
#include <QMenu>
#include <QMouseEvent>
#include <QPainter>
#include <QTimer>
#include <QWidget>
#include <cstdio>
class Fixture final:public QWidget{
    void paintEvent(QPaintEvent*) override {QPainter p(this);p.fillRect(rect(),QColor(35,86,139));p.setPen(Qt::white);p.drawText(12,24,QStringLiteral("Veyra QA · Qt 6"));}
    void mousePressEvent(QMouseEvent *ev) override {
        if(ev->button()!=Qt::RightButton)return;
        auto *m=new QMenu(this);m->setStyleSheet("QMenu{background:#f0bd31;color:#151515;padding:4px;border:0}QMenu::item{padding:7px 15px;background:#f0bd31}QMenu::item:selected{background:#f0bd31;color:#151515}");
        auto *first=m->addAction(QStringLiteral("Выбрать"));m->addAction(QStringLiteral("Отмена"));
        QObject::connect(first,&QAction::triggered,[]{std::puts("action-selected");std::fflush(stdout);});
        QObject::connect(m,&QMenu::aboutToHide,m,[m]{std::puts("menu-hidden");std::fflush(stdout);m->deleteLater();});
        m->popup(ev->globalPosition().toPoint());std::puts("menu-open");std::fflush(stdout);
    }
};
int main(int argc,char **argv){
    if(qEnvironmentVariable("VEYRA_TEST_XVFB")!="1"||!qEnvironmentVariable("WAYLAND_DISPLAY").startsWith("/tmp/veyra-dock-catalog.")||qEnvironmentVariableIsSet("DISPLAY"))return 2;
    QApplication app(argc,argv);app.setApplicationName("Veyra-QA-QMenu");Fixture f;f.resize(240,150);f.show();return app.exec();
}
