"""Synthetic evidence/parser checks for a future diskless two-head native VM."""
import importlib.util
import tempfile
import unittest
from pathlib import Path
ROOT=Path(__file__).parents[1]
spec=importlib.util.spec_from_file_location("native_two_head_gate",ROOT/"scripts/verify-native-two-head-vm.py")
gate=importlib.util.module_from_spec(spec);spec.loader.exec_module(gate)

class TwoHeadGate(unittest.TestCase):
    def test_requires_two_same_card_connected_outputs_and_distinct_crtc_flips(self):
        a="VEYRA_VM_CONNECTOR=/sys/class/drm/card0-Virtual-1/status status=connected\n"
        b="VEYRA_VM_CONNECTOR=/sys/class/drm/card0-Virtual-2/status status=connected\n"
        f="native DRM frame presented crtc=crtc::Handle(7) sequence=1\n"
        g="native DRM frame presented crtc=crtc::Handle(8) sequence=2\n"
        self.assertTrue(gate.evidence(a+b+f+g))
        self.assertFalse(gate.evidence(a+f+g))
        self.assertFalse(gate.evidence(a+b+f+f))
        self.assertFalse(gate.evidence(a+b.replace("card0","card1")+f+g))
        self.assertFalse(gate.evidence(a+b.replace("connected","disconnected")+f+g))
    def test_diskless_software_emulation_command(self):
        args=gate.command("qemu-system-x86_64",Path("/kernel"),Path("/initrd"),Path("/out"),Path("/tmp/private-qmp"))
        self.assertIn("q35,accel=tcg",args)
        self.assertIn("virtio-vga,id=veyra-gpu,max_outputs=2",args)
        self.assertNotIn("-drive",args);self.assertNotIn("-enable-kvm",args)
        self.assertNotIn("-device=/dev/dri",args)
        self.assertEqual(args[args.index("-nic")+1],"none")
        cmdline=args[args.index("-append")+1]
        self.assertIn("video=Virtual-1:1280x800e",cmdline)
        self.assertIn("video=Virtual-2:1024x768e",cmdline)
    def test_black_or_truncated_screendump_is_no_evidence(self):
        with tempfile.TemporaryDirectory() as td:
            p=Path(td)/"head.ppm"
            header=b"P6\n320 240\n255\n"
            p.write_bytes(header+bytes(320*240*3))
            self.assertFalse(gate.screenshot_valid(p))
            p.write_bytes(header+(bytes(range(256))*900)[:320*240*3])
            self.assertTrue(gate.screenshot_valid(p))
            p.write_bytes(header+b"\x01\x02")
            self.assertFalse(gate.screenshot_valid(p))
if __name__=="__main__":unittest.main()
