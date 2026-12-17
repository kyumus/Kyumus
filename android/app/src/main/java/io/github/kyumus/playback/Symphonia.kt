@file:OptIn(UnstableApi::class)

package io.github.kyumus.playback

import android.os.Handler
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.decoder.CryptoConfig
import androidx.media3.decoder.DecoderException
import androidx.media3.decoder.DecoderInputBuffer
import androidx.media3.decoder.SimpleDecoder
import androidx.media3.decoder.SimpleDecoderOutputBuffer
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DecoderAudioRenderer
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorInput
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.SeekPoint
import androidx.media3.extractor.TrackOutput
import uniffi.kyumus_ffi.PacketDecoder

/**
 * Hands FLAC and ALAC packets, as Media3 reads them, to Symphonia in Rust.
 * Android's own FLAC decoder cuts 24-bit audio to 16 unless float output
 * is on, and there is no ALAC decoder an app can use; Symphonia decodes
 * both to 32-bit float, sample-for-sample as on the desktop.
 */
// SimpleDecoder fills both arrays itself, through the create… methods.
@Suppress("UNCHECKED_CAST")
class SymphoniaDecoder(val format: Format) :
    SimpleDecoder<DecoderInputBuffer, SimpleDecoderOutputBuffer, DecoderException>(
        arrayOfNulls<DecoderInputBuffer>(16) as Array<DecoderInputBuffer>,
        arrayOfNulls<SimpleDecoderOutputBuffer>(16) as Array<SimpleDecoderOutputBuffer>,
    ) {
    private val codec = if (format.sampleMimeType == MimeTypes.AUDIO_FLAC) "flac" else "alac"
    private val native: PacketDecoder
    private var input = ByteArray(0)

    init {
        var extra = format.initializationData[0]
        // Media3 keeps "fLaC" and the block header in front of STREAMINFO.
        if (codec == "flac" && extra.size >= 42 && String(extra, 0, 4) == "fLaC") {
            extra = extra.copyOfRange(8, 42)
        }
        native = PacketDecoder(codec, extra)
        setInitialInputBufferSize(if (format.maxInputSize > 0) format.maxInputSize else 1 shl 16)
    }

    override fun getName() = "symphonia-$codec"
    override fun createInputBuffer() = DecoderInputBuffer(DecoderInputBuffer.BUFFER_REPLACEMENT_MODE_DIRECT)
    override fun createOutputBuffer() = SimpleDecoderOutputBuffer { releaseOutputBuffer(it) }
    override fun createUnexpectedDecodeException(error: Throwable) = DecoderException("Unexpected decode error", error)

    override fun decode(
        inputBuffer: DecoderInputBuffer,
        outputBuffer: SimpleDecoderOutputBuffer,
        reset: Boolean,
    ): DecoderException? {
        if (reset) native.reset()
        val data = inputBuffer.data!!
        val n = data.limit()
        if (input.size < n) input = ByteArray(n)
        data.position(0)
        data.get(input, 0, n)
        val pcm = try {
            native.decode(input.copyOf(n))
        } catch (e: Exception) {
            return DecoderException("Symphonia: ${e.message}", e)
        }
        val out = outputBuffer.init(inputBuffer.timeUs, pcm.size)
        out.put(pcm)
        out.flip()
        return null
    }
}

class SymphoniaAudioRenderer(handler: Handler?, listener: AudioRendererEventListener?, sink: AudioSink) :
    DecoderAudioRenderer<SymphoniaDecoder>(handler, listener, sink) {
    override fun getName() = "SymphoniaAudioRenderer"

    override fun supportsFormatInternal(format: Format): Int {
        val mime = format.sampleMimeType
        if (mime != MimeTypes.AUDIO_FLAC && mime != MimeTypes.AUDIO_ALAC) return C.FORMAT_UNSUPPORTED_TYPE
        if (format.initializationData.isEmpty()) return C.FORMAT_UNSUPPORTED_SUBTYPE
        val pcm = Util.getPcmFormat(C.ENCODING_PCM_FLOAT, format.channelCount, format.sampleRate)
        return if (sinkSupportsFormat(pcm)) C.FORMAT_HANDLED else C.FORMAT_UNSUPPORTED_SUBTYPE
    }

    override fun createDecoder(format: Format, cryptoConfig: CryptoConfig?) = SymphoniaDecoder(format)

    override fun getOutputFormat(decoder: SymphoniaDecoder): Format {
        val f = decoder.format
        // The tags ride along for loudness levelling (LevelSink).
        return Util.getPcmFormat(C.ENCODING_PCM_FLOAT, f.channelCount, f.sampleRate)
            .buildUpon().setMetadata(f.metadata).build()
    }
}

/**
 * Reads uncompressed AIFF (and AIFF-C "NONE"/"sowt"), which Media3 can't:
 * finds COMM and SSND, then hands out little-endian PCM in 100 ms blocks.
 */
