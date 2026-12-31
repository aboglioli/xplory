from contextlib import chdir
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import unittest

from version import check, image_tag, release_files, workspace_version


class VersionTest(unittest.TestCase):
    def test_only_the_exact_workspace_tag_can_publish(self):
        version = workspace_version()
        self.assertEqual(check("v" + version), image_tag("v" + version))
        with self.assertRaises(ValueError):
            check("v" + version + "-other")

    def test_a_bump_changes_only_the_workspace_packages_and_pins_both_images(self):
        with TemporaryDirectory() as directory:
            for path in [Path("Cargo.toml"), Path("Cargo.lock"), *Path("crates").glob("*/Cargo.toml"),
                         *Path("deploy/quadlets").glob("*.container")]:
                target = directory / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
            with chdir(directory):
                before = Path("Cargo.lock").read_text()
                old = workspace_version()
                new = "2.0.0-rc.3+build.4"
                for path, text in release_files(old, new).items():
                    path.write_text(text)
                self.assertEqual(check("v" + new), "2.0.0-rc.3_build.4")
                self.assertEqual(Path("Cargo.lock").read_text().replace(new, old), before)
                Path("deploy/quadlets/xplory-migrate.container").write_text("Image=wrong")
                with self.assertRaises(ValueError):
                    check()

    def test_stable_and_prerelease_tags_keep_the_exact_version(self):
        for suffix in ["", "-alpha", "-beta.2", "-rc.1", "-RC1", "-dev.0", "-preview-3", "-0.3.7", "-01a"]:
            with self.subTest(suffix=suffix):
                self.assertEqual(image_tag("v0.1.0" + suffix), "0.1.0" + suffix)

    def test_build_metadata_has_an_unambiguous_registry_spelling(self):
        self.assertEqual(image_tag("v1.2.3-rc.1+build.007"), "1.2.3-rc.1_build.007")
        self.assertEqual(image_tag("v1.2.3+sha.abc"), "1.2.3_sha.abc")
        with self.assertRaises(ValueError):
            image_tag("v1.2.3_sha.abc")

    def test_invalid_and_oversized_tags_are_refused(self):
        for tag in ["latest", "1.2.3", "v1.0", "v01.2.3", "v1.02.3", "v1.2.03", "v1.2.3-",
                    "v1.2.3-rc.01", "v1.2.3-alpha..1", "v1.2.3+", "v1.2.3+foo+bar", "v1.2.3\n",
                    "v1.2.3-" + "x" * 123]:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                image_tag(tag)
        self.assertEqual(len(image_tag("v1.2.3-" + "x" * 122)), 128)
