import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class PublicationTest(unittest.TestCase):
    def plan(self, server, browser):
        with tempfile.TemporaryDirectory() as directory:
            return subprocess.run(
                ["bash", "-c", '''
                podman() {
                    case "${!#}" in
                        ghcr.io/owner/xplory:1.0.0-rc.1) state=$SERVER ;;
                        ghcr.io/owner/xplory-chromium:1.0.0-rc.1) state=$BROWSER ;;
                        *) exit 2 ;;
                    esac
                    case "$state" in
                        missing) echo 'manifest unknown' >&2; return 1 ;;
                        denied) echo 'access denied' >&2; return 1 ;;
                        *) echo "$state" ;;
                    esac
                }
                source pending.sh
                '''],
                cwd=Path(__file__).parent,
                env=dict(os.environ, GITHUB_REPOSITORY_OWNER="Owner", VERSION="1.0.0-rc.1",
                         GITHUB_SHA="current", RUNNER_TEMP=directory, SERVER=server, BROWSER=browser),
                capture_output=True, text=True,
            )

    def test_only_missing_images_need_publication(self):
        for server, browser, expected in [
            ("missing", "missing", "xplory xplory-chromium"),
            ("missing", "current", "xplory"),
            ("current", "missing", "xplory-chromium"),
            ("current", "current", ""),
        ]:
            result = self.plan(server, browser)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, f"pending={expected}\n")

    def test_a_conflict_or_an_unknown_registry_failure_stops_both_images(self):
        for state in ["denied", "different"]:
            result = self.plan("missing", state)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
