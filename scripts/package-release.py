#!/usr/bin/env python3
"""Create a deterministic, versioned preview bundle; no host installation."""
import argparse,gzip,hashlib,json,os,re,tarfile
from pathlib import Path

TAG=re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-preview\.(0|[1-9]\d*))?$")
COMMIT=re.compile(r"^[0-9a-f]{40}$")
BINS=("veyra-compositor","veyra-installer","veyra-files","veyra-settings","veyra-monitor","veyra-notes")
ROOT=Path(__file__).resolve().parents[1]

def sha(path):
    h=hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda:f.read(1024*1024),b""):h.update(block)
    return h.hexdigest()

def pack(tag,commit,bins,out):
    if not TAG.fullmatch(tag) or not COMMIT.fullmatch(commit):raise ValueError("invalid release version/commit")
    out.mkdir(parents=True,exist_ok=True)
    name=f"veyra-{tag}-linux-x86_64.tar.gz"
    target=out/name
    files={f"bin/{n}":(bins/n,0o755) for n in BINS}
    files.update({
        "veyra-run":(ROOT/"scripts/veyra-run",0o755),
        "veyra-update.py":(ROOT/"scripts/veyra-update.py",0o755),
        "README.md":(ROOT/"README.md",0o644),
        "UPDATE.md":(ROOT/"docs/github-updates.md",0o644),
        "licenses/Inter-LICENSE.txt":(ROOT/"crates/veyra-ui/assets/inter/LICENSE.txt",0o644),
        "licenses/Colloid-LICENSE":(ROOT/"crates/veyra-ui/assets/monitor-colloid/LICENSE",0o644),
        "licenses/Colloid-source.svg":(ROOT/"crates/veyra-ui/assets/monitor-colloid/utilities-system-monitor.svg",0o644),
        "licenses/Colloid-NOTICE.md":(ROOT/"crates/veyra-ui/assets/monitor-colloid/README.md",0o644),
    })
    for p,mode in files.values():
        if not p.is_file() or p.is_symlink() or not p.stat().st_size:raise ValueError(f"missing or irregular package input: {p.name}")
    import io
    temp=out/(name+".tmp")
    if target.exists() or temp.exists():raise FileExistsError("package already exists")
    with temp.open("xb") as raw,gzip.GzipFile(fileobj=raw,filename="",mode="wb",mtime=0,compresslevel=6) as gz,tarfile.open(fileobj=gz,mode="w|",format=tarfile.USTAR_FORMAT) as tar:
        for entry,(path,mode) in sorted(files.items()):
            ti=tarfile.TarInfo(entry);ti.size=path.stat().st_size;ti.mode=mode;ti.uid=ti.gid=ti.mtime=0
            with path.open("rb") as src:tar.addfile(ti,src)
        for entry,data in [("VERSION",(tag+"\n").encode()),("COMMIT",(commit+"\n").encode())]:
            ti=tarfile.TarInfo(entry);ti.size=len(data);ti.mode=0o644;ti.uid=ti.gid=ti.mtime=0;tar.addfile(ti,io.BytesIO(data))
    os.replace(temp,target)
    manifest={"schema":1,"repository":"ragezorr/VeyraOS","kind":"nested-desktop-preview","version":tag,"commit":commit,"architecture":"x86_64","asset":name,"sha256":sha(target),"size":target.stat().st_size}
    (out/"manifest.json").write_text(json.dumps(manifest,sort_keys=True,indent=2)+"\n")
    (out/"SHA256SUMS").write_text(f"{manifest['sha256']}  {name}\n{sha(out/'manifest.json')}  manifest.json\n")
    print(f"{name}: {manifest['size']} bytes, SHA256 {manifest['sha256']}")

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--tag",required=True);p.add_argument("--commit",required=True);p.add_argument("--bin-dir",type=Path,default=ROOT/"target/release");p.add_argument("--out",type=Path,required=True);a=p.parse_args();pack(a.tag,a.commit,a.bin_dir,a.out)
