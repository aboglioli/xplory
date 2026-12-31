import unittest

from version import image_tag


class VersionTest(unittest.TestCase):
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
