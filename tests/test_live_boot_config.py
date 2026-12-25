"""Source-only boot profiles, readiness and diagnostic isolation checks."""
import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT=Path(__file__).parents[1]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,ROOT/path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
boot=load('boot','scripts/prepare-live-boot.py');worker=load('worker','iso/live/veyra-install-worker.py')
TEMPLATE='title Arch Linux\nsort-key 01\nlinux /%INSTALL_DIR%/boot/%ARCH%/vmlinuz-linux\ninitrd /%INSTALL_DIR%/boot/%ARCH%/initramfs-linux.img\noptions archisobasedir=%INSTALL_DIR% archisosearchuuid=%ARCHISO_UUID% copytoram=auto cow_spacesize=256M console=tty0\n'
class BootConfig(unittest.TestCase):
    def test_menu_and_exact_source_parameters(self):
        result=dict(boot.entries(TEMPLATE));self.assertEqual(len(result),4)
        for name,data in result.items():
            args=next(x for x in data.splitlines() if x.startswith('options ')).split()[1:]
            self.assertEqual([x for x in args if x.startswith('copytoram=')],['copytoram=n'])
            self.assertIn('cow_spacesize=2G',args);self.assertIn('archisosearchuuid=%ARCHISO_UUID%',args)
            self.assertIn('console=tty1',args);self.assertIn('console=ttyS0,115200n8',args)
            self.assertNotIn('console=tty0',args);self.assertNotIn('cow_spacesize=256M',args)
            self.assertEqual('checksum=y' in args,name.startswith('02'))
            self.assertEqual('veyra.diagnostics=1' in args,name.startswith('03'))
            self.assertEqual('nomodeset' in args,name.startswith('03'))
            self.assertEqual('splash' in args,name.startswith('04'))
        self.assertIn('plymouth.enable=0',result['01-veyra.conf'])
        self.assertIn('disablehooks=plymouth',result['03-veyra-diagnostics.conf'])
        with tempfile.TemporaryDirectory() as temp:
            p=Path(temp);(p/'template').write_text(TEMPLATE);boot.prepare(p/'template',p/'loader');self.assertIn('timeout 8',(p/'loader/loader.conf').read_text())
            with self.assertRaises(ValueError):boot.prepare(p/'template',p/'loader')
    def test_bad_template_refused(self):
        with self.assertRaises(ValueError):list(boot.entries(TEMPLATE.replace('archisosearchuuid=%ARCHISO_UUID%','')))
    def gate(self,cmdline,cow=b'tmpfs',mount=b'ro,relatime'):
        def probe(*args,**kw):return mock.Mock(stdout=(cow if '/run/archiso/cowspace' in args else mount)+b'\n')
        with mock.patch.object(worker.os,'geteuid',return_value=0),mock.patch.object(worker.platform,'machine',return_value='x86_64'),mock.patch.object(worker.Path,'is_dir',return_value=True),mock.patch.object(worker.Path,'is_file',return_value=True),mock.patch.object(worker.Path,'exists',return_value=False),mock.patch.object(worker,'read',return_value=cmdline),mock.patch.object(worker,'cmd',side_effect=probe) as calls:
            worker.live_gate();return calls.call_args_list
    def test_readonly_boot_cow_gate(self):
        self.assertEqual(len(self.gate('archisobasedir=veyra copytoram=n')),2)
        for args in ['archisobasedir=veyra','archisobasedir=veyra copytoram=auto','archisobasedir=veyra copytoram=y','archisobasedir=veyra copytoram=n copytoram=y','archisobasedir=veyra copytoram=n veyra.diagnostics=1','archisobasedir=veyra copytoram=n cow_device=/dev/fake']:
            with self.subTest(args=args),self.assertRaises(worker.Refusal):self.gate(args)
        with self.assertRaises(worker.Refusal):self.gate('archisobasedir=veyra copytoram=n',cow=b'ext4')
        with self.assertRaises(worker.Refusal):self.gate('archisobasedir=veyra copytoram=n',mount=b'rw')
    def test_worker_notifies_only_after_listen_and_diagnostics_exclusive(self):
        source=(ROOT/'iso/live/veyra-install-worker.py').read_text();self.assertLess(source.index('srv.listen(2)'),source.index('notify_ready()',source.index('srv.listen(2)')))
        for name in ('veyra-live.service','veyra-install-worker.service','veyra-live-recovery.service'):
            self.assertIn('ConditionKernelCommandLine=!veyra.diagnostics=1',(ROOT/'iso/live'/name).read_text())
        self.assertIn('ConditionKernelCommandLine=veyra.diagnostics=1',(ROOT/'iso/live/veyra-live-diagnostics.service').read_text())
        self.assertIn('Type=notify',(ROOT/'iso/live/veyra-install-worker.service').read_text())
        self.assertIn('READY5',source)
if __name__=='__main__':unittest.main()