class AiffExtractor : Extractor {
    private lateinit var output: ExtractorOutput
    private lateinit var track: TrackOutput
    private var parsed = false
    private var channels = 2
    private var bits = 16
    private var rate = 44100
    private var littleEndian = false
    private var dataStart = 0L
    private var dataEnd = 0L
    private var frameSize = 4

    override fun sniff(input: ExtractorInput): Boolean {
        val b = ByteArray(12)
        input.peekFully(b, 0, 12)
        val form = String(b, 0, 4, Charsets.US_ASCII)
        val type = String(b, 8, 4, Charsets.US_ASCII)
        return form == "FORM" && (type == "AIFF" || type == "AIFC")
    }

    override fun init(output: ExtractorOutput) {
        this.output = output
        track = output.track(0, C.TRACK_TYPE_AUDIO)
    }

    private fun readHeader(input: ExtractorInput) {
        val head = ParsableByteArray(12)
        input.readFully(head.data, 0, 12)
        var commFound = false
        while (true) {
            val ch = ParsableByteArray(8)
            input.readFully(ch.data, 0, 8)
            val id = ch.readString(4)
            val size = ch.readUnsignedInt()
            when (id) {
                "COMM" -> {
                    val c = ParsableByteArray(size.toInt())
                    input.readFully(c.data, 0, size.toInt())
                    channels = c.readUnsignedShort()
                    c.skipBytes(4) // frame count
                    bits = c.readUnsignedShort()
                    val e = c.data
                    val exp = (((e[c.position].toInt() and 0x7f) shl 8) or (e[c.position + 1].toInt() and 0xff)) - 16383
                    var mant = 0L
                    for (i in 0 until 8) mant = (mant shl 8) or (e[c.position + 2 + i].toLong() and 0xff)
                    rate = Math.round((mant ushr 1).toDouble() * Math.pow(2.0, (exp - 62).toDouble())).toInt()
                    c.skipBytes(10)
                    if (size > 18) littleEndian = c.readString(4) == "sowt"
                    if (size % 2 == 1L) input.skipFully(1)
                    commFound = true
                }
                "SSND" -> {
                    val s = ParsableByteArray(8)
                    input.readFully(s.data, 0, 8)
                    val offset = s.readUnsignedInt()
                    input.skipFully(offset.toInt())
                    dataStart = input.position
                    dataEnd = dataStart + size - 8 - offset
                    break
                }
                else -> input.skipFully((size + (size and 1)).toInt())
            }
        }
        check(commFound) { "AIFF without COMM" }
        frameSize = channels * bits / 8
        val encoding = when (bits) { 16 -> C.ENCODING_PCM_16BIT; 24 -> C.ENCODING_PCM_24BIT; else -> C.ENCODING_PCM_32BIT }
        track.format(
            Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setChannelCount(channels)
                .setSampleRate(rate).setPcmEncoding(encoding).build(),
        )
        val frames = (dataEnd - dataStart) / frameSize
        output.seekMap(object : SeekMap {
            override fun isSeekable() = true
            override fun getDurationUs() = frames * 1_000_000L / rate
            override fun getSeekPoints(timeUs: Long): SeekMap.SeekPoints {
                val f = (timeUs * rate / 1_000_000L).coerceIn(0, frames)
                return SeekMap.SeekPoints(SeekPoint(f * 1_000_000L / rate, dataStart + f * frameSize))
            }
        })
        output.endTracks()
        parsed = true
    }

    override fun read(input: ExtractorInput, seekPosition: PositionHolder): Int {
        if (!parsed) readHeader(input)
        if (input.position < dataStart) { seekPosition.position = dataStart; return Extractor.RESULT_SEEK }
        val left = dataEnd - input.position
        if (left <= 0) return Extractor.RESULT_END_OF_INPUT
        val want = minOf(left, (rate / 10L) * frameSize).toInt()
        // Whole frames only: `left` is a multiple of the frame size.
        val buf = ByteArray(want)
        val start = input.position
        input.readFully(buf, 0, want)
        val n = want
        val bytes = bits / 8
        if (!littleEndian) {
            var i = 0
            while (i + bytes <= n) { buf.reverse(i, i + bytes); i += bytes }
        }
        val frame = (start - dataStart) / frameSize
        track.sampleData(ParsableByteArray(buf, n), n)
        track.sampleMetadata(frame * 1_000_000L / rate, C.BUFFER_FLAG_KEY_FRAME, n, 0, null)
        return Extractor.RESULT_CONTINUE
    }

    override fun seek(position: Long, timeUs: Long) {}
    override fun release() {}
}

private fun ByteArray.reverse(from: Int, to: Int) {
    var a = from
    var b = to - 1
    while (a < b) { val t = this[a]; this[a] = this[b]; this[b] = t; a++; b-- }
}
