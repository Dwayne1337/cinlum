"""Build the desktop binary and return the executable reported by this Cargo run."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


def executable(messages, filename):
    paths = []
    for line in messages:
        message = json.loads(line)
        if message.get("reason") != "compiler-artifact":
            continue
        target = message["target"]
        if target["name"] == "cinlum" and "bin" in target["kind"] and message.get("executable"):
            paths.append(Path(message["executable"]))
    if len(paths) != 1 or not paths[0].is_absolute() or paths[0].name != filename or not paths[0].is_file():
        raise ValueError(f"Expected exactly one Cargo executable artifact for {filename}")
    return paths[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile")
    parser.add_argument("--windows", action="store_true")
    args = parser.parse_args()
    # Keep workspace feature unification aligned with CI. Cargo renders
    # diagnostics on stderr while emitting only build messages on stdout.
    build = subprocess.run(
        ["cargo", "build", "--workspace", "--bin", "cinlum", "--profile", args.profile,
         *(["--features", "cinlum-desktop/release-test"] if os.getenv("CINLUM_RELEASE_TEST") == "1" else []),
         "--locked", "--message-format=json-render-diagnostics"], stdout=subprocess.PIPE,
    )
    if build.returncode:
        return build.returncode
    path = executable(build.stdout.splitlines(), "cinlum.exe" if args.windows else "cinlum")
    # ASCII JSON keeps non-ASCII Windows paths intact across console code pages.
    print(json.dumps(str(path)) if args.windows else path)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError) as error:
        sys.exit(str(error))
