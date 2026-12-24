#!/usr/bin/env python3
"""Compose actual synthetic QA captures; never image-edit product visuals."""
import argparse,base64,html,json,subprocess
from pathlib import Path
from file_menu_smoke import ROOT

def crop(path,rect=None):
    args=['ffmpeg','-nostdin','-v','error','-i',str(path)]
    if rect:
        x,y,w,h=rect;args+=['-vf',f'crop={w}:{h}:{x}:{y}']
    args+=['-frames:v','1','-threads','1','-f','image2pipe','-vcodec','png','-']
    return base64.b64encode(subprocess.check_output(args,timeout=10)).decode()

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--before',type=Path,required=True);p.add_argument('--after',type=Path,required=True)
    p.add_argument('--before-lock',type=Path,required=True);p.add_argument('--after-lock',type=Path,required=True)
    p.add_argument('--auth-masked',type=Path,required=True);p.add_argument('--out',type=Path,required=True)
    a=p.parse_args()
    width,height=1180,1105
    rows=[f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><rect width="100%" height="100%" fill="#12151c"/>']
    def label(x,y,t,size=20,color='#f5f7fa',weight='normal'):
        rows.append(f'<text x="{x}" y="{y}" font-family="DejaVu Sans" font-size="{size}" font-weight="{weight}" fill="{color}">{html.escape(t)}</text>')
    def pic(path,x,y,w,h,rect=None):
        b=crop(path,rect);rows.append(f'<image x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/png;base64,{b}"/>')
    def bounds(d):
        b=json.loads((d/'result.json').read_text())['buttons']['Cancel']['logicalRect']
        x,y,w,h=b
        # Veyra plate includes 16 logical margins, 190pt above button.
        return x-16,y-190,272,234
    label(30,42,'Veyra • системный диалог и блокировка',28,weight='bold')
    label(30,76,'Фактические кадры из изолированных тестов, без дорисовки интерфейса',17,'#aeb8c6')
    xs=[30,420,810];y=123
    for x,t in zip(xs,['macOS 27: референс','Veyra: до','Veyra: после']):label(x,110,t,19,weight='bold')
    ref=ROOT/'target/session-power-20261223/reference/Finder-Empty-Trash-crop.png'
    pic(ref,xs[0]+12.5,y,325,292.5,(240,0,520,468))
    pic(a.before/'cancel-focused.png',xs[1]+5,y,340,292.5,bounds(a.before))
    pic(a.after/'cancel-focused.png',xs[2]+5,y,340,292.5,bounds(a.after))
    label(30,467,'Фокус: до — наружный контур, после — внутри общей высоты 28 pt',19,weight='bold')
    y=480
    for x,d in [(30,a.before),(610,a.after)]:
        bx,by,bw,bh=bounds(d)
        for j,n in enumerate(('cancel-focused','confirm-focused')):
            label(x+j*275,y+24,('Отмена','Подтвердить')[j],15,'#aeb8c6')
            pic(d/(n+'.png'),x+j*275,y+35,270,34,(bx,by+187,bw,34))
    label(30,612,'Экран блокировки и вход: прежний / новый / проверка Veyra-пароля',19,weight='bold')
    for x,t,path in zip(xs,['До','После','Вход (данные скрыты)'],[a.before_lock,a.after_lock,a.auth_masked]):
        label(x,651,t,17,'#aeb8c6')
        pic(path,x,663,350,235)
    label(30,946,'Референс — штатное окно Finder, а не точная копия power dialog Apple.',17,'#aeb8c6')
    label(30,975,'Пароль синтетический, видны только маски. Авторизация только внутри Veyra.',17,'#aeb8c6')
    label(30,1004,'Выключение и перезапуск тестировались только для вложенного процесса.',17,'#aeb8c6')
    rows.append('</svg>')
    subprocess.run(['rsvg-convert','-o',str(a.out)],input=''.join(rows).encode(),check=True,timeout=30)
    print(a.out)
if __name__=='__main__':main()
