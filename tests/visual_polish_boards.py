#!/usr/bin/env python3
"""Actual-reference/actual-native polish comparisons. Never enlarge Veyra.
Only crop, pad, label and stitch; Retina-source reduction labeled explicitly.
"""
import argparse
from pathlib import Path
import subprocess
import tempfile

FONT='/usr/share/fonts/noto/NotoSans-Regular.ttf'
V41=Path('/tmp/veyra-settings-v41.HQhKws')
SLIDERS=Path('/tmp/veyra-sliders-macos27.2c3VmP')
CCV41=Path('/tmp/veyra-v41-cc.Ms3uwh')
BEFORE=Path('/tmp/veyra-live-sliders-final.p1XPft')

def run(*args):
    subprocess.run(['ffmpeg','-nostdin','-hide_banner','-loglevel','error','-y',*map(str,args)],check=True,timeout=30)

def size(p):
    return tuple(map(int,subprocess.check_output(['ffprobe','-v','error','-select_streams','v:0','-show_entries','stream=width,height','-of','csv=s=x:p=0',str(p)],text=True,timeout=10).strip().split('x')))

def board(items,out,w,h,columns=2,heading=44):
    assert len(items)%columns==0
    with tempfile.TemporaryDirectory(prefix='veyra-polish-board.') as work:
        d=Path(work);cells=[]
        for i,(p,title,subtitle,crop) in enumerate(items):
            p=Path(p);pw,ph=size(p);filt=''
            if crop:
                x,y,ww,hh=crop;assert x>=0 and y>=0 and x+ww<=pw and y+hh<=ph,(p,(pw,ph),crop)
                pw,ph=ww,hh;filt=f'crop={pw}:{ph}:{x}:{y},'
            assert pw<=w and ph<=h,(p,pw,ph,w,h)
            a=d/f'a{i}.txt';a.write_text(title);b=d/f'b{i}.txt';b.write_text(subtitle)
            path=d/f'panel{i}.png';fs=15 if w<1000 else 24;ss=11 if w<1000 else 18
            filt+=f'pad={w}:{h+heading}:(ow-iw)/2:{heading}:color=0x20252d,drawtext=expansion=none:fontfile={FONT}:textfile={a}:fontcolor=white:fontsize={fs}:x=10:y=4,drawtext=expansion=none:fontfile={FONT}:textfile={b}:fontcolor=0xc3cad2:fontsize={ss}:x=10:y={heading//2+3}'
            run('-i',p,'-vf',filt,'-frames:v',1,'-threads',1,path);cells.append(path)
        rows=[]
        for i in range(0,len(cells),columns):
            r=d/f'row{i}.png';run(*sum([['-i',x] for x in cells[i:i+columns]],[]),'-filter_complex',f'hstack=inputs={columns}','-frames:v',1,'-threads',1,r);rows.append(r)
        if len(rows)==1:
            out.write_bytes(rows[0].read_bytes())
        else:
            run(*sum([['-i',r] for r in rows],[]),'-filter_complex',f'vstack=inputs={len(rows)}','-frames:v',1,'-threads',1,out)
    print(out,flush=True)


