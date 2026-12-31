import argparse
from pathlib import Path
import re
import tomllib


NUMBER = r"(?:0|[1-9][0-9]*)"
PRERELEASE = rf"(?:{NUMBER}|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
TAG = re.compile(
    rf"v({NUMBER}\.{NUMBER}\.{NUMBER}"
    rf"(?:-{PRERELEASE}(?:\.{PRERELEASE})*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?)"
)


def image_tag(tag):
    match = TAG.fullmatch(tag)
    if not match or len(tag) > 129:
        raise ValueError("expected v-prefixed SemVer fitting a 128-character image tag")
    return match[1].replace("+", "_")


def workspace_version():
    return tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]


def release_files(current, version):
    tag = image_tag("v" + version)
    previous = image_tag("v" + current)
    files = {}

    def replace(path, before, after):
        contents = files.get(path, path.read_text())
        if contents.count(before) != 1:
            raise ValueError(f"{path}: expected exactly one {before!r}")
        files[path] = contents.replace(before, after)

    old = f'\nversion = "{current}"\n'
    new = f'\nversion = "{version}"\n'
    replace(Path("Cargo.toml"), old, new)
    for manifest in Path("crates").glob("*/Cargo.toml"):
        package = tomllib.loads(manifest.read_text())["package"]
        if package["version"] != {"workspace": True}:
            raise ValueError(f"{manifest}: inherit the workspace version")
        name = f'\nname = "{package["name"]}"'
        replace(Path("Cargo.lock"), name + old, name + new)
    for role in ("server", "migrate", "chromium"):
        image = "xplory-chromium" if role == "chromium" else "xplory"
        prefix = f"Image=ghcr.io/aboglioli/{image}:"
        replace(Path(f"deploy/quadlets/xplory-{role}.container"), prefix + previous + "\n", prefix + tag + "\n")
    return files


def check(tag=None):
    current = workspace_version()
    if tag is not None and tag != "v" + current:
        raise ValueError(f"release tag must match workspace version v{current}")
    release_files(current, current)
    return image_tag("v" + current)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--set", metavar="VERSION")
    action.add_argument("--tag")
    args = parser.parse_args()
    if args.set is not None:
        for path, text in release_files(workspace_version(), args.set).items():
            path.write_text(text)
    version = check(args.tag)
    print(f"version={version}" if args.tag else version)
