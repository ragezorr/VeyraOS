"""Safety checks for installer request parsing; never touches /dev."""
import contextlib
import importlib.util
import unittest
from pathlib import Path
from unittest import mock

spec=importlib.util.spec_from_file_location("worker",Path(__file__).parents[1]/"iso/live/veyra-install-worker.py")
worker=importlib.util.module_from_spec(spec)
spec.loader.exec_module(worker)

class WorkerTests(unittest.TestCase):
    def request(self, user="veyra", host="veyra-pc", locale="ru_RU.UTF-8", zone="Europe/Kyiv", keys="us,ru", password=b""):
        return worker.validate_request(f"ERASE_INSTALL {'a'*64} CONFIRM_ALL_DATA {user} {host} {locale} {zone} {keys} {len(password)}",password)
    def test_default_and_optional_password(self):
        self.assertEqual(self.request()[1],"veyra")
        self.assertEqual(self.request(password="ї".encode())[1],"veyra")
        self.assertEqual(self.request(password=b"a")[1],"veyra")
    def test_untrusted_inputs(self):
        for args in ({"user":"root"},{"user":"../../tmp"},{"host":"x;id"},{"locale":"C"},
                     {"zone":"../passwd"},{"keys":"us,us"},{"keys":"us,../../tmp"},
                     {"password":b"bad\npass"},{"password":b"x"*257}):
            with self.subTest(args=tuple(args)):
                with self.assertRaises(worker.Refusal): self.request(**args)
    def test_no_implicit_erase_or_missing_confirmation(self):
        for action,confirm in (("INSTALL","CONFIRM_ALL_DATA"),("ERASE_INSTALL","NO"),("ERASE_INSTALL","")):
            with self.subTest(action=action,confirm=confirm),self.assertRaises(worker.Refusal):
                worker.validate_request(f"{action} {'a'*64} {confirm} veyra computer ru_RU.UTF-8 Europe/Kyiv us 0",b"")
    def test_selection_is_explicit_and_other_disks_unchanged(self):
        a=("vda","/sys/devices/vda","253:0",24*1024**3,512,512,"serial:a","1")
        b=("vdb","/sys/devices/vdb","253:16",24*1024**3,512,512,"serial:b","2")
        records=[("vda",a[3],2,"target","ready",a,"a"*64),
                 ("vdb",b[3],1,"witness","ready",b,"b"*64),
                 ("sda",8*1024**3,2,"USB","usb",None,None)]
        with mock.patch.object(worker,"inventory",return_value=records):
            self.assertEqual(worker.reviewed_item("a"*64),a)
            self.assertEqual(worker.reviewed_item("b"*64),b)
            with self.assertRaises(worker.Refusal):worker.reviewed_item("c"*64)
        with mock.patch.object(worker,"inventory",return_value=records+[records[0]]):
            with self.assertRaises(worker.Refusal):worker.reviewed_item("a"*64)
    def test_fingerprint_binds_partition_layout_and_signature(self):
        item=("vda","/sys/devices/vda","253:0",24*1024**3,512,512,"serial:a","1")
        with mock.patch.object(worker,"partition_layout",return_value=((1,"vda1","253:1",2048,4096),)),mock.patch.object(worker,"signature_digest",return_value=(0,"gpt-a")):
            before=worker.review_fingerprint(item,99)
        with mock.patch.object(worker,"partition_layout",return_value=((1,"vda1","253:1",2048,8192),)),mock.patch.object(worker,"signature_digest",return_value=(0,"gpt-a")):
            self.assertNotEqual(before,worker.review_fingerprint(item,99))
        with mock.patch.object(worker,"partition_layout",return_value=((1,"vda1","253:1",2048,4096),)),mock.patch.object(worker,"signature_digest",return_value=(0,"gpt-b")):
            self.assertNotEqual(before,worker.review_fingerprint(item,99))
    def test_erase_refuses_changed_selection_before_sfdisk(self):
        item=("vda","/sys/devices/vda","253:0",24*1024**3,512,512,"serial:a","1")
        with mock.patch.object(worker,"matching_fd",return_value=99),mock.patch.object(worker.fcntl,"flock"),mock.patch.object(worker,"active_devices",return_value=set()),mock.patch.object(worker,"snapshot",return_value=item),mock.patch.object(worker,"review_fingerprint",return_value="b"*64),mock.patch.object(worker,"cmd") as cmd,mock.patch.object(worker.os,"close"):
            with self.assertRaises(worker.Refusal):worker.partition_disk(item,"a"*64)
            cmd.assert_not_called()
    def test_signature_digest_does_not_bind_temporary_fd_path(self):
        with mock.patch.object(worker,"cmd",return_value=mock.Mock(returncode=0,stdout=b"DEVNAME=/proc/self/fd/6\nPTUUID=abc\n")):
            first=worker.signature_digest(6)
        with mock.patch.object(worker,"cmd",return_value=mock.Mock(returncode=0,stdout=b"DEVNAME=/proc/self/fd/7\nPTUUID=abc\n")):
            self.assertEqual(first,worker.signature_digest(7))
    def test_passwordless_network_rule_is_exact_and_rejects_injection(self):
        rule=worker.installed_network_rule("test-user")
        self.assertIn('subject.user !== "test-user"',rule)
        self.assertIn('subject.local !== true',rule)
        self.assertIn('subject.active !== true',rule)
        self.assertIn('subject.seat !== "seat0"',rule)
        self.assertIn('!subject.session',rule)
        self.assertNotIn('power-off',rule)
        self.assertIn('org.freedesktop.NetworkManager.settings.modify.own',rule)
        self.assertNotIn('org.freedesktop.NetworkManager.settings.modify.system',rule)
        self.assertEqual(rule.count('case "org.freedesktop.NetworkManager.'),4)
        with self.assertRaises(worker.Refusal):worker.installed_network_rule('x";evil')
    def manifest(self,expanded=4*worker.GIB,names=None):
        return {'schema':2,'architecture':'x86_64','kind':'installed-rootfs','repo':'ragezorr/VeyraOS','file':'veyra-installed-rootfs.tar.zst','configured_user':False,'live_account':False,'expanded_bytes':expanded,'minimum_disk_bytes':worker.MIN,'bytes':100,'commit':'1'*40,'sha256':'2'*64,'reserved_accounts':names or ['root','http','mail']}
    def test_manifest_and_account_collision_before_erase(self):
        target=('vda','/sys/devices/vda','253:0',24*worker.GIB,512,512,'id:a','1')
        m=worker.checked_manifest(self.manifest())
        self.assertEqual(worker.check_plan(target,self.request(),m),worker.MIN)
        with self.assertRaisesRegex(worker.Refusal,'reserved'):worker.check_plan(target,self.request(user='http'),m)
        with self.assertRaisesRegex(worker.Refusal,'capacity'):worker.check_plan(target,self.request(),worker.checked_manifest(self.manifest(expanded=23*worker.GIB)))
        for key,value in [('schema',1),('expanded_bytes',None),('reserved_accounts',['http']),('sha256','not a hash')]:
            with self.subTest(key=key),self.assertRaises(worker.Refusal):worker.checked_manifest(dict(self.manifest(),**{key:value}))
    def test_check4_is_read_only_and_login_layout_bound(self):
        token='a'*64;result=worker.validate_check(f'CHECK4 {token} veyra computer ru_RU.UTF-8 Europe/Kyiv us,ru ru')
        self.assertEqual(result[-1],'ru')
        for cmd in [f'CHECK4 {token} veyra computer ru_RU.UTF-8 Europe/Kyiv us ru',f'CHECK4 {token} root computer ru_RU.UTF-8 Europe/Kyiv us us',f'CHECK4 {token} veyra computer ru_RU.UTF-8 Europe/Kyiv us us EXTRA']:
            with self.assertRaises(worker.Refusal):worker.validate_check(cmd)
    def test_inhibitor_failure_prevents_any_write(self):
        target=('vda','/sys/devices/vda','253:0',24*worker.GIB,512,512,'id:a','1')
        with mock.patch.object(worker,'preflight',return_value=Path('/tmp/fixture')),mock.patch.object(worker,'power_inhibitor',return_value=contextlib.nullcontext(mock.Mock(poll=mock.Mock(return_value=1)))),mock.patch.object(worker,'install_protected') as execute:
            before=mock.Mock()
            with self.assertRaises(worker.Refusal):worker.install(target,self.request(),b'',lambda _ :None,before)
            execute.assert_not_called();before.assert_not_called()
    def test_write_boundary_exactly_before_partition_command(self):
        item=('vda','/sys/devices/vda','253:0',24*worker.GIB,512,512,'id:a','1')
        events=[]
        with mock.patch.object(worker,'matching_fd',return_value=99),mock.patch.object(worker.fcntl,'flock'),mock.patch.object(worker,'active_devices',return_value=set()),mock.patch.object(worker,'snapshot',return_value=item),mock.patch.object(worker,'review_fingerprint',return_value='a'*64),mock.patch.object(worker,'cmd',side_effect=lambda *a,**kw:events.append(a[0])),mock.patch.object(worker.os,'fsync'),mock.patch.object(worker.os,'close'),mock.patch.object(worker.fcntl,'ioctl'),mock.patch.object(worker,'partitions',return_value=('p1','p2')):
            worker.partition_disk(item,'a'*64,lambda:events.append('write-begin'))
        self.assertEqual(events[:2],['write-begin','sfdisk'])
    def test_efi_registration_never_modifies_boot_order(self):
        item=('vda','/sys/devices/vda','253:0',24*worker.GIB,512,512,'id:a','1');guid='12345678-1234-1234-1234-123456789abc';calls=[]
        entry=f'Boot0005* VeyraOS {guid[:8]} HD(1,GPT,{guid},0x800,0x1000)/File(\\EFI\\systemd\\systemd-bootx64.efi)'.encode()
        replies=iter([mock.Mock(stdout=guid.encode()),mock.Mock(stdout=b'BootOrder: 0001'),mock.Mock(stdout=b''),mock.Mock(stdout=entry)])
        def invoke(*a,**kw):calls.append(a);return next(replies)
        with mock.patch.object(worker,'partitions',return_value=('/dev/vda1','/dev/vda2')),mock.patch.object(worker,'cmd',side_effect=invoke),mock.patch.object(worker,'journal'):
            self.assertTrue(worker.register_efi_entry(item,'/dev/vda1'))
        self.assertIn('--create-only',calls[2]);self.assertNotIn('--bootorder',calls[2]);self.assertNotIn('--create',calls[2])
    def test_partition_summary_no_partition_no_device_open(self):
        with mock.patch.object(worker,'partition_layout',return_value=[]),mock.patch.object(worker.os,'open') as opened:
            self.assertEqual(worker.partition_summary(('fake',)),'empty');opened.assert_not_called()
    def test_arbitrary_client_cannot_erase(self):
        self.assertFalse(worker.peer_allowed(0,1000))
        self.assertFalse(worker.peer_allowed(1,0))
        self.assertFalse(worker.peer_allowed(999999999,1000))
    def test_no_live_context_no_worker(self):
        with mock.patch.object(worker.os,"geteuid",return_value=1000):
            with self.assertRaises(worker.Refusal):worker.live_gate()
    def test_stable_request_token_binds_disk(self):
        item=("vda","/sys/devices/vda","253:0",24*1024**3,512,512,"serial:x")
        for index, replacement in ((0,"vdb"),(1,"/sys/other"),(2,"253:16"),(3,32*1024**3),(6,"serial:y")):
            changed=list(item);changed[index]=replacement
            self.assertNotEqual(worker.token(item),worker.token(tuple(changed)))

if __name__=="__main__":unittest.main()
