#!/usr/bin/env python3
"""Check, install, or roll back attested Veyra preview releases, without sudo."""
import argparse,fcntl,hashlib,json,os,platform,re,stat,subprocess,sys,tarfile,tempfile,urllib.parse,urllib.request
from pathlib import Path,PurePosixPath

REPO="ragezorr/VeyraOS"
WORKFLOW=REPO+"/.github/workflows/release.yml"
API="https://api.github.com/repos/"+REPO+"/releases"
TAG=re.compile(r"^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-preview\.(0|[1-9]\d*))?$")
COMMIT=re.compile(r"^[0-9a-f]{40}$")
SHA=re.compile(r"^[0-9a-f]{64}$")
MAX_PACKAGE=512*1024*1024
MAX_EXPANDED=1024*1024*1024
BINS={f"bin/{n}" for n in ("veyra-compositor","veyra-installer","veyra-files","veyra-settings","veyra-monitor","veyra-notes")}
EXEC=BINS|{"veyra-run","veyra-update.py"}
FILES=EXEC|{"VERSION","COMMIT","README.md","UPDATE.md","licenses/Inter-LICENSE.txt","licenses/Colloid-LICENSE","licenses/Colloid-source.svg","licenses/Colloid-NOTICE.md"}

def version(tag):
    m=TAG.fullmatch(tag or "")
    if not m:raise ValueError("invalid release tag")
    major,minor,patch,preview=m.groups()
    return (int(major),int(minor),int(patch),preview is None,int(preview or 0))

def latest(releases,channel):
    valid=[]
    for r in releases:
        tag=r.get("tag_name","")
        if r.get("draft") or not TAG.fullmatch(tag):continue
        if channel=="stable" and (r.get("prerelease") or "-preview." in tag):continue
        # A release's tag and GitHub prerelease flag must agree.
        if bool(r.get("prerelease"))!=("-preview." in tag):continue
        names={a.get("name") for a in r.get("assets",[])}
        if {"manifest.json",f"veyra-{tag}-linux-x86_64.tar.gz"}<=names:valid.append(tag)
    return max(valid,key=version) if valid else None

def request(url):
    p=urllib.parse.urlparse(url)
    if p.scheme!="https" or p.hostname not in ("api.github.com","github.com"):raise ValueError("invalid GitHub URL")
    return urllib.request.Request(url,headers={"User-Agent":"VeyraOS-preview-updater","Accept":"application/vnd.github+json"})

def read_api():
    result=[]
    for page in range(1,11):
        with urllib.request.urlopen(request(f"{API}?per_page=100&page={page}"),timeout=30) as f:
            raw=f.read(8*1024*1024+1)
        if len(raw)>8*1024*1024:raise ValueError("release list too large")
        batch=json.loads(raw)
        if not isinstance(batch,list):raise ValueError("invalid release response")
        result.extend(batch)
        if len(batch)<100:return result
    raise ValueError("too many releases; refusing incomplete version selection")

def root_path():
    xdg=os.environ.get("XDG_DATA_HOME")
    base=Path(xdg) if xdg else Path.home()/".local/share"
    if not base.is_absolute():raise ValueError("XDG_DATA_HOME must be absolute")
    return base/"veyra"/"updates"

def safe_owned_dir(p):
    st=p.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid!=os.geteuid() or st.st_mode&0o022:raise ValueError(f"unsafe directory: {p}")

def current(root,name="current"):
    path=root/name
    if not path.is_symlink():
        if path.exists():raise ValueError(f"unexpected {name} marker")
        return None
    sub=PurePosixPath(os.readlink(path))
    if len(sub.parts)!=2 or sub.parts[0]!="versions" or not TAG.fullmatch(sub.parts[1]):raise ValueError(f"invalid {name} pointer")
    destination=root/str(sub)
    safe_owned_dir(destination)
    if (destination/"VERSION").read_text().strip()!=sub.parts[1]:raise ValueError("version pointer mismatch")
    return sub.parts[1]

def ensure_root(root):
    if os.geteuid()==0:raise ValueError("never run the preview updater as root")
    root.mkdir(parents=True,exist_ok=True,mode=0o700)
    safe_owned_dir(root)
    versions=root/"versions"
    versions.mkdir(exist_ok=True,mode=0o700);safe_owned_dir(versions)
    fd=os.open(root/"lock",os.O_CREAT|os.O_RDWR|os.O_NOFOLLOW,0o600)
    st=os.fstat(fd)
    if not stat.S_ISREG(st.st_mode) or st.st_uid!=os.geteuid() or st.st_mode&0o077:
        os.close(fd);raise ValueError("unsafe update lock")
    fcntl.flock(fd,fcntl.LOCK_EX)
    return fd

def download(tag,name,dest,limit):
    version(tag)
    if name not in ("manifest.json",f"veyra-{tag}-linux-x86_64.tar.gz"):raise ValueError("unexpected asset")
    url=f"https://github.com/{REPO}/releases/download/{tag}/{name}"
    total=0
    with urllib.request.urlopen(request(url),timeout=60) as response,dest.open("xb") as out:
        final=urllib.parse.urlparse(response.geturl())
        if final.scheme!="https" or final.hostname not in ("github.com","release-assets.githubusercontent.com","objects.githubusercontent.com"):raise ValueError("unexpected CDN redirect")
        while block:=response.read(1024*1024):
            total+=len(block)
            if total>limit:raise ValueError("asset exceeds size limit")
            out.write(block)
        out.flush();os.fsync(out.fileno())

def attest(path,tag):
    # Do not accept hashes as a substitute for signed build provenance.
    subprocess.run(["gh","attestation","verify",str(path),"--repo",REPO,"--signer-workflow",WORKFLOW,"--source-ref",f"refs/tags/{tag}","--deny-self-hosted-runners"],check=True,timeout=180,stdin=subprocess.DEVNULL)

