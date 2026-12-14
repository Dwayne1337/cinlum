"""Check the mpv shader pass contracts without a GPU or a media source."""

import operator
from pathlib import Path
import re
import struct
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
            self.assertIn("return all(greaterThanEqual(pos, vec2(0.0))) && all(lessThan(pos, vec2(1.0)));", stage)
            self.assertNotIn("_texOff(", stage.split("vec4 hook()")[1])
            for name in bound:
                self.assertIn(f"#define {name}_padded(off) (art_inside({name}_pos + {name}_rot * (off) / "
                              f"{name}_size) ? {name}_texOff(off) : vec4(0.0))", stage)
                taps = re.findall(rf"{name}_padded\(vec2\((-?\d), (-?\d)\)\)", stage)
                self.assertCountEqual(taps, [(str(x), str(y)) for x in range(-1, 2) for y in range(-1, 2)])
            self.assertEqual(len(bound), 1 if layer == 0 else 8 if layer == 6 else 4)
            available.add(f"ART_{layer}_{plane}")

    def test_same_upper_top_left_feature_on_flat_half_luma(self):
        source = (SHADERS / "artcnn/ArtCNN_C4F16.glsl").read_text(encoding="utf-8")
        layer = source.split("//!DESC ")[1]
        bias = float(re.search(r"vec4 result = vec4\(([^,]+),", layer)[1])
        taps = re.findall(r"result \+= vec4\(([^,]+),.*?\) \* LUMA_(\w+)\(vec2\((-?\d), (-?\d)\)\).x;", layer)
        self.assertEqual(len(taps), 9)
        # A stride-one 3x3 SAME_UPPER convolution at (0,0) sees only the
        # bottom-right 2x2 of its kernel. The other five taps must contribute 0.
        zero = float(re.search(r"LUMA_texOff\(off\) : vec4\(([\d.]+)\)", layer)[1])
        feature = bias
        for weight, sample, dx, dy in taps:
            inside = 0 <= int(dx) < 3 and 0 <= int(dy) < 3
            feature += float(weight) * (zero if sample == "padded" and not inside else 0.5)
        self.assertAlmostEqual(feature, -0.0153765719, places=9)
        repeated = bias + sum(float(weight) * 0.5 for weight, *_ in taps)
        self.assertAlmostEqual(repeated - feature, 0.01657082585, places=9)

    def test_packed_convolutions_guard_logical_pixels_before_fetching_all_planes(self):
        for variant, width in (("32", 4), ("32_DN", 4), ("16_DN", 2), ("16_DS", 2)):
            path = SHADERS / f"artcnn/ArtCNN_C4F{variant}.glsl"
            stages = path.read_text(encoding="utf-8").split("//!DESC ")[1:]
            self.assertEqual(len(stages), 8)
            self.assertIn("//!SAVE conv2d_6", stages[-2])
            self.assertIn(f"//!COMPONENTS {1 if width == 4 else 4}", stages[-1])
            self.assertIn("conv2d_6_tex", stages[-1])
            for layer, stage in enumerate(stages[:-1]):
                with self.subTest(shader=path.name, layer=layer):
                    self.assertIn("//!COMPONENTS 4", stage)
                    self.assertIn("lessThan(pixel, ivec2(0))", stage)
                    self.assertIn("greaterThanEqual(pixel, logical_size)", stage)
                    self.assertLess(stage.index("continue;"), stage.index("texelFetch("))
                    self.assertLess(stage.rindex("texelFetch("), stage.index("barrier();"))
                    self.assertNotIn("return", stage.split("barrier();")[0])
                    if layer == 0:
                        self.assertIn("logical_size = textureSize(LUMA_raw, 0);", stage)
                        self.assertIn("inp[0][y][x] = F(0.0);", stage)
                        continue
                    self.assertIn(f"/ ivec2({width}, 2);", stage)
                    self.assertIn(f"input_base = pixel * ivec2({width}, 2);", stage)
                    self.assertIn(f"plane < {width * 2}", stage)
                    self.assertIn("inp[plane][y][x] = V4(0.0);", stage)
                    for name in re.findall(r"//!BIND (\w+)", stage):
                        self.assertIn(f"textureSize({name}_raw, 0)", stage)
                        offsets = re.findall(rf"texelFetch\({name}_raw, input_base \+ ivec2\((\d), (\d)\)", stage)
                        self.assertEqual(offsets, [(str(x), str(y)) for y in range(2) for x in range(width)])


