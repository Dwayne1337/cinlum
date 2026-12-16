#!/usr/bin/env python3
"""Maintain the complete locked Rust dependency credits and verbatim notices.

No third-party Python modules are needed. Cargo downloads the exact sources in
Cargo.lock; nothing is built. Missing upstream notices must be recovered and
recorded in licenses/upstream-sources.json before this check can pass.
"""

import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
LICENSES = ROOT / "licenses"
LEGAL_NAME = re.compile(
    r"(?i)^(licen[cs]es?|copying|copyright|notice|authors|third[_-]party[_-]notices)(?:$|[-_.])"
)
LEGAL_DIR = re.compile(r"(?i)^(licen[cs]es?|legal|notices)$")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def json_bytes(value):
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()


def source_notices(package_root):
    result = {}
    # Windows Path ordering folds case. Sort the original component strings so
    # notice arrays and each package's first-notice link match on every host.
    for candidate in sorted(package_root.rglob("*"), key=lambda path: path.relative_to(package_root).parts):
        relative = candidate.relative_to(package_root)
        if any(part in (".git", "target", "node_modules") for part in relative.parts):
            continue
        if not candidate.is_file() or candidate.is_symlink():
            continue
        in_legal_dir = any(LEGAL_DIR.match(part) for part in relative.parts[:-1])
        if LEGAL_NAME.match(candidate.name) or in_legal_dir:
            content = candidate.read_bytes()
            # A legal directory must contain texts, not a copied binary payload.
            if b"\x00" in content:
                continue
            if content.strip():
                result[relative.as_posix()] = content
    return result


def read_overrides():
    entries = json.loads((LICENSES / "upstream-sources.json").read_text(encoding="utf-8"))
    result = {}
    for entry in entries:
        if "error" in entry or not entry.get("files"):
            raise ValueError(f"Unresolved upstream notice: {entry['package']}")
        result[entry["package"]] = entry
        for item in entry["files"]:
            path = ROOT / item["path"]
            if not path.resolve().is_relative_to(LICENSES.resolve()):
                raise ValueError("An upstream notice escaped the licenses directory")
            if sha256(path.read_bytes()) != item["sha256"]:
                raise ValueError(f"Changed upstream notice: {item['path']}")
    return result


def cargo_metadata():
    return json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--features", "cinlum-desktop/release-test", "--format-version", "1"], cwd=ROOT, text=True, encoding="utf-8"
    ))


def generate(metadata=None):
    verify_static_inputs()
    # Cargo's registry cache and cargo vendor expose different metadata files.
    # The lockfile is the same in a checkout and its matching source archive.
    with (ROOT / "Cargo.lock").open("rb") as handle:
        locked = tomllib.load(handle)
    checksums = {
        (package["name"], package["version"], package.get("source")): package.get("checksum")
        for package in locked["package"]
    }
    if metadata is None:
        metadata = cargo_metadata()
    workspace = set(metadata["workspace_members"])
    overrides = read_overrides()
    generated = {}
    packages = []
    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"], p["id"])):
        if package["id"] in workspace:
            continue
        if not package.get("license"):
            raise ValueError(f"Dependency has no declared license: {package['name']}")
        ident = package["name"] + "-" + package["version"]
        package_root = Path(package["manifest_path"]).parent
        notices = source_notices(package_root)
        external_notices = []
        if ident in overrides:
            external_notices = overrides[ident]["files"]
        if not notices and not external_notices:
            raise ValueError(f"No verbatim license text for {ident}; recover its upstream notice")
        notice_paths = []
        for relative, content in notices.items():
            path = Path("licenses/rust") / ident / relative
            generated[path] = content
            notice_paths.append({"path": path.as_posix(), "sha256": sha256(content)})
        for item in external_notices:
            notice_paths.append({"path": item["path"], "sha256": item["sha256"], "source": item["source"]})
        key = (package["name"], package["version"], package["source"])
        if key not in checksums:
            raise ValueError(f"Resolved dependency is missing from Cargo.lock: {ident}")
        checksum = checksums[key]
        packages.append({
            "name": package["name"], "version": package["version"],
            "license": package["license"], "authors": package.get("authors", []),
            "source": package["source"], "source_checksum": checksum,
            "repository": package.get("repository"), "homepage": package.get("homepage"),
            "notices": notice_paths,
        })
    generated[Path("licenses/rust-dependencies.json")] = json_bytes({
        "format_version": 1,
        "scope": "All non-workspace packages resolved by cargo metadata --locked; includes platform, build and test dependencies.",
        "packages": packages,
    })
    header = (LICENSES / "credits-header.md").read_text(encoding="utf-8").rstrip()
    rows = [header, "", "## Complete Rust dependency inventory", "",
            f"This build resolves **{len(packages)} third-party Rust packages**. The list includes",
            "platform-specific, build, and test dependencies; an individual binary uses a subset.",
            "Versions and declared license expressions come from the locked source manifests.",
            "Multiple license choices remain choices; this list does not relicense dependencies.", "",
            "<details>", "<summary>All locked Rust packages and their licenses</summary>", "",
            "| Package | Version | Upstream license | Notices |", "| --- | --- | --- | --- |"]
    for p in packages:
        url = p["repository"] or p["homepage"] or f"https://crates.io/crates/{p['name']}/{p['version']}"
        notice = p["notices"][0]["path"]
        rows.append(f"| [{p['name']}]({url}) | {p['version']} | {p['license']} | [Texts]({notice}) |")
    rows.extend(["", "</details>", "", "The machine-readable inventory, including every copied notice and its SHA-256,",
                 "is [licenses/rust-dependencies.json](licenses/rust-dependencies.json).",
                 "Run `python3 scripts/credits.py --write` after changing dependencies; CI runs",
                 "`python3 scripts/credits.py --check` and rejects stale credits or altered notices.", ""])
    append_platform_credits(rows)
    generated[Path("CREDITS.md")] = "\n".join(rows).encode()
    return generated, len(packages)


