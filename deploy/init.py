import argparse
import os
from pathlib import Path
import secrets
import sys


def initialize(directory):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    password = secrets.token_hex(32)
    files = {
        "postgres.env": f"POSTGRES_PASSWORD={password}",
        "database.env": f"XPLORY_DATABASE_URL=postgres://xplory:{password}@127.0.0.1:5432/xplory",
        "searxng.env": f"SEARXNG_SECRET={secrets.token_hex(32)}",
    }
    for name in [*files, "xplory.env"]:
        if (directory / name).exists():
            sys.exit(f"{directory / name} already exists; keep existing credentials when upgrading")
    for name, value in files.items():
        fd = os.open(directory / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as output:
            print(value, file=output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Generate private credentials for a new xplory installation")
    parser.add_argument("directory", nargs="?", type=Path, default=Path.home() / ".config/xplory")
    initialize(parser.parse_args().directory)
