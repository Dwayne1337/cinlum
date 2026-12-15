"""Build the iOS decoders and demuxers omitted by MPVKit's LGPL package.

Keep the FFmpeg revision in sync with the MPVKit pin in project.yml. The
frameworks are static archives. Linking the two expanded registries first
lets the linker use packaged implementations for existing codecs, then pull
only the additional objects it needs from the supplemental archives.
"""
import os
from pathlib import Path
import re
import subprocess

REVISION = "946fcce07b6dcd0331c8cc609192aeff5e1924f8"  # FFmpeg n9.0.2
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


def build(arch):
    folder = ROOT / arch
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


def main():
    ROOT.mkdir(parents=True, exist_ok=True)
    if not SOURCE.exists():
        subprocess.check_call(["git", "clone", "--depth", "1", "--branch", "n9.0.2",
                               "https://github.com/FFmpeg/FFmpeg.git", SOURCE])
    if output("git", "-C", SOURCE, "rev-parse", "HEAD") != REVISION:
        raise RuntimeError("Unexpected FFmpeg revision")
    arches = os.environ["ARCHS"].split()
    for arch in arches:
        build(arch)
    for artifact in OBJECTS + ARCHIVES:
        subprocess.check_call(["xcrun", "lipo", "-create", *[ROOT / a / artifact for a in arches],
                               "-output", ROOT / Path(artifact).name])


if __name__ == "__main__":
    main()