def mpvkit_revision(project):
    """Read the plain block mappings used by XcodeGen, without requiring PyYAML."""
    lines = [line.rstrip() for line in project.splitlines()
             if line.strip() and not line.lstrip().startswith("#")]
    for key in ("packages", "MPVKit", "revision"):
        # Only direct children can define this key. Reject duplicate mappings
        # or unsupported syntax instead of falling back to a text search.
        indent = min((len(line) - len(line.lstrip()) for line in lines), default=0)
        children = [i for i, line in enumerate(lines) if len(line) - len(line.lstrip()) == indent]
        matches = []
        for i in children:
            name, separator, value = lines[i].partition(":")
            if separator and name.strip() in (key, f'"{key}"', f"'{key}'"):
                matches.append((i, value.strip()))
        if len(matches) != 1:
            return None
        start, value = matches[0]
        if key == "revision":
            match = re.fullmatch(r"""(["']?)([0-9a-f]{40})\1(?:\s+#.*)?""", value)
            return match[2] if match else None
        if value and not value.startswith("#"):
            return None
        end = next((i for i in children if i > start), len(lines))
        lines = lines[start + 1:end]


def ffmpeg_revision(script):
    tree = ast.parse(script)
    assignments = [node for node in tree.body if isinstance(node, ast.Assign)
                   and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name)
                   and node.targets[0].id == "REVISION"]
    if len(assignments) == 1 and isinstance(assignments[0].value, ast.Constant):
        return assignments[0].value.value
    return None


def verify_static_inputs():
    for manifest_name in ("asset-sources.json", "standard/sources.json", "rust-std/source.json", "tooling/sources.json"):
        path = LICENSES / manifest_name
        manifest = json.loads(path.read_text(encoding="utf-8"))
        for item in manifest["files"]:
            source = ROOT / item["path"]
            if not source.resolve().is_relative_to(ROOT):
                raise ValueError(f"Invalid notice input: {item['path']}")
            if sha256(source.read_bytes()) != item["sha256"]:
                raise ValueError(f"Changed notice/source input: {item['path']}; update its provenance manifest")
        if manifest_name == "rust-std/source.json":
            toolchain = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
            if toolchain.get("toolchain", {}).get("channel") != manifest["rust_version"]:
                raise ValueError("Refresh the Rust standard-library notices for the pinned toolchain")
    verify_android_inputs()
    verify_apple_inputs()


def verify_apple_inputs():
    path = LICENSES / "apple/dependencies.json"
    manifest = json.loads(path.read_text(encoding="utf-8"))
    if mpvkit_revision((ROOT / "apps/apple/project.yml").read_text(encoding="utf-8")) != manifest["mpvkit_revision"]:
        raise ValueError("MPVKit pin changed; refresh Apple provenance and notices")
    if ffmpeg_revision((ROOT / "scripts/apple-codecs.py").read_text(encoding="utf-8")) != manifest["ffmpeg_revision"]:
        raise ValueError("FFmpeg pin changed; refresh Apple provenance and notices")
    files = manifest.get("files")
    if not isinstance(files, list) or not files:
        raise ValueError("Missing Apple notice inventory")
    # Match the entire archive, including the package recipe. Only read files
    # found here, and require exactly one manifest entry for each one.
    archived = {item.relative_to(ROOT).as_posix(): item for item in path.parent.iterdir() if item != path}
    for entry in files:
        relative = entry.get("path") if isinstance(entry, dict) else None
        source = archived.pop(relative, None) if isinstance(relative, str) else None
        if (source is None or source.is_symlink() or not source.is_file()
                or sha256(source.read_bytes()) != entry.get("sha256")):
            raise ValueError(f"Missing, duplicate or changed Apple notice: {relative}")
    if archived:
        raise ValueError(f"Unlisted Apple notice: {min(archived)}")


