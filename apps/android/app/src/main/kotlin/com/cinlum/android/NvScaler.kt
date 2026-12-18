package com.cinlum.android

import java.nio.ByteBuffer
import java.nio.ByteOrder

// Retain the upstream directional and normal filters. Each fragment reads its
// own 6x6 window in place of compute workgroups sharing a tile. At exactly 2x,
// horizontal, vertical and diagonal phases are all multiples of 1/4.
internal fun nvFragment(source: String): String {
    fun bank(name: String, variable: String): String {
        val hex = source.substringAfter("//!TEXTURE $name").lines().first { it.length == 4096 }
        val bytes = ByteArray(hex.length / 2) { hex.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
        val values = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asFloatBuffer()
        val taps = (0 until 24).joinToString(",") { values[(it / 6) * 16 * 8 + it % 6].toString() }
        return "const float $variable[24] = float[24]($taps);"
    }
    val constants = source.substringAfter("//!HEIGHT OUTPUT.h").substringBefore("// CS Shared variables")
        // SwiftShader ES 3.0 rejects dependent global initializers that
        // use clamp or a conditional. Expand the constants at their use sites.
        .replace(Regex("""(?m)^const float (\w+) = ([^;]+);"""), "#define $1 ($2)")
        .replace("2 * 1127.", "2.0 * 1127.").replace("clamp(x, 0, 1)", "clamp(x, 0.0, 1.0)")
    // GLSL ES 3.00 supports one-dimensional arrays only. The edge detector
    // and directional filters both call their input p, with different strides.
    fun String.flattenGrid(name: String, stride: Int) =
        replace("$name[$stride][$stride]", "$name[${stride * stride}]")
            .replace(Regex("""\b$name\[([^]]+)]\[([^]]+)]"""), "$name[($1) * $stride + ($2)]")

    val edges = source.substringAfter("// Shader code").substringBefore("void LoadFilterBanksSh")
        .flattenGrid("p", 4)
    val filters = (edges +
        "float CalcLTI" + source.substringAfter("float CalcLTI").substringBefore("void hook()"))
        .flattenGrid("p", 6).flattenGrid("edge", 2)
        .replace("const ", "").replace(" = 0;", " = 0.0;").replace("int i = 0.0;", "int i = 0;")
        .replace("int j = 0.0;", "int j = 0;").replace("== 0)", "== 0.0)")
        .replace("phase * kPhaseCount", "phase * float(kPhaseCount)")
        .replace(">= 1)", ">= 1.0)").replace(" - 1;", " - 1.0;").replace("= 1 + (phase", "= 1.0 + (phase")
        .replace(Regex("""(shCoefScaler|shCoefUSM)\[(\w+)]\[(\w+)]"""), "$1[($2 / 16) * 6 + $3]")
    return """
        $constants
        ${bank("coef_scaler", "shCoefScaler")}
        ${bank("coef_usm", "shCoefUSM")}
        $filters
        vec4 hook() {
            vec2 src = uv * MAIN_size - 0.5;
            vec2 f = fract(src);
            float p[36];
            float center[16];
            for (int i = 0; i < 6; ++i) for (int j = 0; j < 6; ++j)
                p[i * 6 + j] = luma(MAIN_tex((floor(src) + vec2(j,i) - 1.5) * MAIN_pt));
            for (int i = 0; i < 4; ++i) for (int j = 0; j < 4; ++j)
                center[i * 4 + j] = p[(i + 1) * 6 + j + 1];
            vec4 edge[4];
            for (int i = 0; i < 2; ++i) for (int j = 0; j < 2; ++j)
                edge[i * 2 + j] = GetEdgeMap(center,i,j);
            vec4 w = GetInterpEdgeMap(edge, f.x, f.y);
            int x = PhaseIndex(f.x), y = PhaseIndex(f.y);
            float result = FilterNormal(p, x, y) * (1.0 - dot(w,vec4(1.0))) +
                AddDirFilters(p, f.x, f.y, x, y, w);
            vec4 c = MAIN_tex(uv);
            return vec4(c.rgb + (result - luma(c)), c.a);
        }
    """.replace(Regex("""(\d+\.\d*)f\b"""), "$1")
}