def main(q):
    labels={'wifi':'Wi-Fi','bluetooth':'Bluetooth','general':'Основные','appearance':'Оформление','sound':'Звук','display':'Дисплей'}
    for page,label in labels.items():
        items=[]
        for theme,word in [('light','светлая'),('dark','тёмная')]:
            src=V41/f'desktop-{theme}-{page}.png';native=q/theme/'normal'/(page+'.png')
            if page in ('wifi','bluetooth'):
                authorized=q/theme/'network'/(page+'-authorized.png')
                if authorized.is_file():native=authorized
            assert size(src)==size(native)==(764,590),(src,native,size(native))
            items.extend([(src,f'V41 · {word} · {label}','Утверждённый HTML · реальные 764×590 при 1×',None),
                          (native,f'Veyra · {word} · {label}','Нативный Rust · 764×590 при 1× · тестовые данные',None)])
        board(items,q/f'Veyra_V41_{page}_1x.png',764,590)
    # Battery and Notifications have no approved V41 screens; use explicit
    # actual released/RC source provenance and show only actual same-scale crop.
    for page in ('battery','notifications'):
        items=[]
        for theme,word in [('light','светлая'),('dark','тёмная')]:
            if page=='battery' and theme=='dark':
                src=V41/'battery27_2-dark-logical.png';title='macOS 27.2 · тёмная · релиз';crop=(419,35,742,590)
            else:
                src=V41/f'512rc-{page}-logical.png';title='macOS 27 · light RC 09.09';crop=(56,38,740,590)
            native=q/theme/'normal'/(page+'.png')
            if page=='battery' and (q/theme/'network/battery-history.png').is_file():native=q/theme/'network/battery-history.png'
            items.extend([(src,title,'Оригинальный снимок · Retina → предполагаемый 1×',crop),
                          (native,f'Veyra · {word} · {page}','Нативный кадр 1× · fixture; данные отличаются',None)])
        board(items,q/f'Veyra_macOS27_{page}_1x.png',764,590)
    # Current released reference for main CC (actual original frame) and
    # approved older V41 both themes. Width/height differ by user-approved revision.
    for theme,word in [('light','светлая'),('dark','тёмная')]:
        ccstage=q/theme/('material' if (q/theme/'material/cc-all-tiles.png').is_file() else 'normal');native=ccstage/'cc-all-tiles.png';v41=CCV41/f'cc-v41-1000-{theme}.png'
        actual=SLIDERS/'macmost-cc-01m06-logical.png'
        items=[(v41,f'V41 · {word}','Утверждённый референс · 302×415, 1×',(687,33,302,415)),
               (native,f'Veyra · {word}','Нативная ревизия · 293×443, 1×',(693,33,293,443)),
               (actual,'macOS 27 · light · 07.10.2026','Оригинальный MacMost кадр · 293×443 · 1×',(973,70,293,443)),
               (ccstage/'cc-over-window.png',f'Veyra · {word} · окно под CC','Реальное окно под панелью · одинаковый масштаб',(693,33,293,443))]
        board(items,q/f'Veyra_V41_macOS27_CC_{theme}_1x.png',400,448)
    # Prove ordinary right-side percentage/status is gone and active visuals
    # from actual before/pending/confirmed/settled are not fabricated.
    for theme,word in [('light','светлая'),('dark','тёмная')]:
        reference=BEFORE/theme/'focused/cc-display-50.png';n=q/theme/('material' if (q/theme/'material/cc-display-idle.png').is_file() else 'normal')
        items=[(reference,f'Было · {word}','Предыдущая native сборка · проценты видимы',(687,309,302,139)),
               (n/'cc-display-idle.png',f'Стало · {word}','Новая native сборка · без процента',(693,337,293,139)),
               (n/'cc-display-held-pending.png','Жест · ожидает worker','Настоящий кадр до подтверждения; положение меняется',(693,337,293,139)),
               (n/'cc-display-held-confirmed.png','Жест · подтверждено','Настоящий кадр, кнопка мыши ещё удерживается',(693,337,293,139))]
        board(items,q/f'Veyra_CC_drag_no_labels_{theme}_1x.png',400,145)
    # Individual actual native SVG crops: 1× plus real 2× if the owned
    # Wayland surface achieved physical 2×. No upscaling to compare.
    for theme,word in [('light','светлая'),('dark','тёмная')]:
        stage=q/theme/'normal';hi=q/theme/'hidpi'
        icons=[p for p in stage.glob('sidebar-*.png')]+[p for p in stage.glob('cc-icon-*.png')]+[p for p in stage.glob('topbar-*.png')]
        for prefix in ['sidebar','cc-icon','topbar']:
            group=sorted(p for p in icons if p.name.startswith(prefix));items=[]
            for p in group:
                items.append((p,f'{p.stem.removeprefix(prefix+"-")} · 1×','Нативный вектор',None))
                real=hi/p.name
                if real.is_file():items.append((real,f'{p.stem.removeprefix(prefix+"-")} · 2×','Реальный буфер',None))
            if items:board(items,q/f'Veyra_native_{prefix}_{theme}_scales.png',140,60,columns=1 if len(items)%2 else 2)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('out',type=Path);a=p.parse_args();main(a.out)
