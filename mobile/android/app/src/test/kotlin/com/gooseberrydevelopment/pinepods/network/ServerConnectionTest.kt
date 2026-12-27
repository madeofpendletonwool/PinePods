package com.gooseberrydevelopment.pinepods.network

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread

class ServerConnectionTest {
    private val secret = mapOf("CF-Access-Client-Secret" to "hunter2")
    private val servers = mutableListOf<TestServer>()

    /** Answers every request with [reply] and records the request headers. */
    private inner class TestServer(private val reply: String) {
        private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val address = "http://127.0.0.1:${socket.localPort}"
        val requests = CopyOnWriteArrayList<List<String>>()

        init {
            servers += this
            thread(isDaemon = true) {
                while (!socket.isClosed) {
                    val client = try { socket.accept() } catch (e: IOException) { break }
                    client.use {
                        requests += it.getInputStream().bufferedReader().lineSequence().takeWhile(String::isNotEmpty).toList()
                        it.getOutputStream().write(reply.toByteArray())
                    }
                }
            }
        }

        fun close() = socket.close()
    }

    private fun ok(body: String) = "HTTP/1.1 200 OK\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
    private fun redirect(to: String) = "HTTP/1.1 302 Found\r\nLocation: $to\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    private fun List<String>.hasSecret() = any { it.contains("hunter2") }

    private fun use(addresses: List<String>, active: String?, headers: Map<String, String> = secret) {
        ServerConnection.config = ServerConnection.parse(addresses, active, headers, true)
    }

    @After
    fun tearDown() {
        servers.forEach { it.close() }
        ServerConnection.config = ServerConnection.parse(emptyList(), null, emptyMap(), false)
    }

    @Test
    fun onlyTheServersOwnUrlsAreRouted() {
        use(listOf("https://pods.example.com/app", "http://192.168.1.5:8040"), "http://192.168.1.5:8040")
        assertTrue(ServerConnection.handles("https://pods.example.com/app/api/x"))
        assertTrue(ServerConnection.handles("https://PODS.example.com:443/app/api/x"))
        for (other in listOf(
            "https://pods.example.com/application", "http://pods.example.com/app/api",
            "https://pods.example.com:8443/app/api", "https://pods.example.com.evil.net/app/api",
            "https://pods.example.com@evil.net/app/api", "https://cdn.example.com/app/api",
            "http://192.168.1.5/api", "content://pods.example.com/app/api", "/data/file.mp3",
        )) {
            assertFalse(other, ServerConnection.handles(other))
        }
    }

    @Test
    fun aRouteKeepsPathAndQueryAsWritten() {
        use(listOf("https://pods.example.com/app", "http://192.168.1.5:8040"), "http://192.168.1.5:8040")
        val route = ServerConnection.route("https://pods.example.com/app/api/data/stream/5?api_key=a%2Bb&x=%20y")
        assertEquals("http://192.168.1.5:8040/api/data/stream/5?api_key=a%2Bb&x=%20y", route.url.toString())
        assertEquals(secret, route.headers)
    }

    @Test
    fun noRouteWhileNoAddressMayBeUsed() {
        use(listOf("https://a.example", "http://10.0.0.2"), null)
        assertThrows(IOException::class.java) { ServerConnection.route("https://a.example/x") }
    }

    @Test
    fun requestsToTheServerCarryTheHeaders() {
        val server = TestServer(ok("hello"))
        use(listOf(server.address), server.address)
        val response = ServerConnection.open(ServerConnection.route("${server.address}/art"))
        assertEquals("hello", response.inputStream.bufferedReader().readText())
        assertTrue(server.requests.single().hasSecret())
    }

    @Test
    fun aRedirectToAnotherOriginGetsNoHeaders() {
        val other = TestServer(ok("art"))
        val server = TestServer(redirect("${other.address}/art.jpg"))
        use(listOf(server.address), server.address)
        val response = ServerConnection.open(ServerConnection.route("${server.address}/art"))
        assertEquals("art", response.inputStream.bufferedReader().readText())
        assertTrue(server.requests.single().hasSecret())
        assertFalse(other.requests.single().hasSecret())
        assertNull(other.requests.single().find { it.startsWith("CF-Access", ignoreCase = true) })
    }

    @Test
    fun endlessRedirectsFail() {
        val server = TestServer(redirect("/again"))
        use(listOf(server.address), server.address)
        assertThrows(IOException::class.java) { ServerConnection.open(ServerConnection.route("${server.address}/")) }
    }
}
