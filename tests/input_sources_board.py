#!/usr/bin/env python3
"""Actual macOS reference + frozen baseline + candidate native screenshots."""
import argparse,html,re,subprocess
from pathlib import Path
from file_menu_smoke import ROOT
from session_final_board import crop

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--before',type=Path,required=True)
    p.add_argument('--settings',type=Path,required=True)
    p.add_argument('--core',type=Path,required=True)
    p.add_argument('--out',type=Path,required=True)
    a=p.parse_args();width,height=1480,1050
    svg=[f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}"><rect width="100%" height="100%" fill="#161a22"/>']
    def label(x,y,text,size=20,color='#f5f7fa',weight='normal'):
        svg.append(f'<text x="{x}" y="{y}" font-family="DejaVu Sans" font-size="{size}" font-weight="{weight}" fill="{color}">{html.escape(text)}</text>')
    def pic(path,x,y,w,h,rect=None):
        svg.append(f'<image x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/png;base64,{crop(path,rect)}"/>')
    label(26,43,'Veyra • Клавиатура и источники ввода',30,weight='bold')
    label(26,77,'Фактические кадры из изоляции Xvfb, без дорисовки интерфейса',18,'#aeb8c6')
    cols=[26,510,994]
    for x,t in zip(cols,['macOS 27 • референс','Veyra • до','Veyra • после']):label(x,114,t,22,weight='bold')
    ref=ROOT/'target/input-sources-20261223/reference/Settings-Keyboard.png'
    # Both source native window crops displayed at 0.59x nominal logical scale.
    pic(ref,cols[0],130,436.6,407.1,(112,76,1480,1380))
    pic(a.before/'before-settings.png',cols[1],130,450.76,348.1,(30,34,764,590))
    pic(a.settings/'settings-keyboard.png',cols[2],130,450.76,348.1,(30,34,764,590))
    label(cols[0],565,'Образец расположения Input Sources → Edit',16,'#aeb8c6')
    label(cols[1],510,'Раньше вкладки и индикатора не было',16,'#aeb8c6')
    label(cols[2],510,'Нативная вкладка, только реальные настройки',16,'#aeb8c6')
    label(26,610,'Редактор источников',21,weight='bold')
    pic(a.settings/'settings-input-sources.png',26,625,570,382,(30,34,764,590))
    label(628,610,'Выбор в строке меню',21,weight='bold')
    log=(a.core/'native.log').read_text()
    # Actual opened rows locate the popup; crop the same area for two
    # selected languages without compositing or modifying their pixels.
    rows=re.findall(r'desktop input source row action=([^ ]+) center=(-?\d+),(-?\d+) bounds=(-?\d+),(-?\d+),(\d+)x(\d+)',log)
    assert rows
    bounds=[tuple(map(int,row[3:])) for row in rows]
    x=max(0,min(r[0] for r in bounds)-12);x1=min(1000,max(r[0]+r[2] for r in bounds)+12)
    y1=min(670,max(r[1]+r[3] for r in bounds)+14)
    for i,name in enumerate(('menu-us','menu-ua')):
        label(628+410*i,648,('Английский','Украинский')[i],16,'#aeb8c6')
        pic(a.core/(name+'.png'),628+410*i,661,392,180,(x,0,x1-x,y1))
    label(628,875,'Одна физическая клавиша S:',20,weight='bold')
    label(628,918,'US  s · U+0073     RU  ы · U+044B     UA  і · U+0456',21)
    label(628,956,'Декодировано реальным Wayland-клиентом, не подписью интерфейса.',15,'#aeb8c6')
    label(628,985,'Раскладки и управление действуют только внутри Veyra.',15,'#aeb8c6')
    label(26,1034,'Источник референса: 512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/',14,'#aeb8c6')
    svg.append('</svg>')
    subprocess.run(['rsvg-convert','-o',str(a.out)],input=''.join(svg).encode(),check=True,timeout=30)
    print(a.out)
if __name__=='__main__':main()
