package com.gooseberrydevelopment.pinepods.network

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.media3.datasource.TransferListener
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.SocketTimeoutException

/**
 * Sends requests for the user's server through [ServerConnection] and everything else
 * to [other]. The address is looked up each time the source is opened, so when the
 * player retries after the network changed it carries on from the same byte at the
 * other address.
 */
@OptIn(UnstableApi::class)
class ServerRoutingDataSource(
    private val other: DataSource,
    private val server: DataSource,
) : DataSource {
    private var current: DataSource? = null

    override fun addTransferListener(transferListener: TransferListener) {
        other.addTransferListener(transferListener)
        server.addTransferListener(transferListener)
    }

    override fun open(dataSpec: DataSpec): Long {
        val source = if (ServerConnection.handles(dataSpec.uri.toString())) server else other
        current = source
        return source.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int = current!!.read(buffer, offset, length)
    override fun getUri(): Uri? = current?.uri
    override fun getResponseHeaders(): Map<String, List<String>> = current?.responseHeaders ?: emptyMap()
    override fun close() {
        current?.close()
        current = null
    }

    class Factory(private val other: DataSource.Factory, private val userAgent: String) : DataSource.Factory {
        override fun createDataSource(): DataSource =
            ServerRoutingDataSource(other.createDataSource(), ServerDataSource(userAgent))
    }
}

@OptIn(UnstableApi::class)
private class ServerDataSource(private val userAgent: String) : BaseDataSource(true) {
    private var spec: DataSpec? = null
    private var connection: HttpURLConnection? = null
    private var input: InputStream? = null
    private var address: String? = null
    private var remaining = C.LENGTH_UNSET.toLong()
    private var started = false

    override fun open(dataSpec: DataSpec): Long {
        spec = dataSpec
        transferInitializing(dataSpec)
        val response = try {
            val route = ServerConnection.route(dataSpec.uri.toString())
            address = route.address
            ServerConnection.open(route) {
                setRequestProperty("User-Agent", userAgent)
                setRequestProperty("Accept-Encoding", "identity")
                if (dataSpec.position != 0L || dataSpec.length != C.LENGTH_UNSET.toLong()) {
                    val end = if (dataSpec.length == C.LENGTH_UNSET.toLong()) "" else dataSpec.position + dataSpec.length - 1
                    setRequestProperty("Range", "bytes=${dataSpec.position}-$end")
                }
            }
        } catch (e: IOException) {
            throw failed(e, dataSpec, HttpDataSource.HttpDataSourceException.TYPE_OPEN)
        }
        connection = response

        val code = response.responseCode
        if (code !in 200..299) {
            val size = response.getHeaderField("Content-Range")?.substringAfterLast('/')?.toLongOrNull()
            if (code == 416 && size == dataSpec.position) {
                remaining = 0
                started = true
                transferStarted(dataSpec)
                return 0
            }
            val headers = response.headerFields
            val message = response.responseMessage
            disconnect()
            throw HttpDataSource.InvalidResponseCodeException(
                code, message,
                if (code == 416) DataSourceException(PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE) else null,
                headers, dataSpec, ByteArray(0),
            )
        }

        try {
            val stream = response.inputStream
            input = stream
            // A server that ignores Range sends the file from the start.
            if (code == 200) skip(stream, dataSpec.position)
            val length = response.contentLengthLong
            remaining = when {
                dataSpec.length != C.LENGTH_UNSET.toLong() -> dataSpec.length
                length < 0 -> C.LENGTH_UNSET.toLong()
                code == 200 -> length - dataSpec.position
                else -> length
            }
        } catch (e: IOException) {
            throw failed(e, dataSpec, HttpDataSource.HttpDataSourceException.TYPE_OPEN)
        }
        started = true
        transferStarted(dataSpec)
        return remaining
    }

    private fun skip(stream: InputStream, count: Long) {
        var left = count
        val buffer = ByteArray(8192)
        while (left > 0) {
            val read = stream.read(buffer, 0, minOf(left, buffer.size.toLong()).toInt())
            if (read == -1) throw IOException("The file ended early")
            left -= read
        }
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (remaining == 0L) return C.RESULT_END_OF_INPUT
        val wanted = if (remaining == C.LENGTH_UNSET.toLong()) length else minOf(remaining, length.toLong()).toInt()
        val read = try {
            val count = input!!.read(buffer, offset, wanted)
            if (count == -1 && remaining != C.LENGTH_UNSET.toLong()) throw IOException("The connection closed early")
            count
        } catch (e: IOException) {
            throw failed(e, spec!!, HttpDataSource.HttpDataSourceException.TYPE_READ)
        }
        if (read == -1) return C.RESULT_END_OF_INPUT
        if (remaining != C.LENGTH_UNSET.toLong()) remaining -= read
        bytesTransferred(read)
        return read
    }

    private fun failed(e: IOException, dataSpec: DataSpec, type: Int): HttpDataSource.HttpDataSourceException {
        address?.let { ServerConnection.reportFailure(it) }
        disconnect()
        val code = if (e is SocketTimeoutException) PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT
            else PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED
        return HttpDataSource.HttpDataSourceException(e, dataSpec, code, type)
    }

    /** The address the app uses for the server, whichever one was contacted. */
    override fun getUri(): Uri? = spec?.uri

    override fun getResponseHeaders(): Map<String, List<String>> =
        connection?.headerFields?.filterKeys { it != null } ?: emptyMap()

    override fun close() {
        disconnect()
        spec = null
        if (started) {
            started = false
            transferEnded()
        }
    }

    private fun disconnect() {
        connection?.disconnect()
        connection = null
        input = null
    }
}

/**
 * Gives the app time to find a working address before a stream is reported as failed:
 * about 20 seconds of retries, during which playback runs on what is buffered.
 */
@OptIn(UnstableApi::class)
class ServerRetryPolicy : DefaultLoadErrorHandlingPolicy() {
    override fun getMinimumLoadableRetryCount(dataType: Int): Int =
        if (ServerConnection.hasAlternate) 8 else super.getMinimumLoadableRetryCount(dataType)
}
