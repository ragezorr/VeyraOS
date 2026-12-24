#!/usr/bin/env python3
"""Actual macOS reference / Veyra before / after icon evidence boards.

No UI launch or product rendering, no screenshot painting. Inputs are
existing private-session native PNGs and previously sourced audit crops.
Nearest-neighbor enlargement is explicitly labeled. Compare identical
matched bottom strips for untouched Dock; report mismatch, never infer.
"""
import argparse,base64,html,json,re,subprocess,struct
from pathlib import Path
import numpy as np
from file_menu_smoke import ROOT

AUDIT=ROOT/'target/icon-audit-20261223'
OLD_ANCHOR=ROOT/'target/topbar-pill-20261223'
OLD_SETTINGS=ROOT/'target/input-visual-polish-20261223/dock-light1'
PAGES=('wifi','bluetooth','general','appearance','display','sound','battery','notifications','dock','keyboard')
PAGE_LABELS=('Wi-Fi','Bluetooth','Основные','Оформление','Дисплей','Звук','Аккумулятор','Уведомления','Рабочий стол и Dock','Клавиатура')
ROW=re.compile(r'settings row page=([\w-]+) rect=(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?) (\d+(?:\.\d+)?)x(\d+(?:\.\d+)?)')

def dims(path):
    with path.open('rb') as f:hdr=f.read(24)
    assert hdr[:8]==b'\x89PNG\r\n\x1a\n',path
    return struct.unpack('>II',hdr[16:24])

def raster(path,rect=None,zoom=1):
    w,h=dims(path);args=['ffmpeg','-nostdin','-v','error','-i',str(path)]
    filters=[]
    if rect:
        x,y,cw,ch=map(int,rect)
        assert x>=0 and y>=0 and x+cw<=w and y+ch<=h,(path,rect,(w,h))
        filters.append(f'crop={cw}:{ch}:{x}:{y}');w,h=cw,ch
    if zoom!=1:
        w,h=round(w*zoom),round(h*zoom)
        filters.append(f'scale={w}:{h}:flags=neighbor')
    if filters:args+=['-vf',','.join(filters)]
    args+=['-frames:v','1','-threads','1','-f','image2pipe','-vcodec','png','-']
    return base64.b64encode(subprocess.check_output(args,timeout=15)).decode(),w,h

def raw(path,rect):
    w,h=dims(path);x,y,cw,ch=rect
    assert 0<=x and 0<=y and x+cw<=w and y+ch<=h
    return np.frombuffer(subprocess.check_output(['ffmpeg','-nostdin','-v','error','-i',str(path),'-vf',
        f'crop={cw}:{ch}:{x}:{y}','-frames:v','1','-threads','1','-f','rawvideo','-pix_fmt','rgb24','-'],timeout=12),np.uint8).reshape(ch,cw,3)

