package dev.netsanctum.desktop

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import kotlin.math.PI
import kotlin.math.sin

/**
 * A ring, or the voice of the person at another device, out loud here: to find
 * this one. It goes as an alarm does, so a silent mode does not hide it, at full
 * volume and from the loudspeaker even with headphones on. The volume of alarms
 * is put back after. Who may is decided in the core; the notification of
 * [ModuleBackgroundService] says who it is and has a button against it.
 *
 * Runs on the main thread.
 */
internal object DeviceVoice {
  private const val RATE = 16_000
  /** A ring ends by itself. */
  private const val RING_MS = 30_000L
  /** The voice ends when nothing more of it comes. */
  private const val SILENT_MS = 2_500L
  /** So long nobody is heard after the button. */
  private const val REFUSED_MS = 60_000L

  private val main = Handler(Looper.getMainLooper())
  private var track: AudioTrack? = null
  private var ringing = false
  private var from: String? = null
  private var volume: Int? = null
  private var appContext: Context? = null
  private var refusedUntil = 0L
  /** Of the voice, as far as they are made up for. */
  private var gaps = 0
  private val over = Runnable { stop() }

  /** Who is heard now, for the notification. */
  fun source(): String? = from

  private fun begin(context: Context, viewer: String, ring: Boolean) {
    if (SystemClock.elapsedRealtime() < refusedUntil) {
      throw IllegalStateException("На том устройстве нажали «Тихо»")
    }
    if (track != null && ringing != ring) stop()
    appContext = context.applicationContext
    main.removeCallbacks(over)
    main.postDelayed(over, if (ring) RING_MS else SILENT_MS)
    if (from != viewer) {
      from = viewer
      ModuleBackgroundService.update(context)
    }
  }

  private fun open(context: Context, bytes: Int, mode: Int, content: Int): AudioTrack {
    val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    val opened = AudioTrack(
      AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(content).build(),
      AudioFormat.Builder()
        .setSampleRate(RATE)
        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
        .build(),
      bytes,
      mode,
      AudioManager.AUDIO_SESSION_ID_GENERATE,
    )
    audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
      .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
      ?.let { opened.preferredDevice = it }
    try {
      if (volume == null) volume = audio.getStreamVolume(AudioManager.STREAM_ALARM)
      audio.setStreamVolume(AudioManager.STREAM_ALARM, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0)
    } catch (_: SecurityException) {
      // Do not disturb may forbid it: as loud as it is, then.
    }
    track = opened
    return opened
  }

  fun ring(context: Context, viewer: String) {
    begin(context, viewer, ring = true)
    if (track != null) return
    val sound = tones()
    try {
      open(context, sound.size * 2, AudioTrack.MODE_STATIC, AudioAttributes.CONTENT_TYPE_SONIFICATION).apply {
        write(sound, 0, sound.size)
        setLoopPoints(0, sound.size, -1)
        play()
      }
      ringing = true
    } catch (error: Exception) {
      stop()
      throw error
    }
  }

  /** Two notes three times, and a pause to listen for them. */
  private fun tones(): ShortArray {
    val note = RATE / 8
    val sound = ShortArray(RATE * 3 / 2)
    for (index in 0 until note * 6) {
      val pitch = if (index / note % 2 == 0) 1_600.0 else 2_100.0
      // Eased at both ends, or it clicks.
      val ease = sin(PI * (index % note) / note)
      sound[index] = (sin(2 * PI * pitch * index / RATE) * ease * 30_000).toInt().toShort()
    }
    return sound
  }

  /** The next piece of the voice: 16-bit mono at 16 kHz, base64. */
  fun say(context: Context, viewer: String, sound: String) {
    val piece = Base64.decode(sound, Base64.DEFAULT)
    begin(context, viewer, ring = false)
    try {
      val voice = track ?: open(context, RATE * 2 * 2, AudioTrack.MODE_STREAM, AudioAttributes.CONTENT_TYPE_SPEECH).apply {
        gaps = -1
        play()
      }
      // A little silence first, and again after every gap: an uneven network
      // then breaks the voice once, not at each piece.
      if (voice.underrunCount != gaps) {
        gaps = voice.underrunCount
        val ahead = ByteArray(RATE * 2 * 3 / 10)
        voice.write(ahead, 0, ahead.size, AudioTrack.WRITE_NON_BLOCKING)
      }
      // What does not fit is late by two seconds already: let it go.
      voice.write(piece, 0, piece.size - piece.size % 2, AudioTrack.WRITE_NON_BLOCKING)
    } catch (error: Exception) {
      stop()
      throw error
    }
  }

  fun stop() {
    main.removeCallbacks(over)
    track?.let {
      try {
        it.pause()
        it.flush()
      } catch (_: IllegalStateException) {
        // It never started.
      }
      it.release()
    }
    track = null
    ringing = false
    val context = appContext ?: return
    volume?.let {
      val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
      try {
        audio.setStreamVolume(AudioManager.STREAM_ALARM, it, 0)
      } catch (_: SecurityException) {
        // It was not changed either.
      }
    }
    volume = null
    if (from == null) return
    from = null
    ModuleBackgroundService.update(context)
  }

  /** The button of the notification. */
  fun quiet() {
    refusedUntil = SystemClock.elapsedRealtime() + REFUSED_MS
    stop()
  }
}
