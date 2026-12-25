#!/usr/bin/env python3
"""Derive Veyra UEFI entries from the installed Archiso releng template.
No devices are touched; only a fresh profile's efiboot files are written.
"""
from pathlib import Path
import argparse

MODES = (
    ('01-veyra.conf', 'VeyraOS Live - try or install', ('plymouth.enable=0','disablehooks=plymouth')),
    ('02-veyra-check.conf', 'VeyraOS Live - verify USB and start', ('checksum=y','plymouth.enable=0','disablehooks=plymouth')),
    ('03-veyra-diagnostics.conf', 'VeyraOS - hardware diagnostics (text mode)', ('veyra.diagnostics=1','nomodeset','systemd.show_status=1','plymouth.enable=0','disablehooks=plymouth')),
    ('04-veyra-splash.conf','VeyraOS Live - graphical boot logo (preview)',('quiet','splash')),
)
CONTROLLED={'copytoram','copytoram_size','cow_spacesize','cow_label','cow_device','cow_persistent','checksum','veyra.diagnostics','nomodeset','console','systemd.show_status','quiet','splash','plymouth.enable','disablehooks'}

def entries(template):
    lines=template.splitlines()
    if sum(line.startswith('options ') for line in lines)!=1 or sum(line.startswith('linux ') for line in lines)!=1 or not any(line.startswith('initrd ') for line in lines):
        raise ValueError('Unexpected Archiso UEFI releng template')
    for name,title,extra in MODES:
        result=[]
        for line in lines:
            if line.startswith('title '):result.append('title '+title)
            elif line.startswith('sort-key '):result.append('sort-key '+name[:2])
            elif line.startswith('options '):
                base=[token for token in line.split()[1:] if token.split('=',1)[0] not in CONTROLLED]
                if not any(t.startswith('archisobasedir=') for t in base):raise ValueError('Missing Archiso basedir')
                if not any(t.startswith(('archisosearchuuid=','archisolabel=')) for t in base):raise ValueError('Missing Archiso source identity')
                # copytoram=auto can unmount bootmnt; our worker intentionally
                # refuses that for data safety. tmpfs cap is not preallocated.
                result.append('options '+' '.join(base+['copytoram=n','cow_spacesize=2G','console=tty1','console=ttyS0,115200n8']+list(extra)))
            else:result.append(line)
        yield name,'\n'.join(result)+'\n'

def prepare(template_path,loader):
    loader.mkdir(parents=True,exist_ok=True)
    path=loader/'entries';path.mkdir(exist_ok=True)
    if any(path.iterdir()):raise ValueError('Refusing to replace existing boot entries')
    for name,content in entries(template_path.read_text()):(path/name).write_text(content)
    (loader/'loader.conf').write_text('default 01-veyra.conf\ntimeout 8\neditor no\n')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('template',type=Path);p.add_argument('loader',type=Path);a=p.parse_args();prepare(a.template,a.loader)
