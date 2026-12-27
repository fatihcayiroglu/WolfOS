#!/usr/bin/env python3
"""Fetch the pinned Limine binary release, refusing any other content.

The commit id addresses the content, so it does not matter which listed
server delivered it. A dropped transfer is retried; a server without the
pinned commit is skipped. Nothing is left behind unless the id matches.
"""
import argparse
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path


def git(*args, timeout=None):
    return subprocess.run(["git", *args], timeout=timeout, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


def fetch(commit, repos, destination, attempts=3, pause=5, timeout=180, run=git):
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("the pin must be a full lowercase commit id")
    if not repos:
        raise ValueError("no source repository")
    destination = Path(destination)
    if destination.exists():
        raise ValueError(f"{destination} already exists")
    staging = destination.with_name(destination.name + ".partial")
    for attempt in range(attempts):
        for repo in repos:
            shutil.rmtree(staging, ignore_errors=True)
            try:
                steps = [("init", "-q", str(staging)),
                         ("-C", str(staging), "fetch", "-q", "--depth=1", repo, commit),
                         ("-C", str(staging), "checkout", "-q", "--detach", commit),
                         ("-C", str(staging), "rev-parse", "HEAD")]
                for step in steps:
                    result = run(*step, timeout=timeout)
                    if result.returncode:
                        raise OSError(result.stdout.strip())
                if result.stdout.strip() != commit:
                    raise OSError(f"got {result.stdout.strip()!r}, not the pin")
            except (OSError, subprocess.TimeoutExpired) as error:
                print(f"limine: {repo}: {error}", file=sys.stderr, flush=True)
                continue
            staging.rename(destination)
            print(f"limine: {commit} from {repo}", flush=True)
            return repo
        if attempt + 1 < attempts:
            time.sleep(pause * (attempt + 1))
    shutil.rmtree(staging, ignore_errors=True)
    raise OSError("no source delivered the pinned Limine commit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("commit")
    parser.add_argument("destination")
    parser.add_argument("repos", nargs="+")
    args = parser.parse_args()
    try:
        fetch(args.commit, args.repos, args.destination)
    except (OSError, ValueError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