class Board:
    def __init__(self,w,h,title,subtitle):
        self.buf=[f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect width="100%" height="100%" fill="#191d25"/>']
        self.label(24,39,title,28,weight='bold');self.label(24,71,subtitle,16,'#b8c2d0')
    def label(self,x,y,t,size=18,color='#f3f5f9',weight='normal'):
        self.buf.append(f'<text x="{x}" y="{y}" font-family="DejaVu Sans" font-size="{size}" font-weight="{weight}" fill="{color}">{html.escape(t)}</text>')
    def pic(self,path,x,y,w=None,h=None,rect=None,zoom=1):
        data,cw,ch=raster(path,rect,zoom)
        w=cw if w is None else w;h=ch if h is None else h
        self.buf.append(f'<image x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/png;base64,{data}"/>')
    def save(self,path):
        self.buf.append('</svg>')
        subprocess.run(['rsvg-convert','-o',str(path)],input=''.join(self.buf).encode(),check=True,timeout=45)

def anchor(folder,tag):
    p=folder/'result.json';data=json.loads(p.read_text())
    expected=(1 if tag=='light1' else 2);assert data['scale']==expected
    src=folder/'topbar-idle.png';W,H=dims(src)
    assert [W,H]==[data['logicalSize'][0]*expected,data['logicalSize'][1]*expected]
    return src,data

def rect_icon(data,kind,scale):
    cx,cy=data['results'][kind]['anchor']
    # 32x25 logical crop; audit Mac reference is 64x50 native physical
    # enlarged 4x. Each column aligns the actual measured anchor.
    half=13 if kind in ('wifi','control') else 16
    return round((cx-half)*scale),0,2*half*scale,25*scale

def topbar(out):
    b=Board(1040,1000,'Строка меню • форма пиктограмм',
            'Реальный macOS 27 и Veyra: исходники 2×, увеличение пикселей без сглаживания 4×.')
    old,d0=anchor(OLD_ANCHOR/'after-dark2','dark2');new,d1=anchor(out/'anchor-dark2','dark2')
    xs=[220,485,750];names=['Батарея (зарядка)','Wi-Fi','Пункт управления']
    for x,n in zip(xs,names):b.label(x,105,n,16,weight='bold')
    for y,label in [(125,'macOS 27'),(345,'Veyra: до 2×'),(565,'Veyra: после 2×')]:b.label(24,y+35,label,18,weight='bold')
    for x,n,kind in zip(xs,['battery','wifi','cc'],['battery','wifi','control']):
        b.pic(AUDIT/f'mac-{n}.png',x,125)
        offset=24 if kind in ('wifi','control') else 0
        b.pic(old,x+offset,345,rect=rect_icon(d0,kind,2),zoom=4)
        b.pic(new,x+offset,565,rect=rect_icon(d1,kind,2),zoom=4)
    b.label(24,805,'Светлая тема • фактический 1× (увеличение 2× для просмотра)',18,weight='bold')
    for i,(p,d) in enumerate((anchor(OLD_ANCHOR/'after-light1','light1'),anchor(out/'anchor-light1','light1'))):
        left=d['results']['input source']['anchor'][0]-18;right=d['results']['control']['anchor'][0]+18
        b.label(24,850+57*i,('До 1×','После 1×')[i],16,'#b8c2d0')
        b.pic(p,160,825+57*i,rect=(left,0,right-left,25),zoom=2)
    b.label(24,976,'Референс: 512 Pixels Aqua Screenshot Library • macOS 27 Golden Gate.',15,'#b8c2d0')
    b.save(out/'topbar-before-after.png')

def settings_rows(folder):
    logs=[folder/'dock-prefs.log',folder/'settings.log',folder/'native.log']
    for log in logs:
        if not log.is_file():continue
        found={}
        for name,x,y,w,h in ROW.findall(log.read_text(errors='replace')):
            if name in PAGES and name not in found:
                found[name]=tuple(map(lambda z:round(float(z)),(x,y,w,h)))
        if all(k in found for k in PAGES):return found
    raise AssertionError(f'no complete actual Settings sidebar geometry in {folder}')

def settings_crop(rows,page,scale):
    x,y,w,h=rows[page]
    # Actual native icon center: sidebar row starts x9, tile x15..34.
    center_x=x+15;center_y=y+h/2
    return round((center_x-12)*scale),round((center_y-12)*scale),24*scale,24*scale

def settings(out):
    old=OLD_SETTINGS/'dock-prefs-default.png';newfolder=out/'settings-light1';new=newfolder/'dock-prefs-default.png'
    oldrows=settings_rows(OLD_SETTINGS);newrows=settings_rows(newfolder)
    assert dims(old)==dims(new)==(764,590)
    darkfolder=out/'settings-dark1';dark=darkfolder/'dock-prefs-default.png'
    use_dark=dark.exists()
    darkrows=settings_rows(darkfolder) if use_dark else None
    hd=out/'settings-dark2'/'appearance-2x.png';use_hd=hd.exists()
    hdrows=settings_rows(hd.parent) if use_hd else None
    width=1110 if use_hd and use_dark else 965 if use_hd or use_dark else 820
    b=Board(width,1275,'Настройки • иконки категорий',
            'Реальные вырезки: референс macOS 27; Veyra 1×/2×, одинаковый логический масштаб (увеличение ×4).')
    xs=[280,425,570];headers=['macOS 27','До • 1×','После • 1×']
    if use_dark:xs.append(715);headers.append('Тёмная 1×')
    if use_hd:xs.append(860 if use_dark else 715);headers.append('Тёмная 2×')
    for x,n in zip(xs,headers):b.label(x,110,n,16,weight='bold')
    for i,(p,n) in enumerate(zip(PAGES,PAGE_LABELS)):
        y=126+i*106;b.label(24,y+56,n,17)
        b.pic(AUDIT/'settings.png',xs[0],y,rect=(165,30+i*110,96,96))
        b.pic(old,xs[1],y,rect=settings_crop(oldrows,p,1),zoom=4)
        b.pic(new,xs[2],y,rect=settings_crop(newrows,p,1),zoom=4)
        col=3
        if use_dark:
            assert dims(dark)==(764,590)
            b.pic(dark,xs[col],y,rect=settings_crop(darkrows,p,1),zoom=4);col+=1
        if use_hd:
            assert dims(hd)==(1528,1180)
            b.pic(hd,xs[col],y,rect=settings_crop(hdrows,p,2),zoom=2)
    b.label(24,1215,'«Рабочий стол и Dock» — иконка категории настроек; не изображение Dock.',16,'#b8c2d0')
    b.label(24,1245,'Референсы: 512 Pixels Golden Gate. Разная выбранная строка — сравниваем только пиктограмму.',13,'#b8c2d0')
    b.save(out/'settings-icons-before-after.png')

def control(out):
    b=Board(1160,1190,'Пункт управления • пиктограммы',
            'Слева реальный macOS 27 (MacMost, октябрь); Veyra справа — фактические кадры 2× одного теста.')
    xs=[24,405,786]
    for x,n in zip(xs,['macOS 27 • светлая','Veyra до • тёмная 2×','Veyra после • тёмная 2×']):b.label(x,113,n,17,weight='bold')
    b.pic(AUDIT/'control-center.png',xs[0],133,350,528,rect=(25,130,350,528))
    for x,folder in [(xs[1],AUDIT/'cc-fixture-dark2'),(xs[2],out/'cc-dark2')]:
        src=folder/'control-fixture.png';assert dims(src)==(2000,1480),(src,dims(src))
        b.pic(src,x,133,350,525,rect=(1360,40,640,960))
    b.label(24,698,'Светлая тема • реальные 1× кадры; те же тестовые состояния Veyra',18,weight='bold')
    for x,folder,n in [(24,AUDIT/'cc-fixture-light1','До • 1×'),(350,out/'cc-light1','После • 1×')]:
        b.label(x,729,n,16,'#b8c2d0')
        src=folder/'control-fixture.png';assert dims(src)==(1000,740),(src,dims(src))
        b.pic(src,x,742,260,378,rect=(682,25,318,462))
    b.label(658,767,'В исходном видео и тесте',17)
    b.label(658,799,'разные фон, тема и состояния.',17)
    b.label(658,841,'Сравниваются силуэты иконок,',17)
    b.label(658,873,'не точное совпадение стекла.',17)
    b.label(24,1160,'Источник: MacMost — How To Tame Liquid Glass On Your Mac In macOS Golden Gate (07.10.2026, 1:06).',14,'#b8c2d0')
    b.save(out/'control-center-icons-before-after.png')

def dock(out):
    result={'scope':'exact RGB comparison of matched settled bottom 65 logical pixels; not an all-state Dock guarantee','profiles':{}}
    for tag in ('light1','dark2'):
        p0,d0=anchor(OLD_ANCHOR/('after-'+tag),tag);p1,d1=anchor(out/('anchor-'+tag),tag)
        assert d0['logicalSize']==d1['logicalSize'] and d0['theme']==d1['theme'] and d0['scale']==d1['scale'],tag
        W,H=dims(p0);assert dims(p1)==(W,H)
        scale=d0['scale'];rect=(0,H-65*scale,W,65*scale)
        a,b=raw(p0,rect),raw(p1,rect);diff=np.abs(a.astype(np.int16)-b.astype(np.int16));changed=diff.max(axis=2)>0
        yy,xx=np.where(changed)
        result['profiles'][tag]={'before':str(p0.relative_to(ROOT)),'after':str(p1.relative_to(ROOT)),
            'physicalRect':rect,'totalPixels':int(changed.size),'changedPixels':int(changed.sum()),
            'maxRGBDelta':int(diff.max()),'meanAbsRGBDelta':round(float(diff.mean()),6),
            'exactEqual':not bool(changed.any()),
            'changedBoundingBoxPhysical':None if not len(xx) else [int(xx.min()),int(yy.min()+rect[1]),int(xx.max()+1),int(yy.max()+1+rect[1])]}
    (out/'dock-pixel-comparison.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(result,ensure_ascii=False,indent=2))

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--root',type=Path,default=ROOT/'target/icon-polish-20261223')
    p.add_argument('--only',choices=('all','topbar','settings','control','dock'),default='all')
    a=p.parse_args();out=a.root.resolve();assert out.is_dir()
    for name,fn in [('topbar',topbar),('settings',settings),('control',control),('dock',dock)]:
        if a.only in ('all',name):
            fn(out);print(f'Wrote {name} evidence',flush=True)
if __name__=='__main__':main()
