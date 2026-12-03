"""Verify that the Windows WSL packaging option rejects unverified or mismatched assets."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import wsl_worker_artifact as artifact


class PackageChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.worker = Path(tmp.name) / "pi-runtime"
        self.root = Path(__file__).resolve().parents[2]
        header = bytearray(64)
        header[:7] = b"\x7fELF\x02\x01\x01"
        header[16:20] = b"\x03\x00\x3e\x00"
        self.binary = bytes(header) + b"|".join(artifact.MARKERS)
        self.worker.write_bytes(self.binary)

    def test_receipt_binds_selected_binary_sdk_and_all_common_patches(self):
        with self.assertRaises(FileNotFoundError):
            artifact.verify(self.root, self.worker)
        meta = artifact.expected(self.root, self.worker)
        receipt = artifact.receipt_path(self.worker)
        receipt.write_text(json.dumps(meta))
        self.assertEqual(artifact.verify(self.root, self.worker), self.worker)
        self.worker.write_bytes(self.binary + b"changed payload")
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            artifact.verify(self.root, self.worker)
        self.worker.write_bytes(self.binary)
        for field, value in (("schema", 0), ("sdk_commit", "wrong"), ("patch_sha256", {})):
            receipt.write_text(json.dumps(dict(meta, **{field: value})))
            with self.assertRaises(ValueError):
                artifact.verify(self.root, self.worker)

    def test_requires_linux_x64_and_desktop_protocol(self):
        for offset, value in [(0, ord("M")), (4, 1), (5, 2), (18, 183)]:
            data = bytearray(self.binary)
            data[offset] = value
            self.worker.write_bytes(bytes(data))
            with self.assertRaisesRegex(ValueError, "ELF"):
                artifact.expected(self.root, self.worker)
        self.worker.write_bytes(self.binary[:64])
        with self.assertRaisesRegex(ValueError, "protocol markers"):
            artifact.expected(self.root, self.worker)

    def test_rejects_a_worker_without_read_only_session_resume(self):
        self.worker.write_bytes(self.binary.replace(b"PI_DESKTOP_RESUME", b""))
        with self.assertRaisesRegex(ValueError, "PI_DESKTOP_RESUME"):
            artifact.expected(self.root, self.worker)

    def test_optimized_commands_need_no_contiguous_argument_literals(self):
        image = self.binary
        for literal in (b"--desktop-extension-inventory", b"--desktop-context-preview", b"desktop.widget.keys"):
            image = image.replace(literal, b"")
        self.worker.write_bytes(image)
        self.assertEqual(artifact.expected(self.root, self.worker)["worker_sha256"],
                         artifact.digest(self.worker))


if __name__ == "__main__":
    unittest.main()
