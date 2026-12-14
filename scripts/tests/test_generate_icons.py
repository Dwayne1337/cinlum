"""Check the Swift raster generator against the tvOS catalog in a disposable output directory."""

import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
BRAND = Path("apps/apple/tvOS/Assets.xcassets/App Icon & Top Shelf Image.brandassets")


@unittest.skipUnless(sys.platform == "darwin" and shutil.which("swift"), "Requires Swift and AppKit")
class IconTests(unittest.TestCase):
    def test_missing_and_unreadable_tvos_outputs_are_rendered_from_scratch(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            corrupt = output / BRAND / "Top Shelf Image Wide.imageset/Shelf@2x.png"
            corrupt.parent.mkdir(parents=True)
            corrupt.write_bytes(b"not an image")
            result = subprocess.run(["swift", str(ROOT / "scripts/generate-icons.swift")], cwd=output,
                                    capture_output=True, text=True, env=dict(os.environ,
                                        SWIFT_MODULECACHE_PATH=str(output / "modules"),
                                        CLANG_MODULE_CACHE_PATH=str(output / "modules")))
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
            for relative, size in expected.items():
                with self.subTest(path=relative):
                    header = (brand / relative).read_bytes()[:24]
                    self.assertTrue(header.startswith(b"\x89PNG\r\n\x1a\n"))
                    self.assertEqual(struct.unpack(">II", header[16:24]), size)
