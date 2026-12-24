"""Offline audit of the intentionally bundled, licensed Colloid core."""
import hashlib,json,unittest
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]/'crates/veyra-ui/assets/colloid-core'
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()

class CorePackTest(unittest.TestCase):
    def test_approved_core_assets_and_corresponding_sources(self):
        data=json.loads((ROOT/'PROVENANCE.json').read_text())
        self.assertEqual(data['commit'],'ceac6608ecd0e40025cbc2ebbd32bf0e0f4ebc6a')
        self.assertIn('GPL-3.0',data['license'])
        self.assertTrue((ROOT/'LICENSE').is_file())
        required={'apps/file-manager.png','apps/notes.png','apps/systemsettings.png',
                  'places/folder-download.png','places/trash.png','places/trash-full.png',
                  'places-dark/trash.png','places-dark/trash-full.png'}
        self.assertLessEqual(required,set(data['assets']))
        for rel,asset in data['assets'].items():
            file=ROOT/rel
            self.assertTrue(file.is_file() and not file.is_symlink())
            self.assertEqual(sha(file),asset['png_sha256'])
            for name in [asset['source_path'],*asset['upstream_alias_chain']]:
                self.assertIn(name,data['sources'])
        for _,meta in data['sources'].items():
            file=ROOT/meta['local']
            self.assertTrue(file.is_file() and not file.is_symlink())
            self.assertEqual(sha(file),meta['sha256'])
        actual={str(p.relative_to(ROOT)) for p in ROOT.rglob('*.png')}
        self.assertEqual(actual,set(data['assets']))
        self.assertEqual({p.name for p in (ROOT/'apps').glob('*.png')},
                         {'file-manager.png','notes.png','terminal.png','systemsettings.png'})

if __name__=='__main__': unittest.main()
