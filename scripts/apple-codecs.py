"""Build the iOS decoders and demuxers omitted by MPVKit's LGPL package.

Keep the FFmpeg revision in sync with the MPVKit pin in project.yml. The
frameworks are static archives. Linking the two expanded registries first
lets the linker use packaged implementations for existing codecs, then pull
only the additional objects it needs from the supplemental archives.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

REVISION = "74e4393595cf2b5857f0da925c4e0dd74ea306e5"  # FFmpeg n9.1
ROOT = Path(os.environ["DERIVED_FILE_DIR"]) / "CinlumCodecs"
PRODUCTS = Path(os.environ["BUILT_PRODUCTS_DIR"])
SOURCE = ROOT / REVISION
OBJECTS = ("libavcodec/allcodecs.o", "libavformat/allformats.o")
ARCHIVES = ("libavcodec/libavcodec.a", "libavformat/libavformat.a")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def registry(arch, library, table, kind):
    # Preserve FFmpeg's preference order (e.g. dav1d ahead of the AV1 parser).
    binary = PRODUCTS / (library + ".framework") / library
    symbols = output("nm", "-arch", arch, "-u", binary)
    entry = symbols.split("(" + table + ".o):\n", 1)[1].split("\n\n", 1)[0]
    suffix = "(?:decoder|encoder)" if kind == "codec" else kind
    selected = set(re.findall(r"^_(ff_\w+_" + suffix + r")$", entry, re.M))
    if not selected:
        raise RuntimeError(f"Cannot read MPVKit {kind} registry for {arch}")

    path = Path(library.lower()) / (kind + "_list.c")
    generated = path.read_text()
    selected.update(re.findall(r"&(ff_\w+),", generated))
    declarations = (SOURCE / library.lower() / (table + ".c")).read_text()
    names = [name for name in re.findall(r"extern const \w+\s+(ff_\w+);", declarations)
             if name in selected]
    if set(names) != selected:
        raise RuntimeError(f"MPVKit and FFmpeg disagree on {selected - set(names)}")
    path.write_text(generated.splitlines()[0] + "\n" +
                    "".join(f"    &{name},\n" for name in names) + "    NULL };\n")


def build_directory(arch):
    # configure creates a persistent src symlink and generated headers.
    # An incremental Xcode build must never mix two FFmpeg checkouts.
    return ROOT / f"{REVISION}-{arch}"


def build(arch):
    folder = build_directory(arch)
    folder.mkdir(exist_ok=True)
    os.chdir(folder)
    target = arch + "-apple-ios" + os.environ["IPHONEOS_DEPLOYMENT_TARGET"]
    if os.environ["PLATFORM_NAME"] == "iphonesimulator":
        target += "-simulator"
    subprocess.check_call([
        SOURCE / "configure", "--disable-everything", "--disable-programs",
        "--disable-autodetect", "--enable-cross-compile", "--disable-doc",
        "--enable-pic", "--enable-version3", "--enable-static", "--disable-shared",
        "--arch=" + ("aarch64" if arch == "arm64" else arch), "--target-os=darwin",
        "--sysroot=" + os.environ["SDKROOT"], "--cc=" + output("xcrun", "-f", "clang"),
        "--extra-cflags=-target " + target, "--extra-ldflags=-target " + target,
        "--disable-debug", "--enable-decoder=vvc,msmpeg4v2,msmpeg4v3",
        "--enable-demuxer=dts,dtshd",
    ] + (["--disable-x86asm"] if arch == "x86_64" else []))
    registry(arch, "Libavcodec", "allcodecs", "codec")
    registry(arch, "Libavformat", "allformats", "demuxer")
    registry(arch, "Libavformat", "allformats", "muxer")
    subprocess.check_call(["make", "-j" + str(min(10, os.cpu_count() or 2)), *ARCHIVES])


OUTPUTS = tuple(Path(artifact).name for artifact in OBJECTS + ARCHIVES)


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def cache_directory():
    # The registry is derived from the exact MPVKit binaries selected by Xcode.
    inputs = [REVISION, digest(Path(__file__))]
    for key in ("PLATFORM_NAME", "ARCHS", "IPHONEOS_DEPLOYMENT_TARGET", "SDKROOT",
                "SDK_PRODUCT_BUILD_VERSION", "XCODE_PRODUCT_BUILD_VERSION"):
        inputs.append(os.environ.get(key, ""))
    for name in ("Libavcodec", "Libavformat"):
        inputs.append(digest(PRODUCTS / (name + ".framework") / name))
    key = hashlib.sha256(json.dumps(inputs).encode()).hexdigest()
    return Path(os.environ["CINLUM_CODEC_CACHE"]) / key


def restore(cache):
    manifest = cache / "sha256.json"
    if not manifest.is_file():
        return False
    expected = json.loads(manifest.read_text())
    for name in OUTPUTS:
        if digest(cache / name) != expected[name]:
            raise RuntimeError(f"Unexpected cached codec digest for {name}")
    for name in OUTPUTS:
        shutil.copyfile(cache / name, ROOT / name)
    return True


def main():
    ROOT.mkdir(parents=True, exist_ok=True)
    cache = cache_directory() if os.environ.get("CINLUM_CODEC_CACHE") else None
    if cache and restore(cache):
        print("Reused verified supplemental codec outputs")
        return
    if not SOURCE.exists():
        subprocess.check_call(["git", "clone", "--depth", "1", "--branch", "n9.1",
                               "https://github.com/FFmpeg/FFmpeg.git", SOURCE])
    if output("git", "-C", SOURCE, "rev-parse", "HEAD") != REVISION:
        raise RuntimeError("Unexpected FFmpeg revision")
    arches = os.environ["ARCHS"].split()
    for arch in arches:
        build(arch)
    for artifact in OBJECTS + ARCHIVES:
        subprocess.check_call(["xcrun", "lipo", "-create", *[build_directory(a) / artifact for a in arches],
                               "-output", ROOT / Path(artifact).name])

    if cache:
        cache.mkdir(parents=True, exist_ok=True)
        for name in OUTPUTS:
            shutil.copyfile(ROOT / name, cache / name)
        (cache / "sha256.json").write_text(json.dumps({name: digest(ROOT / name) for name in OUTPUTS}))


if __name__ == "__main__":
    main()