def manifest(raw,tag):
    m=json.loads(raw)
    required={"schema":1,"repository":REPO,"kind":"nested-desktop-preview","version":tag,"architecture":"x86_64","asset":f"veyra-{tag}-linux-x86_64.tar.gz"}
    if not isinstance(m,dict) or any(m.get(k)!=v for k,v in required.items()):raise ValueError("unexpected release manifest")
    if not COMMIT.fullmatch(str(m.get("commit",""))) or not SHA.fullmatch(str(m.get("sha256",""))):raise ValueError("missing or invalid commit/digest")
    if type(m.get("size")) is not int or not 0<m["size"]<=MAX_PACKAGE:raise ValueError("invalid package size")
    return m

def verify_sha(path,m):
    h=hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda:f.read(1024*1024),b""):h.update(block)
    if path.stat().st_size!=m["size"] or h.hexdigest()!=m["sha256"]:raise ValueError("release checksum or size mismatch")

def extract(archive,stage,m):
    seen=set();total=0
    with tarfile.open(archive,"r|gz") as t:
        for member in t:
            name=member.name
            if name not in FILES or name in seen or not member.isfile():raise ValueError("unexpected, duplicate, or non-regular archive member")
            seen.add(name)
            total+=member.size
            if member.size<=0 or member.size>256*1024*1024 or total>MAX_EXPANDED:raise ValueError("archive size limit")
            out=stage/name;out.parent.mkdir(parents=True,exist_ok=True,mode=0o700)
            src=t.extractfile(member)
            if src is None:raise ValueError("archive member absent")
            with out.open("xb") as f:
                remaining=member.size
                while remaining:
                    block=src.read(min(1024*1024,remaining))
                    if not block:raise ValueError("truncated archive")
                    f.write(block);remaining-=len(block)
                f.flush();os.fsync(f.fileno())
            out.chmod(0o755 if name in EXEC else 0o644)
    if seen!=FILES:raise ValueError("archive missing required files")
    if (stage/"VERSION").read_text().strip()!=m["version"] or (stage/"COMMIT").read_text().strip()!=m["commit"]:raise ValueError("package metadata mismatch")
    for name in BINS:
        with (stage/name).open("rb") as f:
            if f.read(4)!=b"\x7fELF":raise ValueError("invalid executable")

def same_files(a,b):
    for parent in ("bin","licenses"):
        safe_owned_dir(b/parent)
    for name in FILES:
        x,y=a/name,b/name
        if y.is_symlink() or not y.is_file() or x.stat().st_size!=y.stat().st_size or stat.S_IMODE(y.stat().st_mode)!=stat.S_IMODE(x.stat().st_mode):return False
        with x.open("rb") as fx,y.open("rb") as fy:
            while True:
                one=fx.read(1024*1024);two=fy.read(1024*1024)
                if one!=two:return False
                if not one:break
    return True

def pointer(root,name,tag):
    version(tag)
    safe_owned_dir(root/"versions"/tag)
    tmp=root/f".{name}.{os.getpid()}.tmp"
    # Exclusive symlink creation; os.replace atomically switches the pointer.
    os.symlink("versions/"+tag,tmp)
    try:os.replace(tmp,root/name)
    finally:
        if tmp.is_symlink():tmp.unlink()
    fd=os.open(root,os.O_RDONLY|os.O_DIRECTORY)
    try:os.fsync(fd)
    finally:os.close(fd)

def install(root,tag):
    if platform.machine()!="x86_64":raise ValueError("preview bundle is x86_64 only")
    fd=ensure_root(root)
    try:
        old=current(root)
        if old and version(tag)<version(old):raise ValueError("automatic downgrade refused; use rollback explicitly")
        if old==tag:print("Already installed:",tag);return
        with tempfile.TemporaryDirectory(prefix=".staging-",dir=root/"versions") as t:
            work=Path(t);mf=work/"manifest.json"
            download(tag,"manifest.json",mf,64*1024);attest(mf,tag)
            m=manifest(mf.read_bytes(),tag);archive=work/"bundle.tar.gz"
            download(tag,m["asset"],archive,m["size"]);verify_sha(archive,m);attest(archive,tag)
            stage=work/"payload";stage.mkdir(mode=0o700);extract(archive,stage,m)
            target=root/"versions"/tag
            if target.exists() or target.is_symlink():
                safe_owned_dir(target)
                if not same_files(stage,target):raise ValueError("existing version content differs; not overwritten")
            else:os.rename(stage,target)
            if old:pointer(root,"previous",old)
            pointer(root,"current",tag)
        print("Installed and verified:",tag)
        print("Next launch:",root/"current/veyra-run")
    finally:os.close(fd)

def rollback(root):
    fd=ensure_root(root)
    try:
        old=current(root);previous=current(root,"previous")
        if not old or not previous or old==previous:raise ValueError("no distinct previous version")
        pointer(root,"current",previous);pointer(root,"previous",old)
        print("Rolled back to",previous)
    finally:os.close(fd)

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("action",choices=("check","install","rollback"));p.add_argument("--channel",choices=("preview","stable"),default="preview");a=p.parse_args()
    root=root_path()
    if a.action=="rollback":rollback(root);return
    tag=latest(read_api(),a.channel)
    old=current(root) if root.exists() else None
    print("Installed:",old or "none","| Available:",tag or "none")
    if a.action=="install":
        if not tag:raise ValueError("no published matching release")
        install(root,tag)
if __name__=="__main__":
    try:main()
    except (OSError,ValueError,KeyError,subprocess.SubprocessError,tarfile.TarError) as e:
        print("Veyra update refused:",e,file=sys.stderr);sys.exit(1)
