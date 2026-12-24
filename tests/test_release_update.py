"""Offline binary-package/updater contract tests; no network, sudo or real installs."""
import importlib.util,json,os,tarfile,tempfile,unittest,io
from pathlib import Path
from unittest.mock import patch
ROOT=Path(__file__).resolve().parents[1]
def load(filename,name):
    spec=importlib.util.spec_from_file_location(name,ROOT/"scripts"/filename);mod=importlib.util.module_from_spec(spec);spec.loader.exec_module(mod);return mod
u=load("veyra-update.py","veyra_update");p=load("package-release.py","package_release")

class ReleaseTests(unittest.TestCase):
    def sample(self,tag,dest):
        bins=dest/"bins";bins.mkdir(parents=True)
        for n in p.BINS:(bins/n).write_bytes(b"\x7fELF"+n.encode()+tag.encode())
        out=dest/"out";p.pack(tag,"a"*40,bins,out);m=u.manifest((out/"manifest.json").read_bytes(),tag);return out,m
    def test_version_selection(self):
        def rel(t,pre=False,draft=False,assets=True):
            return {"tag_name":t,"draft":draft,"prerelease":pre,"assets":[{"name":"manifest.json"},{"name":f"veyra-{t}-linux-x86_64.tar.gz"}] if assets else []}
        entries=[rel("v0.1.0-preview.2",True),rel("v0.1.0-preview.10",True),rel("v0.1.0"),rel("v0.2.0-preview.1",True),rel("v9.0.0",draft=True),rel("v8.0.0",assets=False),rel("v7.0.0-preview.1",False)]
        self.assertEqual(u.latest(entries,"preview"),"v0.2.0-preview.1")
        self.assertEqual(u.latest(entries,"stable"),"v0.1.0")
    def test_package_checksum_and_contents(self):
        with tempfile.TemporaryDirectory() as t:
            d=Path(t);o,m=self.sample("v0.1.0-preview.1",d/"one")
            a=o/m["asset"];u.verify_sha(a,m);stage=d/"stage";stage.mkdir();u.extract(a,stage,m)
            self.assertEqual((stage/"VERSION").read_text().strip(),m["version"])
            self.assertTrue(os.access(stage/"veyra-run",os.X_OK))
            self.assertEqual({str(f.relative_to(stage)) for f in stage.rglob("*") if f.is_file()},u.FILES)
            o2,m2=self.sample("v0.1.0-preview.1",d/"two")
            self.assertEqual(m["sha256"],m2["sha256"])
            a.write_bytes(a.read_bytes()+b"x")
            with self.assertRaises(ValueError):u.verify_sha(a,m)
    def test_reject_unsafe_archive(self):
        for attack in ["../outside","/absolute","bin/veyra-compositor"]:
            with tempfile.TemporaryDirectory() as t:
                d=Path(t);a=d/"bad.tar.gz";stage=d/"stage";stage.mkdir()
                with tarfile.open(a,"w:gz") as tar:
                    ti=tarfile.TarInfo(attack)
                    if attack=="bin/veyra-compositor":ti.type=tarfile.SYMTYPE;ti.linkname="../outside";tar.addfile(ti)
                    else:ti.size=1;tar.addfile(ti,io.BytesIO(b"x"))
                with self.assertRaises(ValueError):u.extract(a,stage,{"version":"v0.1.0","commit":"a"*40})
                self.assertFalse((d/"outside").exists())
    @unittest.skipIf(os.geteuid()==0,"user-space updater refuses root")
    def test_transaction_and_rollback(self):
        with tempfile.TemporaryDirectory() as t:
            d=Path(t);root=d/"updates";one,m1=self.sample("v0.1.0-preview.1",d/"one");two,m2=self.sample("v0.1.0-preview.2",d/"two")
            assets={m1["version"]:one,m2["version"]:two}
            def download(tag,name,dest,limit):dest.write_bytes((assets[tag]/name).read_bytes())
            with patch.object(u,"download",download),patch.object(u,"attest",lambda path,tag:None):
                u.install(root,m1["version"]);self.assertEqual(u.current(root),m1["version"])
                with patch.object(u,"attest",side_effect=ValueError("bad provenance")):
                    with self.assertRaises(ValueError):u.install(root,m2["version"])
                self.assertEqual(u.current(root),m1["version"])
                u.install(root,m2["version"]);self.assertEqual(u.current(root),m2["version"])
                self.assertEqual(u.current(root,"previous"),m1["version"])
                with self.assertRaises(ValueError):u.install(root,m1["version"])
                u.rollback(root);self.assertEqual(u.current(root),m1["version"])
                u.install(root,m2["version"]);self.assertEqual(u.current(root),m2["version"])
if __name__=="__main__":unittest.main()
