package com.cinlum.android

import android.graphics.Bitmap
import android.graphics.Color
import android.opengl.EGL14
import android.opengl.GLES30.*
import androidx.media3.common.util.GlUtil
import androidx.media3.common.util.Size
import androidx.media3.effect.BaseGlShaderProgram
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.nio.ByteBuffer

@RunWith(AndroidJUnit4::class)
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class VideoEffectsTest {
    @Test fun bundledNetworksRenderAnEdgeAndRetainColor() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val display = GlUtil.getDefaultEglDisplay()
        val egl = GlUtil.createEglContext(EGL14.EGL_NO_CONTEXT, display, 3, GlUtil.EGL_CONFIG_ATTRIBUTES_RGBA_8888)
        val surface = GlUtil.createFocusedPlaceholderEglSurface(egl, display)
        try {
            val bitmap = Bitmap.createBitmap(16, 16, Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(Color.BLACK)
            for (x in 8..15) for (y in 0..15) bitmap.setPixel(x, y, Color.RED)
            val input = GlUtil.createTexture(bitmap)
            val output = GlUtil.createTexture(32, 32, false)
            val fbo = GlUtil.createFboForTexture(output)
            for (preset in videoPresets.keys - "none") {
                val shader = VideoUpscaler(preset).toGlShaderProgram(context, false) as BaseGlShaderProgram
                try {
                    assertEquals(preset, Size(32, 32), shader.configure(16, 16))
                    GlUtil.focusFramebufferUsingCurrentContext(fbo, 32, 32)
                    glClearColor(0f, 1f, 0f, 1f)
                    glClear(GL_COLOR_BUFFER_BIT)
                    shader.drawFrame(input, 0)
                    val pixels = ByteBuffer.allocateDirect(32 * 4)
                    glReadPixels(0, 16, 32, 1, GL_RGBA, GL_UNSIGNED_BYTE, pixels)
                    GlUtil.checkGlError()
                    fun channel(x: Int, c: Int) = pixels.get(4 * x + c).toInt() and 255
                    assertTrue(preset, channel(4, 0) < 40 && channel(26, 0) > 180 && channel(26, 1) < 60)
                    assertEquals(Size(1920, 1080), shader.configure(1920, 1080))
                } finally { shader.release() }
            }
            GlUtil.deleteFbo(fbo)
            GlUtil.deleteTexture(input)
            GlUtil.deleteTexture(output)
        } finally {
            GlUtil.destroyEglSurface(display, surface)
            GlUtil.destroyEglContext(display, egl)
            GlUtil.terminate(display)
        }
    }
}
