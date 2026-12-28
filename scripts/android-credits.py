#!/usr/bin/env python3
"""Verify or refresh Android's complete resolved runtime/test notices.

Uses Gradle to resolve the three locked classpaths without building app code.
License declarations come from POMs (including parent POMs); embedded notices
are copied byte-for-byte from AAR/JAR files, including their nested JARs.
Content-addressed text paths keep extracted release archives portable; the
inventory retains each original POM filename and embedded notice location.
"""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]
NAMESPACE = {"p": "http://maven.apache.org/POM/4.0.0"}
LEGAL = re.compile(r"(?i)^(licen[cs]es?|notice|copying|copyright|al2\.0|lgpl2\.1)(?:$|[-_.])")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def json_bytes(data):
    return (json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()


def content_file(generated, category, data):
    digest = sha256(data)
    path = Path("licenses/android") / category / (digest + ".txt")
    if path in generated and generated[path] != data:
        raise ValueError(f"Conflicting Android upstream bytes for {digest}")
    generated[path] = data
    return {"path": path.as_posix(), "sha256": digest}


def resolve(destination, write_locks=False):
    env = dict(os.environ, CINLUM_DEPENDENCY_INVENTORY=str(destination))
    wrapper = "gradlew.bat" if os.name == "nt" else "./gradlew"
    command = [wrapper, "--no-daemon", "--console=plain", "-I", "../../scripts/android-dependencies.init.gradle",
               ":app:cinlumDependencyInventory"]
    if write_locks:
        # The notice inventory only resolves runtime classpaths. Regenerate
        # compile and lint configurations too, or Gradle will pin two versions.
        command.extend([":app:dependencies", "--write-locks"])
    subprocess.check_call(command, cwd=ROOT / "apps/android", env=env)


def embedded_notices(archive, prefix=""):
    found = {}
    with zipfile.ZipFile(archive) as source:
        for entry in source.infolist():
            path = PurePosixPath(entry.filename)
            if entry.is_dir():
                continue
            if path.is_absolute() or ".." in path.parts:
                raise ValueError(f"Unsafe path in dependency archive: {entry.filename}")
            if LEGAL.match(path.name) and not path.name.endswith((".class", ".dex")):
                data = source.read(entry)
                if data.strip() and b"\x00" not in data:
                    found[prefix + entry.filename] = data
            elif entry.filename.endswith(".jar"):
                found.update(embedded_notices(io.BytesIO(source.read(entry)), prefix + entry.filename + "/"))
    return found


def standard_text(name, url):
    value = (name + " " + url).lower()
    if "apache" in value:
        return "Apache-2.0"
    if "lgpl" in value or "lesser" in value:
        return "LGPL-2.1-or-later"
    if "eclipse" in value:
        return "EPL-1.0"
    if "bsd" in value:
        return "BSD-3-Clause"
    if name == "MIT":
        return "MIT"
    raise ValueError(f"Unmapped Android license: {name} ({url})")


def generate(raw):
    overrides = json.loads((ROOT / "licenses/android-overrides.json").read_text(encoding="utf-8"))
    generated = {}
    packages = []
    for package in sorted(raw, key=lambda p: (p["group"], p["name"], p["version"])):
        identity = ":".join(package[key] for key in ("group", "name", "version"))
        declarations = []
        metadata_files = []
        homepage = None
        for index, pom_path in enumerate(package["poms"]):
            pom = Path(pom_path)
            data = pom.read_bytes()
            tree = ET.fromstring(data)
            # Preserve exact upstream declarations as documentation, not as
            # extra build projects for GitHub's dependency-manifest scanner.
            # Index 0 is the primary POM; parents retain their traversal order.
            metadata_files.append({**content_file(generated, "poms", data),
                                   "source_filename": pom.name, "parent_index": index})
            homepage = homepage or tree.findtext("p:url", namespaces=NAMESPACE)
            if not declarations:
                declarations = [{"name": item.findtext("p:name", namespaces=NAMESPACE) or "",
                                 "url": item.findtext("p:url", namespaces=NAMESPACE) or ""}
                                for item in tree.findall("p:licenses/p:license", NAMESPACE)]
        override = overrides.get(identity)
        if not declarations and override:
            declarations = override["licenses"]
        if not declarations:
            raise ValueError(f"No declared Android license for {identity}; preserve an upstream declaration")
        notices = []
        artifacts = []
        for filename in sorted(package["artifacts"], key=lambda value: Path(value).name):
            artifact = Path(filename)
            artifacts.append({"filename": artifact.name, "sha256": sha256(artifact.read_bytes())})
            for name, data in sorted(embedded_notices(artifact).items()):
                notices.append({**content_file(generated, "notices", data),
                                "artifact_filename": artifact.name, "archive_entry": name})
        for declaration in declarations:
            license_id = standard_text(declaration["name"], declaration["url"])
            path = Path("licenses/standard") / (license_id + ".txt")
            data = (ROOT / path).read_bytes()
            notices.append({"path": path.as_posix(), "sha256": sha256(data)})
        if override:
            for item in override.get("notices", []):
                data = (ROOT / item["path"]).read_bytes()
                if sha256(data) != item["sha256"]:
                    raise ValueError(f"Changed upstream Android notice: {item['path']}")
                notices.append(item)
        packages.append({
            "id": identity, "group": package["group"], "name": package["name"], "version": package["version"],
            "homepage": homepage, "licenses": declarations, "scopes": package["scopes"],
            "artifacts": sorted(artifacts, key=lambda a: a["filename"]), "notices": notices,
            "source_metadata": metadata_files,
        })
    generated[Path("licenses/android-dependencies.json")] = json_bytes({
        "format_version": 1,
        "scope": "releaseRuntimeClasspath, debugUnitTestRuntimeClasspath, debugAndroidTestRuntimeClasspath; test-only components are not included in release APKs.",
        "packages": packages,
    })
    return generated, len(packages)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    parser.add_argument("--write-locks", action="store_true", help="Refresh Gradle locks with --write")
    parser.add_argument("--resolved", type=Path, help="Use an already exported temporary Gradle inventory")
    args = parser.parse_args()
    if args.write_locks and args.resolved:
        parser.error("--write-locks cannot refresh Gradle locks with --resolved")
    if args.write_locks and not args.write:
        parser.error("--write-locks requires --write")
    with tempfile.TemporaryDirectory(prefix="cinlum-android-credits-") as temporary:
        resolved = args.resolved or Path(temporary) / "resolved.json"
        if not args.resolved:
            resolve(resolved, args.write_locks)
        generated, count = generate(json.loads(resolved.read_text(encoding="utf-8")))
    if args.write:
        destination = ROOT / "licenses/android"
        if destination.exists():
            shutil.rmtree(destination)
        for relative, data in generated.items():
            path = ROOT / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    else:
        stale = [p.as_posix() for p, data in generated.items() if not (ROOT / p).is_file() or (ROOT / p).read_bytes() != data]
        expected = {p for p in generated if p.parts[:2] == ("licenses", "android")}
        actual = {p.relative_to(ROOT) for p in (ROOT / "licenses/android").rglob("*") if p.is_file()}
        stale.extend(p.as_posix() for p in actual - expected)
        if stale:
            raise ValueError("Android credits are stale; run python3 scripts/android-credits.py --write:\n  " + "\n  ".join(sorted(set(stale))[:20]))
    print(f"Verified credits for {count} resolved Android runtime/test dependencies.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
