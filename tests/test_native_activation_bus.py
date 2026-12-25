"""Actual D-Bus activation environment test using only a standalone private bus.

The production root-owned native policy is tested independently in Rust.
This never connects to the developer's session/system bus or systemd manager.
"""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

class ActivationBus(unittest.TestCase):
    def test_real_activated_process_gets_only_injected_graphical_identity(self):
        with tempfile.TemporaryDirectory(prefix="veyra-activation-bus-") as tmp:
            root=Path(tmp)
            services=root/"services"; services.mkdir(mode=0o700)
            output=root/"activated.json"
            helper=root/"capture.py"
            helper.write_text(
                "import json,os\nfrom pathlib import Path\n"
                f"Path({str(output)!r}).write_text(json.dumps({{k:os.environ.get(k) for k in "
                "('WAYLAND_DISPLAY','XDG_CURRENT_DESKTOP','XDG_SESSION_DESKTOP','XDG_SESSION_TYPE','DISPLAY','GREETD_SOCK')}))\n"
            )
            (services/"org.veyra.QA.Activation.service").write_text(
                "[D-BUS Service]\nName=org.veyra.QA.Activation\n"
                f"Exec=/usr/bin/python {helper}\n"
            )
            cfg=root/"session.conf"
            cfg.write_text(
                '<?xml version="1.0"?><busconfig><type>session</type>'
                f'<listen>unix:tmpdir={root}</listen><auth>EXTERNAL</auth>'
                f'<servicedir>{services}</servicedir>'
                '<policy context="default"><allow send_destination="*"/>'
                '<allow receive_sender="*"/><allow own="*"/></policy></busconfig>'
            )
            base={"PATH":"/usr/bin","LC_ALL":"C","HOME":str(root),"XDG_RUNTIME_DIR":str(root)}
            bus=subprocess.Popen(["/usr/bin/dbus-daemon","--nofork","--print-address=1",
                                  f"--config-file={cfg}"],env=base,stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE,text=True)
            try:
                address=bus.stdout.readline().strip()
                self.assertTrue(address.startswith(f"unix:path={root}/"),address)
                self.assertIsNone(bus.poll(), "isolated D-Bus exited")
                wayland=str(root/"veyra-fixture"/"wayland")
                env={**base,"DBUS_SESSION_BUS_ADDRESS":address,
                     "WAYLAND_DISPLAY":wayland,"XDG_CURRENT_DESKTOP":"Veyra",
                     "XDG_SESSION_DESKTOP":"Veyra","XDG_SESSION_TYPE":"wayland"}
                result=subprocess.run(["/usr/bin/dbus-update-activation-environment","--systemd",
                    "WAYLAND_DISPLAY","XDG_CURRENT_DESKTOP","XDG_SESSION_DESKTOP","XDG_SESSION_TYPE"],
                    env=env,capture_output=True,text=True,timeout=4)
                self.assertEqual(result.returncode,0,result.stderr)
                # An intentionally minimal activated executable records its
                # environment and exits before replying. The call itself can
                # report NoReply/Spawn.ChildExited; the marker is the proof.
                activation=subprocess.run(["/usr/bin/dbus-send",f"--bus={address}","--print-reply",
                    "--reply-timeout=1500","--dest=org.veyra.QA.Activation",
                    "/org/veyra/QA","org.freedesktop.DBus.Peer.Ping"],
                    env=base,capture_output=True,timeout=4)
                end=time.monotonic()+2
                while not output.is_file() and time.monotonic()<end:time.sleep(.02)
                self.assertTrue(output.is_file(),f"private service did not start: {activation.stderr!r}")
                observed=json.loads(output.read_text())
                self.assertEqual(observed,{"WAYLAND_DISPLAY":wayland,"XDG_CURRENT_DESKTOP":"Veyra",
                    "XDG_SESSION_DESKTOP":"Veyra","XDG_SESSION_TYPE":"wayland","DISPLAY":None,"GREETD_SOCK":None})
            finally:
                bus.terminate();bus.communicate(timeout=4)

if __name__=="__main__":unittest.main()
