import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("reviewed.sh")
FAKE_GH = """#!/usr/bin/env python3
import os
import re
import subprocess
import sys

args = sys.argv[1:]
if not args or args[0] != "api":
    sys.exit(2)
endpoint = args[1]
expression = args[args.index("--jq") + 1] if "--jq" in args else None
fixtures = os.environ["FAKE_GH_FIXTURES"]
if re.search(r"/commits/[0-9a-f]+/pulls$", endpoint):
    name = "pulls"
elif re.search(r"/commits/[0-9a-f]+$", endpoint):
    name = "commit"
elif re.search(r"/actions/workflows/ci\\.yml/runs\\?", endpoint):
    name = "runs"
elif re.search(r"/actions/runs/[0-9]+/jobs\\?", endpoint):
    name = "jobs"
else:
    print(f"unexpected endpoint: {endpoint}", file=sys.stderr)
    sys.exit(2)
error = os.path.join(fixtures, name + ".error")
if os.path.exists(error):
    with open(error) as source:
        sys.stderr.write(source.read())
    sys.exit(1)
with open(os.path.join(fixtures, name + ".json"), "rb") as source:
    body = source.read()
if expression is None:
    sys.stdout.buffer.write(body)
    sys.exit(0)
result = subprocess.run(
    ["jq", "-r", expression], input=body, capture_output=True
)
sys.stderr.buffer.write(result.stderr)
sys.stdout.buffer.write(result.stdout)
sys.exit(result.returncode)
"""


def run(command, cwd, env=None, stdin=None):
    result = subprocess.run(command, cwd=cwd, env=env, input=stdin, capture_output=True)
    if result.returncode != 0:
        raise RuntimeError(
            f"{command}: {result.stderr.decode(errors='replace')}"
        )
    return result.stdout.decode().strip()


class Repository:
    def __init__(self, root, object_format):
        self.root = root
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": str(root),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_AUTHOR_NAME": "Review",
            "GIT_AUTHOR_EMAIL": "review@example.com",
            "GIT_COMMITTER_NAME": "Review",
            "GIT_COMMITTER_EMAIL": "review@example.com",
            "GIT_AUTHOR_DATE": "2026-12-31T12:00:00Z",
            "GIT_COMMITTER_DATE": "2026-12-31T12:00:00Z",
        }
        self.repo = root / "repo"
        self.repo.mkdir()
        self.git("init", "-q", "--object-format", object_format, ".")
        self.other_tree = self.tree({"file": b"other\n"})
        self.base = self.commit(self.other_tree, message="base")
        self.reviewed_tree = self.tree({"file": b"reviewed\n"})
        self.branch = self.commit(
            self.reviewed_tree, parent=self.base, message="branch"
        )
        self.squash = self.commit(
            self.reviewed_tree, parent=self.base, message="squash"
        )
        self.other = self.commit(
            self.other_tree, parent=self.base, message="other"
        )
        self.set_ref("refs/remotes/origin/main", self.squash)
        self.set_ref("refs/heads/release", self.squash)
        self.git("symbolic-ref", "HEAD", "refs/heads/release")

    def git(self, *args, stdin=None):
        return run(["git", *args], self.repo, env=self.env, stdin=stdin)

    def set_ref(self, name, commit):
        self.git("update-ref", name, commit)

    def tree(self, files):
        lines = []
        for name, content in files.items():
            blob = self.git("hash-object", "-w", "--stdin", stdin=content)
            lines.append(f"100644 blob {blob}\t{name}\n")
        return self.git("mktree", stdin="".join(lines).encode())

    def commit(self, tree, parent=None, message="commit"):
        args = ["commit-tree", tree]
        if parent is not None:
            args += ["-p", parent]
        args += ["-m", message]
        return self.git(*args)

    def head_tree(self):
        return self.git("rev-parse", "HEAD^{tree}")


class ReviewedTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        fake = self.bin / "gh"
        fake.write_text(FAKE_GH)
        fake.chmod(0o755)
        self.fixtures = self.root / "fixtures"
        self.fixtures.mkdir()

    def repository(self, object_format="sha1"):
        directory = Path(tempfile.mkdtemp(prefix=f"{object_format}-", dir=self.root))
        try:
            return Repository(directory, object_format)
        except RuntimeError as error:
            if object_format == "sha256" and "unknown option" in str(error):
                self.skipTest("git does not support SHA-256 repositories")
            raise

    def fixtures_for(self, repository):
        return {
            "pulls": [
                {
                    "base": {"ref": "main"},
                    "merged_at": "2026-12-31T12:00:00Z",
                    "merge_commit_sha": repository.squash,
                    "head": {"sha": repository.branch},
                }
            ],
            "commit": {"commit": {"tree": {"sha": repository.reviewed_tree}}},
            "runs": {
                "workflow_runs": [
                    {
                        "id": 123,
                        "head_sha": repository.branch,
                        "event": "pull_request",
                        "conclusion": "success",
                    }
                ]
            },
            "jobs": {
                "jobs": [
                    {"name": "check", "conclusion": "success"},
                    {"name": "audit", "conclusion": "success"},
                    {"name": "images", "conclusion": "success"},
                ]
            },
        }

    def stage(self, fixtures, repository):
        for name, value in fixtures.items():
            path = self.fixtures / f"{name}.json"
            error = self.fixtures / f"{name}.error"
            if isinstance(value, Exception):
                error.write_text(str(value))
                path.unlink(missing_ok=True)
            elif isinstance(value, str):
                path.write_text(value)
                error.unlink(missing_ok=True)
            else:
                path.write_text(json.dumps(value))
                error.unlink(missing_ok=True)

    def run_reviewed(self, repository, fixtures):
        self.stage(fixtures, repository)
        env = {
            **repository.env,
            "PATH": str(self.bin) + os.pathsep + os.environ["PATH"],
            "FAKE_GH_FIXTURES": str(self.fixtures),
            "GITHUB_REPOSITORY": "owner/repository",
        }
        return subprocess.run(
            ["bash", str(SCRIPT)],
            cwd=repository.repo,
            env=env,
            capture_output=True,
            text=True,
        )

    def assert_refused(self, repository, fixtures, diagnostic):
        result = self.run_reviewed(repository, fixtures)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(diagnostic, result.stderr)

    def test_a_merged_pull_request_with_the_same_tree_is_eligible(self):
        for object_format in ["sha1", "sha256"]:
            with self.subTest(object_format=object_format):
                repository = self.repository(object_format)
                self.assertNotEqual(repository.branch, repository.squash)
                self.assertEqual(repository.head_tree(), repository.reviewed_tree)
                result = self.run_reviewed(
                    repository, self.fixtures_for(repository)
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(
                    "Release tree verified against CI run 123", result.stdout
                )

    def test_the_commit_must_be_an_ancestor_of_main(self):
        repository = self.repository()
        repository.set_ref("refs/remotes/origin/main", repository.base)
        self.assert_refused(
            repository,
            self.fixtures_for(repository),
            "Only a revision from main can be published",
        )

    def test_only_a_merged_pull_request_into_main_counts(self):
        for change in [
            lambda pr: pr.update(base={"ref": "develop"}),
            lambda pr: pr.update(merged_at=None),
            lambda pr: pr.update(merge_commit_sha="0" * len(repository.squash)),
        ]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            change(fixtures["pulls"][0])
            self.assert_refused(
                repository,
                fixtures,
                "Expected the release commit to be a pull request merged into main",
            )

    def test_the_reviewed_head_must_be_a_same_length_hex_commit(self):
        for head in ["", "not-hex", "A" * 40, "a" * 39, "a" * 64]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            fixtures["pulls"][0]["head"]["sha"] = head
            self.assert_refused(
                repository,
                fixtures,
                "Expected the release commit to be a pull request merged into main",
            )

    def test_every_tree_must_match_the_reviewed_tree(self):
        repository = self.repository()
        fixtures = self.fixtures_for(repository)
        fixtures["commit"]["commit"]["tree"]["sha"] = repository.other_tree
        self.assert_refused(
            repository,
            fixtures,
            "The release differs from the reviewed tree",
        )

    def test_the_reviewed_tree_must_be_a_same_length_hex_tree(self):
        repository = self.repository()
        fixtures = self.fixtures_for(repository)
        fixtures["commit"]["commit"]["tree"]["sha"] = "malformed"
        self.assert_refused(
            repository,
            fixtures,
            "The reviewed pull request head has no valid tree",
        )

    def test_the_latest_pull_request_run_must_have_succeeded(self):
        for conclusion in ["failure", "cancelled", "in_progress"]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            fixtures["runs"]["workflow_runs"] = [
                {
                    "id": 124,
                    "head_sha": repository.branch,
                    "event": "pull_request",
                    "conclusion": conclusion,
                },
                *fixtures["runs"]["workflow_runs"],
            ]
            self.assert_refused(
                repository,
                fixtures,
                "The latest pull request CI run must have succeeded",
            )

    def test_the_run_must_belong_to_the_reviewed_head(self):
        repository = self.repository()
        fixtures = self.fixtures_for(repository)
        fixtures["runs"]["workflow_runs"][0]["head_sha"] = repository.other
        self.assert_refused(
            repository,
            fixtures,
            "The latest pull request CI run must have succeeded",
        )

    def test_all_three_jobs_must_have_succeeded(self):
        for jobs, diagnostic in [
            (
                [
                    {"name": "check", "conclusion": "success"},
                    {"name": "audit", "conclusion": "success"},
                ],
                "must pass check, audit and images",
            ),
            (
                [
                    {"name": "check", "conclusion": "success"},
                    {"name": "audit", "conclusion": "success"},
                    {"name": "images", "conclusion": "failure"},
                ],
                "must pass check, audit and images",
            ),
        ]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            fixtures["jobs"] = {"jobs": jobs}
            self.assert_refused(repository, fixtures, diagnostic)

    def test_an_api_error_is_reported(self):
        for name, diagnostic in [
            ("pulls", "Could not read the pull request merged as the release commit"),
            ("commit", "Could not read the tree of the reviewed pull request head"),
            ("runs", "Could not read the pull request CI run"),
            ("jobs", "Could not read the jobs of the pull request CI run"),
        ]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            fixtures[name] = RuntimeError("api failed\n")
            self.assert_refused(repository, fixtures, diagnostic)

    def test_malformed_responses_fail_closed(self):
        for name, value, diagnostic in [
            (
                "pulls",
                "{",
                "Could not read the pull request merged as the release commit",
            ),
            ("jobs", '{"jobs":null}', "Could not read the jobs of the pull request CI run"),
            ("runs", '{"workflow_runs":null}', "Could not read the pull request CI run"),
            (
                "commit",
                '{"commit":{}}',
                "The reviewed pull request head has no valid tree",
            ),
        ]:
            repository = self.repository()
            fixtures = self.fixtures_for(repository)
            fixtures[name] = value
            self.assert_refused(repository, fixtures, diagnostic)


if __name__ == "__main__":
    unittest.main()
