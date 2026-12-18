package com.cinlum.android

import android.content.Context
import android.opengl.GLES30.*
import android.util.Log
import androidx.media3.common.util.GlProgram
import androidx.media3.common.util.GlUtil
import androidx.media3.common.util.Size
import androidx.media3.effect.BaseGlShaderProgram
import androidx.media3.effect.GlEffect
import androidx.media3.effect.GlShaderProgram
import androidx.media3.effect.ScaleAndRotateTransformation

internal val videoPresets = mapOf("none" to "Off", "anime4k_fast" to "Anime4K Fast",
    "anime4k_hq" to "Anime4K HQ", "artcnn" to "ArtCNN", "nvscaler" to "NVScaler")

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal class VideoUpscaler(private val preset: String) : GlEffect {
    override fun toGlShaderProgram(context: Context, useHdr: Boolean): GlShaderProgram {
        if (useHdr || GlUtil.getContextMajorVersion() < 3)
            return ScaleAndRotateTransformation.Builder().build().toGlShaderProgram(context, useHdr)
        return UpscaleProgram(context, preset)
    }
}

private const val vertex = """#version 300 es
in vec2 point; out highp vec2 uv;
void main() {
    uv = point;
    gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0);
}
"""

// Only the fragment hooks used by the bundled fixed 2x networks are accepted.
// Intermediate feature maps must preserve negative values, hence RGBA16F.
private data class Hook(val names: List<String>, val save: String, val scale: Int, val body: String) {
    fun fragment() = buildString {
        appendLine(if (body.contains("GetEdgeMap")) "#version 310 es" else "#version 300 es")
        appendLine("precision highp float; in highp vec2 uv; out vec4 color;")
        appendLine("float luma(vec4 c) { return dot(c.rgb, vec3(0.2126,0.7152,0.0722)); }")
        names.forEachIndexed { index, name ->
            appendLine("uniform highp sampler2D s$index;")
            appendLine("#define ${name}_pos uv")
            appendLine("#define ${name}_size vec2(textureSize(s$index,0))")
            appendLine("#define ${name}_pt (1.0 / ${name}_size)")
            appendLine("#define ${name}_rot mat2(1.0)")
            val sample = "texture(s$index,(pos))"
            appendLine("#define ${name}_tex(pos) " + if (name == "LUMA") "vec4(luma($sample))" else sample)
            appendLine("#define ${name}_texOff(off) ${name}_tex(uv + (off) * ${name}_pt)")
        }
        appendLine(body)
        appendLine("void main() { color = hook(); }")
    }
}

