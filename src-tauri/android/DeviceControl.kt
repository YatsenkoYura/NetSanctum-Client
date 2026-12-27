package dev.netsanctum.desktop

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import android.os.SystemClock
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.view.KeyEvent
import androidx.core.app.NotificationManagerCompat
import app.tauri.plugin.JSObject

/**
 * The Android side of the module `devices`: what a trusted device sees here and
 * the player it controls. Who may ask is decided in the core, `devices/link.rs`.
 */
internal object DeviceControl {
  private var wifiLock: WifiManager.WifiLock? = null

  /** Without it the Wi-Fi of a dark screen answers seconds late. */
  fun keepWifi(context: Context, on: Boolean) {
    if (!on) {
      wifiLock?.takeIf { it.isHeld }?.release()
      wifiLock = null
      return
    }
    if (wifiLock?.isHeld == true) return
    val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
    @Suppress("DEPRECATION")
    wifiLock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "Netsanctum:Devices").apply {
      setReferenceCounted(false)
      acquire()
    }
  }

  fun info(context: Context): JSObject {
    val battery = context.getSystemService(Context.BATTERY_SERVICE) as BatteryManager
    val level = battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
    val storage = StatFs(context.filesDir.path)
    return JSObject().apply {
      put("model", model())
      if (level in 0..100) put("battery", level)
      put("charging", battery.isCharging)
      put("storage_free", storage.availableBytes)
      put("storage_total", storage.totalBytes)
    }
  }

  fun model(): String {
    val maker = Build.MANUFACTURER.replaceFirstChar { it.uppercase() }
    return if (Build.MODEL.startsWith(maker, ignoreCase = true)) Build.MODEL else "$maker ${Build.MODEL}"
  }

  fun seesTitles(context: Context): Boolean =
    context.packageName in NotificationManagerCompat.getEnabledListenerPackages(context)

  /**
   * The player a command reaches: one that plays, or the first of the system's
   * order, the most recent. [own] is the client's own, known without any access.
   */
  private fun player(context: Context, own: MediaController?): MediaController? {
    val all = if (seesTitles(context)) {
      try {
        val manager = context.getSystemService(Context.MEDIA_SESSION_SERVICE) as MediaSessionManager
        manager.getActiveSessions(ComponentName(context, MediaTitlesListener::class.java))
      } catch (_: SecurityException) {
        // Taken away a moment ago.
        listOfNotNull(own)
      }
    } else {
      listOfNotNull(own)
    }
    return all.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PLAYING } ?: all.firstOrNull()
  }

  private fun audio(context: Context) = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager

  /** Something else plays, and there is no access to say what. */
  private fun isHiddenPlayer(context: Context, player: MediaController?): Boolean =
    !seesTitles(context) &&
      audio(context).isMusicActive &&
      player?.playbackState?.state != PlaybackState.STATE_PLAYING

  fun media(context: Context, own: MediaController?): JSObject {
    val audio = audio(context)
    val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
    val volume = audio.getStreamVolume(AudioManager.STREAM_MUSIC) * 100 / max
    val player = player(context, own)
    val answer = JSObject().put("volume", volume)
    if (player == null || isHiddenPlayer(context, player)) {
      return answer.put("playing", audio.isMusicActive)
    }
    val state = player.playbackState
    val metadata = player.metadata
    val playing = state?.state == PlaybackState.STATE_PLAYING
    answer.put("app", appName(context, player.packageName))
    answer.put("playing", playing)
    metadata?.getString(MediaMetadata.METADATA_KEY_TITLE)?.let { answer.put("title", it) }
    val artist = metadata?.getString(MediaMetadata.METADATA_KEY_ARTIST)
      ?: metadata?.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST)
    artist?.let { answer.put("artist", it) }
    metadata?.getLong(MediaMetadata.METADATA_KEY_DURATION)?.takeIf { it > 0 }
      ?.let { answer.put("duration", it / 1_000.0) }
    if (state != null && state.position >= 0) {
      // The position is as of its last change.
      val since = if (playing) SystemClock.elapsedRealtime() - state.lastPositionUpdateTime else 0L
      answer.put("position", (state.position + since * state.playbackSpeed) / 1_000.0)
    }
    return answer
  }

  private fun appName(context: Context, name: String): String = try {
    val packages = context.packageManager
    packages.getApplicationLabel(packages.getApplicationInfo(name, 0)).toString()
  } catch (_: Exception) {
    // Android 11 and later hide most packages from each other.
    name.substringAfterLast('.')
  }

  fun command(context: Context, own: MediaController?, act: String, value: Double?) {
    val audio = audio(context)
    if (act == "volume") {
      val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
      val level = Math.round((value ?: return).coerceIn(0.0, 100.0) * max / 100.0).toInt()
      audio.setStreamVolume(AudioManager.STREAM_MUSIC, level, 0)
      return
    }
    val player = player(context, own)
    if (player != null && !isHiddenPlayer(context, player)) {
      val controls = player.transportControls
      when (act) {
        "play" -> controls.play()
        "pause" -> controls.pause()
        "next" -> controls.skipToNext()
        "previous" -> controls.skipToPrevious()
        "seek" -> controls.seekTo(((value ?: return) * 1_000).toLong())
      }
      return
    }
    // As the buttons of a headset: they reach the last player, whichever it is.
    val key = when (act) {
      "play" -> KeyEvent.KEYCODE_MEDIA_PLAY
      "pause" -> KeyEvent.KEYCODE_MEDIA_PAUSE
      "next" -> KeyEvent.KEYCODE_MEDIA_NEXT
      "previous" -> KeyEvent.KEYCODE_MEDIA_PREVIOUS
      else -> return
    }
    audio.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, key))
    audio.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_UP, key))
  }

  fun needs(context: Context): JSObject {
    val power = context.getSystemService(Context.POWER_SERVICE) as PowerManager
    return JSObject().apply {
      put("titles", !seesTitles(context))
      put("senses", DeviceSenses.needsPerson(context))
      put("battery", !power.isIgnoringBatteryOptimizations(context.packageName))
    }
  }

  fun openSettings(context: Context, page: String) {
    val action = when (page) {
      "titles" -> Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS
      "battery" -> Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS
      else -> return
    }
    context.startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
  }
}

/**
 * Android tells about the players of other apps only to an app with a
 * notification listener. This one is empty on purpose: no notification is read.
 */
class MediaTitlesListener : NotificationListenerService()
