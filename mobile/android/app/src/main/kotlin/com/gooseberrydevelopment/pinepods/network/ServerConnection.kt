package com.gooseberrydevelopment.pinepods.network

import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * How to reach the user's server, as worked out by the app's Dart side
 * (lib/services/network/server_connection.dart): its addresses, the one in use and
 * the custom headers. Held in memory only, since the headers are secrets.
 */
object ServerConnection {
    private const val CHANNEL = "com.pinepods/server_connection"
    private const val MAX_REDIRECTS = 10

    /** [active] is null while no address may be used. */
    internal class Config(
        val addresses: List<URL>,
        val active: URL?,
        val headers: Map<String, String>,
        val routed: Boolean,
    )

    class Route(val url: URL, val address: String, val headers: Map<String, String>)

    @Volatile
    internal var config = Config(emptyList(), null, emptyMap(), false)

    private var channel: MethodChannel? = null

    fun attach(messenger: BinaryMessenger) {
        channel = MethodChannel(messenger, CHANNEL).also {
            it.setMethodCallHandler { call, result ->
                if (call.method == "configure") {
                    config = parse(
                        call.argument<List<String>>("addresses") ?: emptyList(),
                        call.argument<String>("active"),
                        call.argument<Map<String, String>>("headers") ?: emptyMap(),
                        call.argument<Boolean>("routed") ?: false,
                    )
                    result.success(null)
                } else {
                    result.notImplemented()
                }
            }
        }
    }

    internal fun parse(addresses: List<String>, active: String?, headers: Map<String, String>, routed: Boolean) =
        Config(addresses.map { URL(it) }, active?.let { URL(it) }, headers, routed)

    /** The server has a second address to fall back to. */
    val hasAlternate: Boolean
        get() = config.addresses.size > 1

    /**
     * Whether [url] is on the user's server and needs its address or headers worked
     * out. False when a plain request does, as with a single address and no headers.
     */
    fun handles(url: String): Boolean {
        val current = config
        if (!current.routed) return false
        val parsed = try {
            URL(url)
        } catch (e: IOException) {
            return false
        }
        return current.addresses.any { isUnder(parsed, it) }
    }

    /** Throws an IOException when none of the server's addresses can be used now. */
    fun route(url: String): Route {
        val current = config
        val parsed = URL(url)
        val base = current.addresses.firstOrNull { isUnder(parsed, it) }
            ?: throw IOException("Not a server address")
        val active = current.active ?: throw IOException("No server address can be reached")
        return Route(URL(active.toString() + parsed.file.substring(base.path.length)), active.toString(), current.headers)
    }

    private fun isUnder(url: URL, base: URL): Boolean =
        sameOrigin(url, base) && (base.path.isEmpty() || url.path == base.path || url.path.startsWith(base.path + "/"))

    internal fun sameOrigin(a: URL, b: URL): Boolean =
        a.protocol.equals(b.protocol, ignoreCase = true) && a.host.equals(b.host, ignoreCase = true) && port(a) == port(b)

    private fun port(url: URL) = if (url.port == -1) url.defaultPort else url.port

    /**
     * Opens [route], following redirects by hand: HttpURLConnection would repeat the
     * custom headers to whatever host it is sent to. They stay on the origin they
     * are for. The response code of the result has been read.
     */
    fun open(route: Route, configure: HttpURLConnection.() -> Unit = {}): HttpURLConnection {
        var url = route.url
        var trusted = true
        repeat(MAX_REDIRECTS + 1) {
            val connection = url.openConnection() as HttpURLConnection
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 10_000
            connection.readTimeout = 20_000
            connection.configure()
            if (trusted) route.headers.forEach { (name, value) -> connection.setRequestProperty(name, value) }
            val next = when (connection.responseCode) {
                301, 302, 303, 307, 308 -> connection.getHeaderField("Location")
                else -> null
            } ?: return connection
            connection.disconnect()
            val target = URL(url, next)
            if (target.protocol != "http" && target.protocol != "https") throw IOException("Unsupported redirect")
            trusted = trusted && sameOrigin(url, target)
            url = target
        }
        throw IOException("Too many redirects")
    }

    /** Tells the app a connection to [address] failed, so it looks for another way. */
    fun reportFailure(address: String) {
        if (!hasAlternate) return
        Handler(Looper.getMainLooper()).post { channel?.invokeMethod("connectionFailed", address) }
    }
}