private fun Context.hooks(preset: String): List<Hook> {
    if (preset == "nvscaler") {
        val shader = assets.open("shaders/nvscaler/NVScaler.glsl").bufferedReader().use { it.readText() }
        return listOf(Hook(listOf("MAIN"), "MAIN", 2, nvFragment(shader)))
    }
    val size = if (preset == "anime4k_fast") "M" else "VL"
    val files = if (preset == "artcnn") listOf("artcnn/ArtCNN_C4F16") else
        listOf("Compute_Statistics", "Restore_CNN_$size", "Upscale_CNN_x2_$size", "Clamp_Highlights")
            .map { "anime4k/Anime4K_$it" }
    return files.flatMap { file ->
        assets.open("shaders/$file.glsl").bufferedReader().use { it.readText() }
            .split("//!DESC").drop(1).map { source ->
                val body = source.substringAfter('\n')
                val lines = body.lines()
                val inputs = lines.filter { it.startsWith("//!BIND ") }.map { it.substringAfter(' ').trim() }
                val save = lines.find { it.startsWith("//!SAVE ") }?.substringAfter(' ')?.trim() ?: "MAIN"
                val double = lines.any { it.startsWith("//!WIDTH") && it.endsWith("*") }
                if (preset == "artcnn" && double) {
                    Hook(inputs + "MAIN", save, 2, body.replace("vec4 hook()", "vec4 upscale()") + """
                        vec4 hook() {
                            vec4 c = MAIN_tex(uv);
                            return vec4(c.rgb + (upscale().r - luma(c)), c.a);
                        }
                    """)
                } else Hook(inputs, save, if (double) 2 else 1, body)
            }
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
private class UpscaleProgram(private val context: Context, private val preset: String) :
    BaseGlShaderProgram(false, 1) {
    private data class Target(val texture: Int, val fbo: Int, val scale: Int)
    private data class Pass(val program: GlProgram, val inputs: List<Int>, val output: Target?)
    private val targets = mutableListOf<Target>()
    private val passes = mutableListOf<Pass>()
    private fun program(fragment: String) = GlProgram(
        if (fragment.startsWith("#version 310")) vertex.replace("300 es", "310 es") else vertex, fragment
    ).apply {
        setBufferAttribute("point", floatArrayOf(0f, 0f, 2f, 0f, 0f, 2f), 2)
    }
    private val copy = program(Hook(listOf("MAIN"), "MAIN", 1, "vec4 hook(){return MAIN_tex(uv);}").fragment())
    private var width = 0
    private var height = 0

    override fun configure(inputWidth: Int, inputHeight: Int): Size {
        clearPasses()
        width = inputWidth
        height = inputHeight
        if (width.toLong() * height > 1280 * 720) return Size(width, height)
        val bound = IntArray(1)
        glGetIntegerv(GL_FRAMEBUFFER_BINDING, bound, 0)
        try {
            val hooks = context.hooks(preset)
            val live = mutableMapOf<String, Target>()
            var scale = 1
            hooks.forEachIndexed { i, hook ->
                scale *= hook.scale
                val inputs = hook.names.map { name ->
                    when (name) {
                        "MAIN", "HOOKED" -> live["MAIN"]?.texture ?: 0
                        "LUMA" -> 0
                        else -> live.getValue(name).texture
                    }
                }
                // Recycle a plane only after the final pass that samples it.
                val output = if (i == hooks.lastIndex) null else {
                    targets.find { it.scale == scale && it !in live.values } ?: allocate(scale)
                }
                passes += Pass(program(hook.fragment()), inputs, output)
                if (output != null) live[hook.save] = output
                live.keys.removeAll { key -> hooks.drop(i + 1).none {
                    key in it.names || (key == "MAIN" && "HOOKED" in it.names)
                } }
            }
            check(scale == 2)
            return Size(width * 2, height * 2)
        } catch (e: Exception) {
            Log.w("CinlumVideo", "GPU does not support $preset, using original video", e)
            clearPasses()
            return Size(width, height)
        } finally { glBindFramebuffer(GL_FRAMEBUFFER, bound[0]) }
    }

    private fun allocate(scale: Int): Target {
        val texture = GlUtil.createTexture(width * scale, height * scale, true)
        val target = try { Target(texture, GlUtil.createFboForTexture(texture), scale) }
            catch (e: Exception) { GlUtil.deleteTexture(texture); throw e }
        targets += target
        glBindFramebuffer(GL_FRAMEBUFFER, target.fbo)
        check(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE)
        return target
    }

    override fun drawFrame(inputTexId: Int, presentationTimeUs: Long) {
        val bound = IntArray(1)
        glGetIntegerv(GL_FRAMEBUFFER_BINDING, bound, 0)
        if (passes.isEmpty()) {
            copy.use()
            copy.setSamplerTexIdUniform("s0", inputTexId, 0)
            copy.bindAttributesAndUniforms()
            glDrawArrays(GL_TRIANGLES, 0, 3)
        }
        for ((program, inputs, output) in passes) {
            val scale = output?.scale ?: 2
            GlUtil.focusFramebufferUsingCurrentContext(output?.fbo ?: bound[0], width * scale, height * scale)
            program.use()
            inputs.forEachIndexed { i, id ->
                // Some passes bind HOOKED only to establish their dimensions.
                if (program.getUniformLocation("s$i") >= 0)
                    program.setSamplerTexIdUniform("s$i", if (id == 0) inputTexId else id, i)
            }
            program.bindAttributesAndUniforms()
            glDrawArrays(GL_TRIANGLES, 0, 3)
        }
        GlUtil.checkGlError()
    }

    private fun clearPasses() {
        passes.forEach { it.program.delete() }
        passes.clear()
        targets.forEach { GlUtil.deleteFbo(it.fbo); GlUtil.deleteTexture(it.texture) }
        targets.clear()
    }

    override fun release() {
        clearPasses()
        copy.delete()
        super.release()
    }
}
