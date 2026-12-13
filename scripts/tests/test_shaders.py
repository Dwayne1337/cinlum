"""Check the mpv shader pass contracts without a GPU or a media source."""

from pathlib import Path
import unittest

SHADERS = Path(__file__).resolve().parents[2] / "assets/shaders"


class Anime4KTests(unittest.TestCase):
    def test_statistics_and_clamp_share_main_transfer_domain(self):
        statistics = (SHADERS / "anime4k/Anime4K_Compute_Statistics.glsl").read_text(encoding="utf-8")
        clamp = (SHADERS / "anime4k/Anime4K_Clamp_Highlights.glsl").read_text(encoding="utf-8")
        self.assertEqual(statistics.count("//!SAVE STATSMAX"), 2)
        self.assertEqual(statistics.count("//!HOOK MAIN"), 2)
        self.assertEqual(clamp.count("//!HOOK MAIN"), 1)
        self.assertNotIn("PREKERNEL", clamp)
        self.assertIn("//!BIND STATSMAX", clamp)
        self.assertIn("max(luma - STATSMAX_tex(STATSMAX_pos).x, 0.0)", clamp)
        self.assertIn("return vec4(pixel.rgb - excess, pixel.a);", clamp)

    def test_both_upscalers_preserve_source_alpha(self):
        for size in ("M", "VL"):
            path = SHADERS / f"anime4k/Anime4K_Upscale_CNN_x2_{size}.glsl"
            with self.subTest(size=size):
                self.assertIn("return vec4(c0, c1, c2, 0.0) + MAIN_tex(MAIN_pos);",
                              path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
