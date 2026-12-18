package io.github.kyumus.playback

import android.content.Context
import android.net.ConnectivityManager
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.io.OutputStream
import java.io.RandomAccessFile
import java.net.Inet4Address
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException
import java.security.SecureRandom
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/**
 * Serves the cast queue's files to the TV, which fetches them itself.
 *
 * Only files the queue registered are served, each under a random path
 * made afresh for every run, so nothing else on the phone can be
 * reached. Byte ranges are supported, so the TV can seek. It runs only
 * while casting.
 */
class CastServer(private val context: Context) {
    private var socket: ServerSocket? = null
    private val token = ByteArray(16).also(SecureRandom()::nextBytes).joinToString("") { "%02x".format(it) }
    private val ids = ConcurrentHashMap<String, String>()
    private val files = ConcurrentHashMap<String, File>()
    private val workers = Executors.newCachedThreadPool()

    /** The URL the TV can fetch [file] from, or null with no Wi-Fi address. */
    @Synchronized
    fun url(file: File): String? {
        val host = address() ?: return null
        val s = socket ?: start()
        val id = ids.getOrPut(file.path) { "${ids.size}.${file.extension.lowercase()}" }
        files[id] = file
        return "http://$host:${s.localPort}/$token/$id"
    }

    @Synchronized
    fun stop() {
        socket?.close()
        socket = null
        ids.clear()
        files.clear()
    }

    private fun start(): ServerSocket {
        val s = ServerSocket(0)
        socket = s
        Thread({
            while (!s.isClosed) {
                val c = try {
                    s.accept()
                } catch (_: SocketException) {
                    break
                }
                workers.execute { c.use(::serve) }
            }
        }, "Kyumus cast server").apply { isDaemon = true }.start()
        return s
    }

    /** The phone's IPv4 address on its current network (Wi-Fi or Ethernet). */
    private fun address(): String? {
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val props = cm.getLinkProperties(cm.activeNetwork) ?: return null
        return props.linkAddresses.map { it.address }.firstOrNull { it is Inet4Address && !it.isLoopbackAddress }?.hostAddress
    }

    private fun serve(c: Socket) {
        c.soTimeout = 30_000
        val input = BufferedReader(InputStreamReader(c.getInputStream(), Charsets.ISO_8859_1))
        val request = input.readLine() ?: return
        val headers = generateSequence { input.readLine()?.takeIf { it.isNotEmpty() } }
            .mapNotNull { line -> line.indexOf(':').takeIf { it > 0 }?.let { line.substring(0, it).trim().lowercase() to line.substring(it + 1).trim() } }
            .toMap()
        val out = c.getOutputStream()
        val (method, path) = request.split(" ").let { (it.getOrNull(0) ?: "") to (it.getOrNull(1) ?: "") }
        val parts = path.trimStart('/').split("/")
        val file = if (parts.size == 2 && parts[0] == token) files[parts[1]] else null
        if (method != "GET" && method != "HEAD") return status(out, "405 Method Not Allowed")
        if (file == null || !file.isFile) return status(out, "404 Not Found")

        val size = file.length()
        // "bytes=a-b", "bytes=a-" or "bytes=-n"; one range only.
        val range = headers["range"]?.removePrefix("bytes=")?.substringBefore(',')?.split("-")
        var from = 0L
        var to = size - 1
        if (range != null && range.size == 2) {
            val a = range[0].toLongOrNull()
            val b = range[1].toLongOrNull()
            when {
                a != null -> { from = a; if (b != null) to = minOf(b, size - 1) }
                b != null -> from = maxOf(0, size - b)
            }
            if (from > to || from >= size) {
                return status(out, "416 Range Not Satisfiable", "Content-Range: bytes */$size\r\n")
            }
        }
        val length = to - from + 1
        val head = buildString {
            append(if (range != null) "HTTP/1.1 206 Partial Content\r\n" else "HTTP/1.1 200 OK\r\n")
            append("Content-Type: ${mimeType(file)}\r\n")
            append("Content-Length: $length\r\n")
            append("Accept-Ranges: bytes\r\n")
            if (range != null) append("Content-Range: bytes $from-$to/$size\r\n")
            append("Access-Control-Allow-Origin: *\r\n")
            append("Connection: close\r\n\r\n")
        }
        out.write(head.toByteArray(Charsets.ISO_8859_1))
        if (method == "HEAD") return out.flush()
        RandomAccessFile(file, "r").use { f ->
            f.seek(from)
            val buf = ByteArray(64 * 1024)
            var left = length
            while (left > 0) {
                val n = f.read(buf, 0, minOf(buf.size.toLong(), left).toInt())
                if (n < 0) break
                try {
                    out.write(buf, 0, n)
                } catch (_: SocketException) {
                    // The TV closed the connection: a seek, or the next track.
                    return
                }
                left -= n
            }
        }
        out.flush()
    }

    private fun status(out: OutputStream, status: String, extra: String = "") {
        out.write("HTTP/1.1 $status\r\n${extra}Content-Length: 0\r\nConnection: close\r\n\r\n".toByteArray(Charsets.ISO_8859_1))
        out.flush()
    }

    companion object {
        fun mimeType(file: File): String = when (file.extension.lowercase()) {
            "flac" -> "audio/flac"
            "mp3" -> "audio/mpeg"
            "m4a", "mp4", "aac" -> "audio/mp4"
            "ogg", "oga" -> "audio/ogg"
            "opus" -> "audio/ogg"
            "wav" -> "audio/wav"
            "jpg", "jpeg" -> "image/jpeg"
            "png" -> "image/png"
            "webp" -> "image/webp"
            else -> "application/octet-stream"
        }
    }
}
