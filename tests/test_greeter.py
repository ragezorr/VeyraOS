"""Pure protocol fixtures; never invoke real PAM, greetd or a host session."""
import importlib.util
import json
from pathlib import Path
import socket
import struct
import threading
import unittest

path=Path(__file__).resolve().parents[1]/"iso/installed/veyra-greetd-auth.py"
spec=importlib.util.spec_from_file_location("greeter",path)
g=importlib.util.module_from_spec(spec);spec.loader.exec_module(g)

class Greeter(unittest.TestCase):
    def mock(self,replies,expected=None):
        seen=[];errors=[]
        a,b=socket.socketpair()
        a.settimeout(2);b.settimeout(2)
        def server():
            try:
                with b:
                    for reply in replies:
                        n,=struct.unpack("=I",g.read_exact(b,4))
                        seen.append(json.loads(g.read_exact(b,n)))
                        out=json.dumps(reply).encode();b.sendall(struct.pack("=I",len(out))+out)
            except Exception as e:errors.append(e)
        thread=threading.Thread(target=server);thread.start()
        try:
            with a:
                if expected:
                    with self.assertRaises(expected):g.auth(a,"fixture",bytearray(b"fixture-only"))
                else:g.auth(a,"fixture",bytearray(b"fixture-only"))
        finally:thread.join(3)
        self.assertFalse(thread.is_alive());self.assertFalse(errors)
        return seen
    def test_only_authenticated_fixed_session(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"secret"},
                     {"type":"success"},{"type":"success"}])
        self.assertEqual(r[0],{"type":"create_session","username":"fixture"})
        self.assertEqual(r[1],{"type":"post_auth_message_response","response":"fixture-only"})
        self.assertEqual(r[2]["cmd"],["/opt/veyra/bin/veyra-session"])
        self.assertNotIn("fixture-only",str(r[2]))
    def test_invalid_never_starts(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"secret"},
                     {"type":"error","error_type":"auth_error"},{"type":"success"}],g.AuthenticationFailed)
        self.assertEqual(r[-1]["type"],"cancel_session")
        self.assertNotIn("start_session",[x["type"] for x in r])
    def test_passwordless_bypass_rejected_in_password_mode(self):
        r=self.mock([{"type":"success"},{"type":"success"}],RuntimeError)
        self.assertEqual([x["type"] for x in r],["create_session","cancel_session"])
    def test_echo_prompt_rejected(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"visible"},{"type":"success"}],RuntimeError)
        self.assertEqual(r[-1]["type"],"cancel_session")
        self.assertNotIn("fixture-only",str(r))
    def test_second_secret_rejected(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"secret"},
                     {"type":"auth_message","auth_message_type":"secret"},{"type":"success"}],RuntimeError)
        self.assertEqual(r[-1]["type"],"cancel_session")
        self.assertEqual(sum("response" in x for x in r),1)
    def test_info_prompt_then_password(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"info"},
                     {"type":"auth_message","auth_message_type":"secret"},
                     {"type":"success"},{"type":"success"}])
        self.assertIsNone(r[1]["response"])
        self.assertEqual(r[-1]["type"],"start_session")
    def test_failed_start_cancels(self):
        r=self.mock([{"type":"auth_message","auth_message_type":"secret"},
                     {"type":"success"},{"type":"error","error_type":"error"},{"type":"success"}],RuntimeError)
        self.assertEqual(r[-1]["type"],"cancel_session")
    def test_packaging_and_login_policy(self):
        root=path.parents[2]
        worker=(root/"iso/live/veyra-install-worker.py").read_text()
        build=(root/"scripts/build-install-payload.sh").read_text()
        launch=(root/"iso/installed/veyra-session").read_text()
        self.assertIn('user = "veyra-greeter"',worker)
        self.assertIn('source_profile = false',worker)
        self.assertNotIn('[initial_session]',worker)
        self.assertIn("home.chmod(0o700)",worker)
        self.assertIn("passwd -l veyra-greeter",build)
        self.assertIn("passwordless:$(id -un)",launch)
        self.assertIn("--login-screen",launch)

if __name__=="__main__":unittest.main()
