import re
import sys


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


if __name__ == "__main__":
    print(f"version={image_tag(sys.argv[1])}")
