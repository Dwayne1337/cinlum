"""Check the mpv shader pass contracts without a GPU or a media source."""

from pathlib import Path
import re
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


class ArtCNNTests(unittest.TestCase):
    def test_fragment_planes_and_final_luma_projection(self):
        source = (SHADERS / "artcnn/ArtCNN_C4F16.glsl").read_text(encoding="utf-8")
        for compute_operation in ("//!COMPUTE", "imageStore", "gl_GlobalInvocationID", "shared "):
            self.assertNotIn(compute_operation, source)
        stages = source.split("//!DESC ")[1:]
        self.assertEqual(len(stages), 26)
        available = {"LUMA"}
        for index, stage in enumerate(stages):
            self.assertIn("//!HOOK LUMA", stage)
            self.assertIn("//!WHEN OUTPUT.w LUMA.w / 1.3 > OUTPUT.h LUMA.h / 1.3 > *", stage)
            self.assertIn("vec4 hook()", stage)
            bound = set(re.findall(r"//!BIND (\w+)", stage))
            self.assertTrue(bound <= available)
            if index == 25:
                self.assertEqual(bound, {"ART_6_0"})
                self.assertIn("//!COMPONENTS 1", stage)
                self.assertIn("//!WIDTH LUMA.w 2.0 *", stage)
                self.assertIn("//!HEIGHT LUMA.h 2.0 *", stage)
                self.assertIn("values[subpixel.y * 2 + subpixel.x]", stage)
                continue
            layer, plane = divmod(index, 4)
            self.assertIn("//!COMPONENTS 4", stage)
            self.assertIn(f"//!SAVE ART_{layer}_{plane}", stage)
            self.assertEqual(stage.count("result +="), 9 if layer == 0 else 36)
            self.assertEqual("return max(result" in stage, 1 <= layer <= 4)
            for name in bound:
                taps = re.findall(rf"{name}_texOff\(vec2\((-?\d), (-?\d)\)\)", stage)
                self.assertCountEqual(taps, [(str(x), str(y)) for x in range(-1, 2) for y in range(-1, 2)])
            self.assertEqual(len(bound), 1 if layer == 0 else 8 if layer == 6 else 4)
            available.add(f"ART_{layer}_{plane}")


if __name__ == "__main__":
    unittest.main()
