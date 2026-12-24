"""Safety checks for installer request parsing; never touches /dev."""
import importlib.util
import unittest
from pathlib import Path
from unittest import mock

spec=importlib.util.spec_from_file_location("worker",Path(__file__).parents[1]/"iso/live/veyra-install-worker.py")
worker=importlib.util.module_from_spec(spec)
spec.loader.exec_module(worker)

class WorkerTests(unittest.TestCase):
    def request(self, user="veyra", host="veyra-pc", locale="ru_RU.UTF-8", zone="Europe/Kyiv", keys="us,ru", password=b""):
        return worker.validate_request(f"INSTALL {'a'*64} {user} {host} {locale} {zone} {keys} {len(password)}",password)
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
    def test_no_live_context_no_worker(self):
        with mock.patch.object(worker.os,"geteuid",return_value=1000):
            with self.assertRaises(worker.Refusal):worker.live_gate()
    def test_stable_request_token_binds_disk(self):
        item=("vda","/sys/devices/vda","253:0",24*1024**3,512,512,"serial:x")
        for index, replacement in ((0,"vdb"),(1,"/sys/other"),(2,"253:16"),(3,32*1024**3),(6,"serial:y")):
            changed=list(item);changed[index]=replacement
            self.assertNotEqual(worker.token(item),worker.token(tuple(changed)))

if __name__=="__main__":unittest.main()
