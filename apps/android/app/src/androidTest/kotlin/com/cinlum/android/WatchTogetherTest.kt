package com.cinlum.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.security.MessageDigest
import java.util.Base64
import java.util.UUID
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.CinlumEngine

@RunWith(AndroidJUnit4::class)
class WatchTogetherTest {
    @Test fun customRelayRoundTripAndStaleRoomRejection() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as CinlumApplication
        app.engine
        val directory = File(app.cacheDir, "relay-" + UUID.randomUUID())
        check(directory.mkdirs())
        try {
            RelayFixture().use { relay ->
                CinlumEngine(directory.absolutePath).use { engine ->
                    val request = engine.wtPrepareRoom(null, relay.address)
                    val joined = withTimeout(10000) { engine.wtConnectRoom(request, "Host", false, false) }
                    assertTrue(joined.isHost && joined.isConnected && joined.canControl)
                    assertTrue(joined.sameMedia(engine.wtState()))
                    assertFalse(joined.sameMedia(joined.copy(mediaEpoch = joined.mediaEpoch + 1)))
                    assertEquals("Fixture movie", joined.currentTitle)
                    val profile = engine.activeProfile()
                    val library = LibraryState(profile, listOf(profile), emptyList(), emptyList())
                    val copy = library.playable("local", "movie", "Fixture movie", uniffi.cinlum_core.MediaType.MOVIE)
                        .copy(year = 2020)
                    assertFalse(joined.matchesCopy(copy))
                    assertTrue(joined.copy(currentYear = 2020).matchesCopy(copy))
                    assertFalse(joined.copy(currentYear = 1995).matchesCopy(copy))
                    val ids = uniffi.cinlum_core.ExternalIds("42", null, null, null)
                    assertTrue(joined.copy(currentExternalIds = ids).matchesCopy(copy.copy(externalIds = ids)))
                    assertFalse(joined.copy(currentYear = 2020, currentExternalIds = ids)
                        .matchesCopy(copy.copy(externalIds = ids.copy(tmdb = "43"))))
                    engine.wtSetOffset(250)
                    engine.wtSeek(4250)
                    assertEquals(4000L, relay.seek.poll(5, TimeUnit.SECONDS))
                    engine.wtLeaveRoom()
                    assertNull(engine.wtState())
                    assertFalse(engine.wtReportStatusForEpoch(joined.roomCode, joined.relayUrl, joined.selfPeerId,
                        joined.mediaEpoch, "ready", "matched"))
                    assertEquals(joined.roomCode, engine.wtListRecentRooms().single().code)
                }
            }
        } finally { directory.deleteRecursively() }
    }
}

// One local WebSocket peer. Read masked client messages and return a deterministic OWP room.
private class RelayFixture : AutoCloseable {
    private val listener = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
    val address = "ws://127.0.0.1:${listener.localPort}"
    val seek = LinkedBlockingQueue<Long>()
    private val worker = thread(isDaemon = true) {
        try {
            listener.accept().use { socket ->
                socket.soTimeout = 10000
                val input = DataInputStream(socket.getInputStream())
                val output = DataOutputStream(socket.getOutputStream())
                val header = StringBuilder()
                while (!header.endsWith("\r\n\r\n") && header.length < 8192) header.append(input.readUnsignedByte().toChar())
                val key = header.lines().first { it.startsWith("Sec-WebSocket-Key:", true) }.substringAfter(':').trim()
                val digest = MessageDigest.getInstance("SHA-1").digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray())
                output.writeBytes("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${Base64.getEncoder().encodeToString(digest)}\r\n\r\n")
                while (true) {
                    val opcode = input.readUnsignedByte() and 15
                    if (opcode == 8) break
                    val length = input.readUnsignedByte() and 127
                    check(length != 127)
                    val size = if (length == 126) input.readUnsignedShort() else length
                    val mask = ByteArray(4).also(input::readFully)
                    val message = JSONObject(String(ByteArray(size) { (input.readUnsignedByte() xor mask[it % 4].toInt()).toByte() }))
                    when (message.getString("type")) {
                        "create" -> {
                            val reply = """{"type":"joined","code":"K7MQ2X","you":{"peerId":"self"},"room":{"epoch":1,"rev":1,"phase":"paused","media":{"kind":"movie","title":"Fixture movie","durationMs":60000},"participants":[{"peerId":"self","name":"Host","host":true}]}}""".toByteArray()
                            output.writeByte(129)
                            output.writeByte(126)
                            output.writeShort(reply.size)
                            output.write(reply)
                        }
                        "seek" -> seek.add(message.getLong("positionMs"))
                    }
                }
            }
        } catch (_: java.io.IOException) { /* closed by client or test cleanup */ }
    }
    override fun close() { listener.close(); worker.join(2000) }
}