def verify_android_inputs():
    inventory = LICENSES / "android-dependencies.json"
    if not inventory.is_file():
        raise ValueError("Missing Android dependency inventory")
    packages = json.loads(inventory.read_text(encoding="utf-8")).get("packages")
    if not isinstance(packages, list) or not packages:
        raise ValueError("Invalid Android dependency inventory")
    for package in packages:
        for field in ("notices", "source_metadata"):
            entries = package.get(field)
            if not isinstance(entries, list):
                raise ValueError(f"Invalid Android {field} inventory")
            for entry in entries:
                relative = entry.get("path")
                if not isinstance(relative, str) or not relative.startswith("licenses/"):
                    raise ValueError(f"Invalid Android {field} path")
                source = ROOT / relative
                if (not source.resolve().is_relative_to(LICENSES.resolve()) or not source.is_file()
                        or sha256(source.read_bytes()) != entry.get("sha256")):
                    raise ValueError(f"Missing or changed Android {field} input: {relative}")


def append_platform_credits(rows):
    actions = set()
    for workflow in (ROOT / ".github/workflows").glob("*.yml"):
        actions.update(re.findall(
            r"(?m)^\s*(?:-\s*)?uses:\s*([A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+)@([a-f0-9]{40})", workflow.read_text(encoding="utf-8")
        ))
    if actions:
        rows.extend(["## GitHub Actions used by CI and releases", "",
                     "The workflow files pin these build tools to immutable revisions.",
                     "Their original repositories provide their source, license, and attribution.", "",
                     "| Action | Pinned source |", "| --- | --- |"])
        for action, revision in sorted(actions):
            parts = action.split("/")
            repository = "/".join(parts[:2])
            suffix = "/" + "/".join(parts[2:]) if len(parts) > 2 else ""
            url = f"https://github.com/{repository}/tree/{revision}{suffix}"
            rows.append(f"| `{action}` | [{revision[:12]}]({url}) |")
        rows.append("")
    path = LICENSES / "android-dependencies.json"
    if path.exists():
        android = json.loads(path.read_text(encoding="utf-8"))["packages"]
        rows.extend(["## Complete Android dependency inventory", "",
                     f"The locked runtime and test graphs resolve **{len(android)} Android components**.",
                     "A `runtime` row is part of the release classpath; `tests` marks a test-only component.",
                     "POM license declarations and embedded JAR/AAR notices are preserved under `licenses/android/`.", "",
                     "<details>", "<summary>All resolved Android packages and their licenses</summary>", "",
                     "| Package | Version | Declared licenses | Scope |", "| --- | --- | --- | --- |"])
        for package in android:
            identity = package["group"] + ":" + package["name"]
            licenses = "; ".join(item["name"] for item in package["licenses"])
            scope = "runtime" if "releaseRuntimeClasspath" in package["scopes"] else "tests"
            rows.append(f"| `{identity}` | {package['version']} | {licenses} | {scope} |")
        rows.extend(["", "</details>", "", "Refresh with `python3 scripts/android-credits.py --write --write-locks`, then",
                     "`python3 scripts/credits.py --write`. Android CI independently resolves the locked",
                     "graph and verifies the notices with `python3 scripts/android-credits.py --check`.", ""])
    path = LICENSES / "apple/dependencies.json"
    if path.exists():
        apple = json.loads(path.read_text(encoding="utf-8"))
        rows.extend(["## Apple media framework inputs", "",
                     "The pinned MPVKit iOS product resolves these binary framework archives. Their",
                     "checksums and immutable build-recipe revisions are recorded in",
                     "[licenses/apple/dependencies.json](licenses/apple/dependencies.json). This record",
                     "does not certify a complete corresponding-source bundle for the prebuilt frameworks.",
                     "**GitHub Releases currently publish desktop and Android artifacts; Apple targets are",
                     "built and tested in CI, with public Apple binary distribution deferred until the",
                     "framework source and relink inputs have been verified.**", "",
                     "| Framework | Upstream build release | Build source |", "| --- | --- | --- |"])
        for framework in apple["frameworks"]:
            rows.append(f"| {framework['framework']} | {framework['build_release']} | [Pinned recipe]({framework['build_source']}) |")
        rows.append("")


def check(generated):
    problems = []
    for path, content in generated.items():
        actual = ROOT / path
        if not actual.is_file() or actual.read_bytes() != content:
            problems.append(path.as_posix())
    expected_rust = {p for p in generated if p.parts[:2] == ("licenses", "rust")}
    actual_rust = {p.relative_to(ROOT) for p in (LICENSES / "rust").rglob("*") if p.is_file()}
    problems.extend(p.as_posix() for p in actual_rust - expected_rust)
    if problems:
        raise ValueError("Credits are out of date; run python3 scripts/credits.py --write:\n  " + "\n  ".join(sorted(set(problems))[:30]))


