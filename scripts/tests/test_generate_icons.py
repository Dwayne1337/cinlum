"""Check the Swift raster generator against the tvOS catalog in a disposable output directory."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
BRAND = Path("apps/apple/tvOS/Assets.xcassets/App Icon & Top Shelf Image.brandassets")

# Force ImageIO to decode pixels instead of accepting a PNG header alone.
DECODE_PNGS = """
import Foundation
import ImageIO

let options = [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
for path in CommandLine.arguments.dropFirst() {
    let url = URL(fileURLWithPath: path) as CFURL
    guard let source = CGImageSourceCreateWithURL(url, nil),
          CGImageSourceGetType(source) as String? == "public.png",
          let image = CGImageSourceCreateImageAtIndex(source, 0, options),
          CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else {
        print("invalid")
        continue
    }
    print(image.width, image.height)
}
"""


@unittest.skipUnless(sys.platform == "darwin" and shutil.which("swift"), "Requires Swift and AppKit")
class IconTests(unittest.TestCase):
    def test_missing_and_unreadable_tvos_outputs_are_rendered_from_scratch(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            corrupt = output / BRAND / "Top Shelf Image Wide.imageset/Shelf@2x.png"
            corrupt.parent.mkdir(parents=True)
            corrupt.write_bytes(b"not an image")
            env = dict(os.environ, SWIFT_MODULECACHE_PATH=str(output / "modules"),
                       CLANG_MODULE_CACHE_PATH=str(output / "modules"))
            result = subprocess.run(["swift", str(ROOT / "scripts/generate-icons.swift")], cwd=output,
                                    capture_output=True, text=True, env=env)
            self.assertEqual(result.returncode, 0, result.stderr)
            catalog = ROOT / BRAND
            expected = {}
            for asset in json.loads((catalog / "Contents.json").read_bytes())["assets"]:
                width, height = map(int, asset["size"].split("x"))
                for contents in (catalog / asset["filename"]).rglob("Contents.json"):
                    for image in json.loads(contents.read_bytes()).get("images", []):
                        scale = int(image["scale"].removesuffix("x"))
                        relative = contents.parent.relative_to(catalog) / image["filename"]
                        expected[relative] = (width * scale, height * scale)
            brand = output / BRAND
            self.assertEqual({path.relative_to(brand) for path in brand.rglob("*.png")}, set(expected))
            truncated = output / "header-only.png"
            truncated.write_bytes(corrupt.read_bytes()[:33])  # PNG signature and complete IHDR only.
            paths = [brand / relative for relative in expected]
            result = subprocess.run(["swift", "-", *paths, truncated], input=DECODE_PNGS, cwd=output,
                                    capture_output=True, text=True, env=env)
            self.assertEqual(result.returncode, 0, result.stderr)
            *dimensions, invalid = result.stdout.splitlines()
            self.assertEqual(invalid, "invalid")
            for (relative, (width, height)), decoded in zip(expected.items(), dimensions, strict=True):
                with self.subTest(path=relative):
                    self.assertEqual(decoded, f"{width} {height}")
