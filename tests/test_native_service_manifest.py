"""Source/fixture-only native service packaging checks. No host systemctl."""
import subprocess
import tempfile
import unittest
from pathlib import Path
ROOT=Path(__file__).parents[1]
SYSTEM=("NetworkManager","bluetooth","udisks2","systemd-logind")
USER=("pipewire","pipewire-pulse","wireplumber")
COMMANDS=("nmcli","bluetoothctl","busctl","loginctl","wpctl","systemctl","dbus-update-activation-environment")

class NativeServiceContract(unittest.TestCase):
    def fixture(self, p):
        for scope,units in (("system",SYSTEM),("user",USER)):
            d=p/"usr/lib/systemd"/scope;d.mkdir(parents=True)
            for unit in units:
                (d/f"{unit}.service").write_text("[Unit]\nDescription=Disposable fixture\n")
        d=p/"usr/bin";d.mkdir(parents=True)
        for exe in COMMANDS:
            f=d/exe;f.write_text("#!/bin/sh\nexit 99\n");f.chmod(0o755)
    def check(self,p):
        return subprocess.run(["bash",str(ROOT/"scripts/verify-native-services-root.sh"),str(p)],capture_output=True,text=True)
    def test_software_presence_not_hardware_or_running_services(self):
        with tempfile.TemporaryDirectory() as tmp:
            p=Path(tmp);self.fixture(p)
            self.assertEqual(self.check(p).returncode,0)
            (p/"usr/lib/systemd/system/bluetooth.service").unlink()
            refused=self.check(p)
            self.assertNotEqual(refused.returncode,0)
            self.assertIn("Missing native service: system/bluetooth.service",refused.stderr)
    def test_missing_activation_helper_and_host_symlink_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            p=Path(tmp);self.fixture(p)
            exe=p/"usr/bin/dbus-update-activation-environment"
            exe.unlink();self.assertNotEqual(self.check(p).returncode,0)
            exe.symlink_to("/usr/bin/dbus-update-activation-environment")
            self.assertNotEqual(self.check(p).returncode,0)
        self.assertNotEqual(self.check(Path("/")).returncode,0)
    def test_live_and_installed_bluetooth_are_optional_started_services(self):
        source=(ROOT/"scripts/build-live-iso.sh").read_text()
        self.assertIn('multi-user.target.wants/bluetooth.service',source)
        self.assertIn('dbus-org.bluez.service',source)
        live=(ROOT/"iso/live/veyra-live.service").read_text()
        self.assertTrue(any(line.startswith("Wants=") and "bluetooth.service" in line for line in live.splitlines()))
        self.assertFalse(any(line.startswith("Requires=") and "bluetooth.service" in line for line in live.splitlines()))
        worker=(ROOT/"iso/live/veyra-install-worker.py").read_text()
        self.assertIn("'enable','veyra-seatd.service','NetworkManager.service','bluetooth.service'",worker)
        self.assertIn("verify-native-services-root.sh",(ROOT/"scripts/build-install-payload.sh").read_text())
        packages=set((ROOT/"iso/live/packages.x86_64").read_text().splitlines())
        self.assertTrue({"bluez","bluez-utils","networkmanager","udisks2","pipewire","wireplumber","dbus"}<=packages)
if __name__=="__main__":unittest.main()
