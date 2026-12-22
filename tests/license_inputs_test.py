"""Only the synchronized release number may change without a license refresh."""
import importlib.util
from pathlib import Path
import tempfile
import unittest


class LicenseInputs(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location(
            "licenses", Path(__file__).resolve().parents[1] / "ci/generate_licenses.py")
        self.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.module)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = self.module.ROOT = Path(tmp.name)
        for name in self.module.INPUTS:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"fixed\n")
        self.release(999)

    def release(self, number):
        (self.root / "VERSION").write_bytes(f"v{number}\n".encode())
        local = f'name = "speedbackup-native-rs"\nversion = "{number}.0.0"\n'.encode()
        (self.root / "rust/Cargo.toml").write_bytes(
            b'[package]\n' + local + b'[dependencies]\nexample = "=999.0.0"\n')
        (self.root / "rust/Cargo.lock").write_bytes(
            b'[[package]]\n' + local + b'[[package]]\nname = "example"\nversion = "999.0.0"\n')

    def test_release_only(self):
        before = self.module.hashes()
        self.release(1000)
        self.assertEqual(before, self.module.hashes())

    def test_dependency_changes_still_invalidate(self):
        before = self.module.hashes()
        for name in self.module.INPUTS:
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                if name.startswith("rust/"):
                    prefix, _, suffix = original.rpartition(b"999.0.0")
                    path.write_bytes(prefix + b"1000.0.0" + suffix)
                else:
                    path.write_bytes(b"changed\n")
                self.assertNotEqual(before[name], self.module.hashes()[name])
                path.write_bytes(original)

    def test_stale_missing_or_duplicate_release_rejected(self):
        for name in ("rust/Cargo.lock", "rust/Cargo.toml"):
            path = self.root / name
            original = path.read_bytes()
            for invalid in (b"", original * 2, original.replace(b"999", b"1000", 1),
                            original.replace(b"\nname", b"\n\nname", 1)):
                path.write_bytes(invalid)
                with self.assertRaises(ValueError):
                    self.module.hashes()
            path.write_bytes(original)