PROJECT_FILES = ("LICENSE", "COPYRIGHT", "CREDITS.md", "THIRD_PARTY_NOTICES.md", "TRADEMARKS.md")
VELORRA_FILES = ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md")


def velorra_root(metadata):
    packages = [package for package in metadata["packages"] if package["name"] == "velorra"]
    if len(packages) != 1:
        raise ValueError("Expected exactly one resolved Velorra dependency for packaging")
    source = Path(packages[0]["manifest_path"]).resolve().parent
    for name in VELORRA_FILES:
        if not (source / name).is_file():
            raise ValueError(f"Missing required Velorra notice: {source / name}")
    if not (source / "licenses").is_dir():
        raise ValueError(f"Missing required Velorra license directory: {source / 'licenses'}")
    return source


def check_notice_tree(path, markers):
    # Accept an empty directory or a previous generated bundle, including
    # bundles made before replacement was introduced. Never follow a link
    # (including a Windows junction) or remove an unrelated directory.
    if path.is_symlink() or path.resolve() != path:
        raise ValueError(f"Refusing to replace linked notice directory: {path}")
    if not path.exists():
        return
    # Path.is_mount() does not support Windows on Python 3.11.
    if (not path.is_dir() or os.path.ismount(path) or (path / ".git").exists() or (path / "Cargo.toml").exists()
            or (any(path.iterdir()) and not all((path / name).is_file() for name in markers))):
        raise ValueError(f"Refusing to replace unrecognized notice directory: {path}")


def bundle(destination, *, desktop=None, velorra=None):
    verify_android_inputs()
    verify_apple_inputs()
    if bool(desktop) != bool(velorra):
        raise ValueError("Desktop packaging requires resolved Velorra notices")
    if destination.is_symlink():
        raise ValueError("Choose a separate staging directory for the notice bundle")
    destination = destination.resolve()
    sources = [LICENSES.resolve()] + ([velorra.resolve()] if velorra else [])
    if (ROOT.is_relative_to(destination)
            or any(destination.is_relative_to(source) or source.is_relative_to(destination) for source in sources)
            or (destination / "Cargo.toml").exists() or (destination / ".git").exists()):
        raise ValueError("Choose a separate staging directory for the notice bundle")

    # Resources/licenses contains Velorra on macOS. Portable packages place
    # licenses and velorra side by side, along with Inter's separate notice.
    trees = {"licenses": ("android-dependencies.json", "rust-dependencies.json")}
    if desktop == "portable":
        trees["velorra"] = VELORRA_FILES
    for name, markers in trees.items():
        check_notice_tree(destination / name, markers)
    files = [ROOT / name for name in PROJECT_FILES]
    if desktop == "portable":
        files.append(ROOT / "assets/typography/licenses/Inter-OFL.txt")
    for source in files:
        target = destination / source.name
        try:
            mode = target.lstat().st_mode
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(mode):
            raise ValueError(f"Refusing to replace non-regular notice file: {target}")
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination, prefix=".notices-") as directory:
        stage = Path(directory)
        shutil.copytree(LICENSES, stage / "licenses")
        if velorra:
            dependency = stage / ("licenses/velorra" if desktop == "macos" else "velorra")
            dependency.mkdir()
            for name in VELORRA_FILES:
                shutil.copy2(velorra / name, dependency / name)
            shutil.copytree(velorra / "licenses", dependency / "licenses")
        for source in files:
            shutil.copy2(source, stage / source.name)
        for name in trees:
            target = destination / name
            if target.exists():
                shutil.rmtree(target)
            (stage / name).rename(target)
        for source in files:
            (stage / source.name).replace(destination / source.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="Refresh tracked credits and Rust notices")
    mode.add_argument("--check", action="store_true", help="Check the locked inventory and every notice")
    mode.add_argument("--bundle", type=Path, help="Verify then copy all project and third-party notices")
    parser.add_argument("--desktop", choices=("macos", "portable"), help="Include resolved desktop notices")
    args = parser.parse_args()
    if args.desktop and not args.bundle:
        parser.error("--desktop requires --bundle")
    metadata = cargo_metadata() if args.desktop else None
    velorra = velorra_root(metadata) if args.desktop else None
    generated, count = generate(metadata)
    if args.write:
        rust = LICENSES / "rust"
        if rust.exists():
            shutil.rmtree(rust)
        for relative, content in generated.items():
            path = ROOT / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
    else:
        check(generated)
        if args.bundle:
            bundle(args.bundle, desktop=args.desktop, velorra=velorra)
    print(f"Verified credits for {count} locked Rust dependencies.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
