from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


class CredentialsTest(unittest.TestCase):
    def test_each_service_gets_only_its_own_settings_and_a_second_run_keeps_them(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            command = [sys.executable, "deploy/init.py", directory]
            first = subprocess.run(command, capture_output=True, check=True)
            self.assertFalse(first.stdout or first.stderr)
            files = {path.name: path.read_text() for path in root.iterdir()}
            self.assertEqual(set(files), {"postgres.env", "database.env", "searxng.env"})
            for name in files:
                self.assertEqual((root / name).stat().st_mode & 0o777, 0o600)
            password = files["postgres.env"].removeprefix("POSTGRES_PASSWORD=").strip()
            self.assertTrue(len(password) == 64 and password.isalnum())
            self.assertTrue(files["database.env"] == f"XPLORY_DATABASE_URL=postgres://xplory:{password}@127.0.0.1:5432/xplory\n")
            self.assertTrue(files["searxng.env"].startswith("SEARXNG_SECRET="))
            self.assertFalse(password in files["searxng.env"])
            second = subprocess.run(command, capture_output=True)
            self.assertNotEqual(second.returncode, 0)
            self.assertTrue(all((root / name).read_text() == value for name, value in files.items()))

    def test_an_existing_combined_file_is_not_treated_as_a_new_installation(self):
        with TemporaryDirectory() as directory:
            old = Path(directory) / "xplory.env"
            old.touch()
            result = subprocess.run([sys.executable, "deploy/init.py", directory], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(list(old.parent.iterdir()), [old])