class NVScalerTests(unittest.TestCase):
    source = (SHADERS / "nvscaler/NVScaler.glsl").read_text(encoding="utf-8")

    def test_negative_luma_cannot_reverse_the_sharpening_clamp(self):
        self.assertIn("y_sharpness_limit = (y_scale * kSharpLimitScale + kSharpLimitMin) * max(y, 0.0);",
                      self.source)
        self.assertIn("min(y_sharpness_limit, max(-y_sharpness_limit, y_usm))", self.source)

    def test_axis_and_diagonal_phases_stay_inside_both_filter_banks(self):
        count = int(re.search(r"#define kPhaseCount\s+(\d+)", self.source)[1])
        self.assertEqual(self.source.count(f"//!SIZE 2 {count}\n"), 2)
        self.assertIn("return clamp(int(phase * kPhaseCount), 0, kPhaseCount - 1);", self.source)
        self.assertCountEqual(re.findall(r"PhaseIndex\((\w+)\)", self.source),
                              ["fx", "fy", "pphase_p45", "pphase_p135"])
        for phase, expected in ((-0.02, 0), (0, 0), (.25, 16), (.999, 63), (1, 63)):
            index = min(max(int(phase * count), 0), count - 1)
            self.assertEqual(index, expected)
            for bank in re.findall(r"//!FILTER NEAREST\n([0-9a-fA-F]+)", self.source):
                struct.unpack_from("<8f", bytes.fromhex(bank), index * 8 * 4)

    def test_partial_tiles_skip_outside_pixels_after_last_barrier(self):
        output = self.source.rsplit("barrier();", 1)[1]
        self.assertIn("outputSize = imageSize(out_image);", output)
        guard = "if (dstX < 0 || dstY < 0 || dstX >= outputSize.x || dstY >= outputSize.y)"
        self.assertLess(output.index("const int dstY"), output.index(guard))
        self.assertTrue(output.split(guard)[1].lstrip().startswith("continue;"))
        self.assertLess(output.index(guard), output.index("imageStore(out_image, ivec2(dstX, dstY), op)"))

    def test_rotated_output_uses_positive_extents_on_both_axes(self):
        for axis, source, target in (("x", 1280, 1920), ("y", 720, 1080)):
            define = re.search(rf"^#define kScale{axis.upper()} (.+)$", self.source, re.MULTILINE)
            self.assertEqual(define[1], f"(HOOKED_size.{axis} / abs(target_size.{axis}))")
            for signed in (target, -target):
                scale = source / abs(signed)
                first, last = (0.5 * scale - 0.5, (target - 0.5) * scale - 0.5)
                self.assertGreater(last, first)
                self.assertGreaterEqual(first, -0.5)
                self.assertLess(last, source)

    def test_activation_rejects_any_shrinking_axis(self):
        # Evaluate the actual mpv reverse-Polish condition for every axis pair.
        expression = re.search(r"//!WHEN (.*)", self.source)[1].split()
        binary = {">": operator.gt, "<": operator.lt, "*": operator.mul, "+": operator.add}
        for width in (160, 320, 960):
            for height in (90, 180, 540):
                sizes = {"OUTPUT.w": width, "OUTPUT.h": height, "LUMA.w": 320, "LUMA.h": 180}
                stack = []
                for token in expression:
                    if token == "!":
                        stack.append(not stack.pop())
                    elif token in binary:
                        right, left = stack.pop(), stack.pop()
                        stack.append(binary[token](left, right))
                    else:
                        stack.append(sizes[token])
                self.assertEqual(len(stack), 1)
                expected = width >= 320 and height >= 180 and (width > 320 or height > 180)
                self.assertEqual(bool(stack[0]), expected, sizes)

    def test_signed_halo_is_shared_by_gather_and_scalar_paths(self):
        for axis in ("x", "y"):
            coordinate = f"t{axis} = (srcBlockStart{axis.upper()} + int(p{axis}) + kShift)"
            self.assertLess(self.source.index(coordinate), self.source.index("#ifdef HOOKED_gather"))
        self.assertIn("HOOKED_gather(vec2(tx, ty), 0)", self.source)
        self.assertIn("HOOKED_tex(vec2(tx + k * kSrcNormX, ty + j * kSrcNormY))", self.source)

    def test_phase_16_luma_edge_suppresses_ringing_without_changing_flat_input(self):
        banks = re.findall(r"//!FILTER NEAREST\n([0-9a-fA-F]+)", self.source)
        scaler, usm = (struct.unpack_from("<6f", bytes.fromhex(bank), 16 * 8 * 4) for bank in banks)
        epsilon = 1 / float(re.search(r"kEps = 1.0f / ([0-9.]+)f;", self.source)[1])
        self.assertIn("min(a_cont, b_cont) + kEps", self.source)
        self.assertIn("y_usm *= CalcLTI(", self.source)

        def filter_sdr(taps, eps):
            # EvalPoly6 at the default 0.25 sharpness and phase <= 32.
            y = sum(a * b for a, b in zip(taps, scaler))
            ramp = 1 - min(1, max(0, (y - .45) / .45))
            strength = .1 + ramp * (1.6 - .25 * 1.75 * 1.8 - .1)
            limit = y * (.1 + ramp * (.5 - .25 * .6 - .1))
            detail = strength * sum(a * b for a, b in zip(taps, usm))
            left = max(taps[:3]) - min(taps[:3])
            right = max(taps[2:5]) - min(taps[2:5])
            contrast = max(left, right) / (min(left, right) + eps)
            return y + min(limit, max(-limit, detail)) * (1 - min(1, max(0, (contrast - 2) / 8)))

        edge = [0, 0, .75, .75, .75, .75]
        self.assertAlmostEqual(filter_sdr(edge, 1), .91653, places=5)
        self.assertAlmostEqual(filter_sdr(edge, epsilon), .82725, places=5)
        self.assertEqual(filter_sdr([.75] * 6, epsilon), filter_sdr([.75] * 6, 1))


if __name__ == "__main__":
    unittest.main()
