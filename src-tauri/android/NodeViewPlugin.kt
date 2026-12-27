package dev.netsanctum.desktop

import android.app.Activity
import android.app.AlertDialog
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.PictureInPictureParams
import android.app.Service
import android.Manifest
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.Icon
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.ParcelFileDescriptor
import android.os.Build
import android.os.IBinder
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.text.TextUtils
import android.util.Base64
import android.util.Rational
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.GridLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.PopupWindow
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.webkit.ProfileStore
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.ScriptHandler
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import app.tauri.plugin.PluginManager
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.lang.ref.WeakReference
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyStore
import java.util.Locale
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

// The client's language, set by the core at every start. What goes to the core
// with `reject` stays Russian: the interface translates it (`src/lib/en.json`).
@Volatile
private var english = false

internal fun tr(russian: String, inEnglish: String): String = if (english) inEnglish else russian

@InvokeArg
class HoldDevicesArgs {
  var held: Boolean = false
  var stopped: Channel? = null
}

@InvokeArg
class DeviceMediaArgs {
  lateinit var act: String
  var value: Double? = null
}

@InvokeArg
class DeviceTabArgs {
  var id: Int = 0
  var command: String? = null
  var script: String = ""
  var viewer: String = ""
}

@InvokeArg
class HoldSensesArgs {
  var microphone: Boolean = false
  var camera: Boolean = false
  /** Needs nothing to be ready. */
  var speaker: Boolean = false
}

@InvokeArg
class DeviceSenseArgs {
  /** `listen` or `look`. */
  lateinit var sense: String
  var viewer: String = ""
  var after: Long? = null
  var front: Boolean = false
  var stop: Boolean = false
}

@InvokeArg
class DeviceVoiceArgs {
  /** `ring`, `say` or `stop`. */
  lateinit var voice: String
  var viewer: String = ""
  var sound: String = ""
}

@InvokeArg
class DeviceSettingsArgs {
  var open: String? = null
}

@InvokeArg
class LanguageArgs {
  lateinit var language: String
}

@InvokeArg
class OpenNodeArgs {
  lateinit var nodeUrl: String
  lateinit var nodeOrigin: String
  lateinit var moduleId: String
  lateinit var moduleTitle: String
  lateinit var modulePath: String
  lateinit var cookieName: String
  lateinit var cookieValue: String
  var themeId: String = ""
  var themeVars: String = ""
  /** An installed module: nothing beyond its own pages, whatever the app may do. */
  var restricted: Boolean = false
  /** It may open web pages in tabs of its own, see WebTabs. */
  var web: Boolean = false
  /** It may hear the microphone; the system still asks for the app itself. */
  var microphone: Boolean = false
  /** It may see through the camera, the same way. */
  var camera: Boolean = false
  /** It may know where the device is, the same way. */
  var location: Boolean = false
  /** A tab of its own even if one with the same page is open. */
  var newTab: Boolean = false
}

@InvokeArg
class BackgroundArgs {
  lateinit var id: String
  lateinit var title: String
  lateinit var url: String
  lateinit var origin: String
  lateinit var cookieValue: String
}

@InvokeArg
class CloseBackgroundArgs {
  /** Empty for every one. */
  var id: String = ""
}

@InvokeArg
class TabArgs {
  /** One tab by its key (`module:<id>`, `package`, `node:<path>`)… */
  var key: String = ""
  /** …every tab whose key starts with this… */
  var prefix: String = ""
  /** …or one by its number, as the shell got it. */
  var id: Int = 0
}

@InvokeArg
class WebArgs {
  /** The installed module whose tabs these are. */
  var module: String = ""
  var command: String = ""
  var maxTabs: Int = 0
  var forget: String = ""
  /** Where files from the sites go, see WebDownloads; empty refuses them. */
  var downloads: String = ""
}

@InvokeArg
class DownloadNotificationArgs {
  lateinit var status: String
  var progress: Double = 0.0
  lateinit var message: String
}

@InvokeArg
class CreateShortcutArgs {
  lateinit var nodeOrigin: String
  lateinit var moduleId: String
  lateinit var moduleTitle: String
  lateinit var modulePath: String
  lateinit var name: String
  lateinit var iconText: String
}

@InvokeArg
class MulticastLockArgs {
  var held: Boolean = false
}

@InvokeArg
class VaultKeyArgs {
  lateinit var value: String
}

@InvokeArg
class PublishFileArgs {
  lateinit var path: String
  lateinit var relativePath: String
}

@InvokeArg
class SaveNspArgs {
  lateinit var path: String
  lateinit var fileName: String
}

private class BackgroundMediaWebView(context: Context) : WebView(context) {
  var preserveMediaWhenHidden = true

  override fun onWindowVisibilityChanged(visibility: Int) {
    val effectiveVisibility = if (preserveMediaWhenHidden && visibility != View.VISIBLE) {
      View.VISIBLE
    } else {
      visibility
    }
    super.onWindowVisibilityChanged(effectiveVisibility)
  }
}

@TauriPlugin
class NodeViewPlugin(private val activity: Activity) : Plugin(activity) {
  private var shellWebView: WebView? = null
  /** Sets the shell's insets again on every page load of it. */
  private var insetScript: ScriptHandler? = null
  private var lastInsets = ""
  private var activeNodeContainer: FrameLayout? = null
  private var webTabs: WebTabs? = null
  private var lastWebTab = 0
  private var handleActiveNodeBack: (() -> Boolean)? = null
  private var setActiveNodePipMode: ((Boolean) -> Unit)? = null
  private var notificationPermissionRequested = false
  private var pendingAudioRequest: PermissionRequest? = null
  private var pendingLocation: Pair<String, GeolocationPermissions.Callback>? = null
  /** Open tabs, in the order they were opened. */
  private val tabs = ArrayList<NodeTab>()
  private var shownTab: NodeTab? = null
  private var nextTabId = 1
  private var switcher: FrameLayout? = null
  private var pendingShortcutNode: String? = null
  private var pendingShortcutModule: String? = null
  private var pendingShortcutTitle: String? = null
  private var pendingShortcutPath: String? = null
  private var mediaSession: MediaSession? = null
  private var mediaWebView: WebView? = null
  private var mediaTitle = "Netsanctum Client"
  private var mediaSubtitle = "Media"
  private var mediaArtwork: Bitmap? = null
  private var mediaArtworkSource: Bitmap? = null
  private var mediaArtworkUrl: String? = null
  private var mediaPlaying = false
  private var mediaIsVideo = false
  private var mediaBackgroundAllowed = true
  private var mediaVideoWidth = 16
  private var mediaVideoHeight = 9
  private var activityPaused = false
  private var backgroundPlaybackExpected = false
  private var backgroundResumeAttempts = 0
  private var mediaPositionMs = 0L
  private var mediaDurationMs = -1L
  private var mediaPlaybackRate = 1f
  private var mediaWakeLock: PowerManager.WakeLock? = null
  private var multicastLock: WifiManager.MulticastLock? = null
  private var mediaServiceStarted = false
  @Volatile private var downloadServiceStarted = false
  @Volatile private var downloadNotification: Notification? = null
  private val mediaHandler = Handler(Looper.getMainLooper())
  private val stopMediaService = Runnable {
    mediaServiceStarted = false
    MediaPlaybackService.stopPlayback()
  }
  private val releaseInactiveMedia = Runnable {
    if (!mediaPlaying) releaseMedia()
  }
  private val resumeBackgroundMedia = object : Runnable {
    override fun run() {
      if (
        activityPaused &&
        backgroundPlaybackExpected &&
        mediaBackgroundAllowed &&
        backgroundResumeAttempts > 0
      ) {
        backgroundResumeAttempts -= 1
        controlMedia("play")
        if (backgroundResumeAttempts > 0) mediaHandler.postDelayed(this, 1_000)
      }
    }
  }
  private val artworkExecutor = Executors.newSingleThreadExecutor()
  private val fileExecutor = Executors.newSingleThreadExecutor()
  private var pendingIncomingNsp: File? = null

  override fun load(webView: WebView) {
    shellWebView = webView
    activePlugin = WeakReference(this)
    BackgroundModules.changed = { then -> activity.runOnUiThread { applyProxy(then) } }
    BackgroundModules.attachAll(activity)
    // The activity is edge to edge: the shell draws under the system bars and
    // keeps its content clear of them by these. The WebView itself reports
    // none through `env(safe-area-inset-*)` on most versions.
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
      )
      shareInsets(view as WebView, bars.top, bars.right, bars.bottom, bars.left)
      insets
    }
    ViewCompat.requestApplyInsets(webView)
    createNotificationChannels()
    captureShortcut(activity.intent)
    captureIncomingNsp(activity.intent)
  }

  override fun onNewIntent(intent: Intent) {
    if (handleMediaIntent(intent.action)) return
    if (captureIncomingNsp(intent)) {
      activity.runOnUiThread { goHome() }
      return
    }
    // A tap on the media or download notification arrives here as a plain
    // launcher intent: bringing the activity forward is all it should do.
    if (!captureShortcut(intent)) return
    activity.runOnUiThread {
      goHome()
      dispatchPendingShortcut()
    }
  }

  @Command
  fun createShortcut(invoke: Invoke) {
    val args = invoke.parseArgs(CreateShortcutArgs::class.java)
    val error = createPinnedShortcut(
      args.nodeOrigin,
      args.moduleId,
      args.moduleTitle,
      args.modulePath,
      args.name,
      args.iconText,
    )
    if (error == null) {
      invoke.resolve()
    } else {
      invoke.reject(error)
    }
  }

  @Command
  fun takeShortcut(invoke: Invoke) {
    val nodeOrigin = pendingShortcutNode
    val moduleId = pendingShortcutModule
    val moduleTitle = pendingShortcutTitle
    val modulePath = pendingShortcutPath
    if (nodeOrigin == null || moduleId == null || moduleTitle == null || modulePath == null) {
      invoke.resolve()
      return
    }
    pendingShortcutNode = null
    pendingShortcutModule = null
    pendingShortcutTitle = null
    pendingShortcutPath = null
    invoke.resolve(JSObject().apply {
      put("nodeOrigin", nodeOrigin)
      put("moduleId", moduleId)
      put("moduleTitle", moduleTitle)
      put("modulePath", modulePath)
    })
  }

  /**
   * Let the user pick an `.nsp` anywhere the system picker reaches (device
   * storage, SD card, Drive, …) and hand Rust a private copy of it. Resolves
   * with `{ path }`, or with nothing when the picker was dismissed.
   */
  @Command
  fun pickNspFile(invoke: Invoke) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      // .nsp has no registered MIME type, so the picker cannot filter by it;
      // Rust checks the container format before importing anything.
      type = "*/*"
      putExtra(
        Intent.EXTRA_MIME_TYPES,
        arrayOf("application/octet-stream", "application/x-netsanctum-package", "*/*"),
      )
    }
    activity.runOnUiThread {
      try {
        PluginManager.startActivityForResult(intent) { result ->
          val uri = result.data?.data
          if (result.resultCode != Activity.RESULT_OK || uri == null) {
            invoke.resolve()
            return@startActivityForResult
          }
          fileExecutor.execute {
            try {
              val copy = DeviceFiles.copyIntoCache(activity, uri)
              invoke.resolve(JSObject().apply { put("path", copy.absolutePath) })
            } catch (error: Exception) {
              invoke.reject("Не удалось прочитать файл: ${error.message}")
            }
          }
        }
      } catch (_: ActivityNotFoundException) {
        invoke.reject("На устройстве нет приложения для выбора файлов")
      }
    }
  }

  /**
   * Pick any number of documents to send over the LAN. Each comes back as an
   * open descriptor handed over to Rust (`fd`, no copy made), or, when the
   * provider cannot say how big it is, as a private copy (`path`). Resolves
   * with `{ files }`, or with nothing when the picker was dismissed.
   */
  @Command
  fun pickFiles(invoke: Invoke) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      type = "*/*"
      putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    }
    activity.runOnUiThread {
      try {
        PluginManager.startActivityForResult(intent) { result ->
          val data = result.data
          val clip = data?.clipData
          val uris = if (clip != null) {
            (0 until clip.itemCount).map { clip.getItemAt(it).uri }
          } else {
            listOfNotNull(data?.data)
          }
          if (result.resultCode != Activity.RESULT_OK || uris.isEmpty()) {
            invoke.resolve()
            return@startActivityForResult
          }
          fileExecutor.execute {
            val detached = mutableListOf<Int>()
            try {
              val files = JSArray()
              for (uri in uris) {
                val item = JSObject()
                item.put("name", DeviceFiles.displayName(activity, uri) ?: "file")
                val descriptor = activity.contentResolver.openFileDescriptor(uri, "r")
                  ?: throw IOException("the document cannot be read")
                val size = descriptor.statSize
                if (size >= 0) {
                  val fd = descriptor.detachFd()
                  detached.add(fd)
                  item.put("fd", fd)
                  item.put("size", size)
                } else {
                  descriptor.close()
                  val copy = DeviceFiles.copyAnyIntoCache(activity, uri)
                  item.put("path", copy.absolutePath)
                  item.put("size", copy.length())
                }
                files.put(item)
              }
              invoke.resolve(JSObject().apply { put("files", files) })
            } catch (error: Exception) {
              detached.forEach { fd -> runCatching { ParcelFileDescriptor.adoptFd(fd).close() } }
              invoke.reject("Не удалось открыть файл: ${error.message}")
            }
          }
        }
      } catch (_: ActivityNotFoundException) {
        invoke.reject("На устройстве нет приложения для выбора файлов")
      }
    }
  }

  /** Put a file received over the LAN into Download/NetSanctum. */
  @Command
  fun publishReceivedFile(invoke: Invoke) {
    val args = invoke.parseArgs(PublishFileArgs::class.java)
    val source = File(args.path)
    if (!DeviceFiles.isAppOwned(activity, source)) {
      invoke.reject("Invalid received file")
      return
    }
    fileExecutor.execute {
      try {
        val location = DeviceFiles.publishReceived(activity, source, args.relativePath)
        invoke.resolve(JSObject().apply { put("location", location) })
      } catch (error: Exception) {
        invoke.reject("Не удалось сохранить в «Загрузки»: ${error.message}")
      }
    }
  }

  /** The `.nsp` another app asked us to open, copied into the cache, once. */
  @Command
  fun takeIncomingNsp(invoke: Invoke) {
    val file = synchronized(this) {
      pendingIncomingNsp.also { pendingIncomingNsp = null }
    }
    if (file == null || !file.isFile) {
      invoke.resolve()
      return
    }
    invoke.resolve(JSObject().apply { put("path", file.absolutePath) })
  }

  /**
   * Publish an exported container the Rust side wrote into app storage. On
   * Android 10+ it lands in Download/NetSanctum without any prompt; older
   * Android shows the system "save as" picker. Resolves with `{ location }`,
   * or with nothing when the user dismissed that picker.
   */
  @Command
  fun saveNspToDevice(invoke: Invoke) {
    val args = invoke.parseArgs(SaveNspArgs::class.java)
    val source = File(args.path)
    if (!DeviceFiles.isAppOwned(activity, source)) {
      invoke.reject("Invalid export source")
      return
    }
    val fileName = DeviceFiles.safeNspName(args.fileName)
    if (DeviceFiles.canPublishToDownloads) {
      fileExecutor.execute {
        try {
          val location = DeviceFiles.publishToDownloads(activity, source, fileName)
          invoke.resolve(JSObject().apply { put("location", location) })
        } catch (error: Exception) {
          invoke.reject("Не удалось сохранить в «Загрузки»: ${error.message}")
        }
      }
      return
    }
    val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      type = "application/octet-stream"
      putExtra(Intent.EXTRA_TITLE, fileName)
    }
    activity.runOnUiThread {
      try {
        PluginManager.startActivityForResult(intent) { result ->
          val target = result.data?.data
          if (result.resultCode != Activity.RESULT_OK || target == null) {
            invoke.resolve()
            return@startActivityForResult
          }
          fileExecutor.execute {
            try {
              DeviceFiles.copyToDocument(activity, source, target)
              val shown = DeviceFiles.displayName(activity, target) ?: fileName
              invoke.resolve(JSObject().apply { put("location", shown) })
            } catch (error: Exception) {
              invoke.reject("Не удалось сохранить файл: ${error.message}")
            }
          }
        }
      } catch (_: ActivityNotFoundException) {
        invoke.reject("На устройстве нет приложения для сохранения файлов")
      }
    }
  }

  /**
   * An "open with" / "share to" intent carrying a document: copy it while the
   * one-off read grant is alive, then tell the shell there is a package to take.
   */
  private fun captureIncomingNsp(intent: Intent?): Boolean {
    val uri = DeviceFiles.documentFromIntent(intent) ?: return false
    intent?.action = null
    fileExecutor.execute {
      try {
        val copy = DeviceFiles.copyIntoCache(activity, uri)
        synchronized(this) {
          pendingIncomingNsp?.parentFile?.deleteRecursively()
          pendingIncomingNsp = copy
        }
        shellWebView?.post {
          shellWebView?.evaluateJavascript(
            "window.dispatchEvent(new CustomEvent('netsanctum-incoming-nsp'))",
            null,
          )
        }
      } catch (error: Exception) {
        activity.runOnUiThread {
          Toast.makeText(activity, tr("Не удалось открыть файл: ${error.message}", "Could not open the file: ${error.message}"), Toast.LENGTH_LONG).show()
        }
      }
    }
    return true
  }

  /**
   * `<input type="file">` in a node page. Without this the WebView silently
   * ignores the tap; with it the system picker opens and the page receives
   * the chosen documents through their one-off content:// grants.
   */
  private fun showNodeFileChooser(
    callback: ValueCallback<Array<Uri>>,
    params: WebChromeClient.FileChooserParams,
  ): Boolean {
    val intent = try {
      params.createIntent()
    } catch (_: Exception) {
      Intent(Intent.ACTION_GET_CONTENT).apply {
        addCategory(Intent.CATEGORY_OPENABLE)
        type = "*/*"
      }
    }
    if (params.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE) {
      intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    }
    try {
      PluginManager.startActivityForResult(intent) { result ->
        if (result.resultCode != Activity.RESULT_OK) {
          callback.onReceiveValue(null)
          return@startActivityForResult
        }
        val data = result.data
        val clip = data?.clipData
        val uris = if (clip != null && clip.itemCount > 0) {
          Array(clip.itemCount) { clip.getItemAt(it).uri }
        } else {
          WebChromeClient.FileChooserParams.parseResult(result.resultCode, data)
        }
        callback.onReceiveValue(uris)
      }
    } catch (_: ActivityNotFoundException) {
      callback.onReceiveValue(null)
      Toast.makeText(activity, tr("На устройстве нет приложения для выбора файлов", "This device has no app for choosing files"), Toast.LENGTH_LONG).show()
    }
    return true
  }

  @Command
  fun storeVaultKey(invoke: Invoke) {
    try {
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.ENCRYPT_MODE, getOrCreateVaultKey())
      val encrypted = cipher.doFinal(invoke.parseArgs(VaultKeyArgs::class.java).value.toByteArray())
      activity.getSharedPreferences(VAULT_PREFS, Activity.MODE_PRIVATE).edit()
        .putString("iv", Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
        .putString("value", Base64.encodeToString(encrypted, Base64.NO_WRAP))
        .apply()
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject("Could not protect the vault key: ${error.message}")
    }
  }

  @Command
  fun loadVaultKey(invoke: Invoke) {
    try {
      val preferences = activity.getSharedPreferences(VAULT_PREFS, Activity.MODE_PRIVATE)
      val iv = preferences.getString("iv", null)
      val encrypted = preferences.getString("value", null)
      if (iv == null || encrypted == null) {
        invoke.resolve()
        return
      }
      val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      val key = keyStore.getKey(VAULT_KEY_ALIAS, null) as? SecretKey
      if (key == null) {
        invoke.resolve()
        return
      }
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)))
      val value = String(cipher.doFinal(Base64.decode(encrypted, Base64.NO_WRAP)))
      invoke.resolve(JSObject().apply { put("value", value) })
    } catch (_: Exception) {
      clearStoredVaultKey()
      invoke.resolve()
    }
  }

  @Command
  fun clearVaultKey(invoke: Invoke) {
    clearStoredVaultKey()
    invoke.resolve()
  }

  /** Wi-Fi drops incoming broadcasts, LAN discovery among them, unless this is held. */
  @Command
  fun setMulticastLock(invoke: Invoke) {
    try {
      if (invoke.parseArgs(MulticastLockArgs::class.java).held) {
        val lock = multicastLock
          ?: (activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
            .createMulticastLock("Netsanctum:LanDiscovery")
            .apply { setReferenceCounted(false) }
            .also { multicastLock = it }
        lock.acquire()
      } else {
        multicastLock?.takeIf { it.isHeld }?.release()
        multicastLock = null
      }
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject("Could not change the multicast lock: ${error.message}")
    }
  }

  /** The module `devices` is on or off, see `BackgroundModules.holdDevices`. */
  @Command
  fun holdDevices(invoke: Invoke) {
    val args = invoke.parseArgs(HoldDevicesArgs::class.java)
    val stopped = args.stopped
    BackgroundModules.holdDevices(
      activity.applicationContext,
      if (args.held) ({ stopped?.send(JSObject()) }) else null,
    )
    invoke.resolve()
  }

  @Command
  fun deviceInfo(invoke: Invoke) = onDevice(invoke) { DeviceControl.info(activity) }

  @Command
  fun deviceMedia(invoke: Invoke) =
    onDevice(invoke) { DeviceControl.media(activity, mediaSession?.controller) }

  @Command
  fun deviceMediaCommand(invoke: Invoke) {
    val args = invoke.parseArgs(DeviceMediaArgs::class.java)
    onDevice(invoke) {
      DeviceControl.command(activity, mediaSession?.controller, args.act, args.value)
      JSObject()
    }
  }

  @Command
  fun deviceTabs(invoke: Invoke) = onDevice(invoke) { JSObject().apply { put("tabs", tabList()) } }

  @Command
  fun deviceTabCommand(invoke: Invoke) {
    val args = invoke.parseArgs(DeviceTabArgs::class.java)
    onDevice(invoke) {
      val tab = tabs.find { it.id == args.id } ?: throw IllegalStateException("Вкладку уже закрыли")
      when (args.command) {
        "show" -> showTab(tab)
        "close" -> {
          val wasShown = tab === shownTab
          closeTab(tab)
          if (wasShown) goHome()
        }
      }
      JSObject()
    }
  }

  /** A trusted device looks at a tab: run its question in the page. */
  @Command
  fun deviceTabRun(invoke: Invoke) {
    val args = invoke.parseArgs(DeviceTabArgs::class.java)
    activity.runOnUiThread {
      val tab = tabs.find { it.id == args.id }
      val webView = tab?.view?.webView
      if (webView == null) {
        invoke.reject(if (tab == null) "Вкладку уже закрыли" else "Вкладка спит: откройте её")
        return@runOnUiThread
      }
      BackgroundModules.watched(activity.applicationContext, args.viewer)
      webView.evaluateJavascript(args.script) { value ->
        invoke.resolve(JSObject().apply { put("value", value ?: "null") })
      }
    }
  }

  /** Some device is allowed the microphone or the camera, see [DeviceSenses]. */
  @Command
  fun holdSenses(invoke: Invoke) {
    val args = invoke.parseArgs(HoldSensesArgs::class.java)
    DeviceSenses.want(activity, args.microphone, args.camera)
    invoke.resolve()
  }

  @Command
  fun deviceSenses(invoke: Invoke) = onDevice(invoke) { DeviceSenses.state(activity) }

  @Command
  fun deviceSense(invoke: Invoke) {
    val args = invoke.parseArgs(DeviceSenseArgs::class.java)
    onDevice(invoke) {
      when (args.sense) {
        "listen" -> DeviceSenses.listen(activity, args.viewer, args.after, args.stop)
        "look" -> DeviceSenses.look(activity, args.viewer, args.front, args.after ?: 0, args.stop)
        else -> throw IllegalArgumentException("Неизвестная команда")
      }
    }
  }

  @Command
  fun deviceVoice(invoke: Invoke) {
    val args = invoke.parseArgs(DeviceVoiceArgs::class.java)
    onDevice(invoke) {
      when (args.voice) {
        "ring" -> DeviceVoice.ring(activity, args.viewer)
        "say" -> DeviceVoice.say(activity, args.viewer, args.sound)
        "stop" -> DeviceVoice.stop()
        else -> throw IllegalArgumentException("Неизвестная команда")
      }
      JSObject()
    }
  }

  @Command
  fun deviceSettings(invoke: Invoke) {
    val page = invoke.parseArgs(DeviceSettingsArgs::class.java).open
    onDevice(invoke) {
      if (page == "senses") DeviceSenses.enable(activity)
      else if (page != null) DeviceControl.openSettings(activity, page)
      DeviceControl.needs(activity)
    }
  }

  /** On the main thread, where the player's state is kept. */
  private fun onDevice(invoke: Invoke, work: () -> JSObject) {
    activity.runOnUiThread {
      try {
        invoke.resolve(work())
      } catch (error: Exception) {
        invoke.reject("${error.message}")
      }
    }
  }

  /** The system bars, in CSS pixels, as `--ns-inset-*` of the shell's root. */
  private fun shareInsets(webView: WebView, top: Int, right: Int, bottom: Int, left: Int) {
    val density = activity.resources.displayMetrics.density
    fun css(pixels: Int) = "${(pixels / density).toInt()}px"
    val values = listOf("top" to top, "right" to right, "bottom" to bottom, "left" to left)
      .joinToString(";") { (side, pixels) -> "s.setProperty('--ns-inset-$side','${css(pixels)}')" }
    if (values == lastInsets) return
    lastInsets = values
    val script = "(()=>{const s=document.documentElement.style;$values})()"
    webView.evaluateJavascript(script, null)
    if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      insetScript?.remove()
      insetScript = WebViewCompat.addDocumentStartJavaScript(webView, script, setOf("*"))
    }
  }

  /** A hidden copy of an installed module, see `BackgroundModules`. */
  @Command
  fun openBackground(invoke: Invoke) {
    val args = invoke.parseArgs(BackgroundArgs::class.java)
    val url = Uri.parse(args.url)
    val origin = Uri.parse(args.origin)
    if (
      url.scheme != "http" || url.host != "127.0.0.1" ||
      origin.scheme != "http" || origin.host != "127.0.0.1" || origin.port != url.port ||
      args.cookieValue.isEmpty() ||
      args.cookieValue.any { it == ';' || it == '\r' || it == '\n' || it == ' ' }
    ) {
      invoke.reject("Invalid background module")
      return
    }
    BackgroundModules.open(activity, args.id, args.title, args.url, args.origin, args.cookieValue)
    invoke.resolve()
  }

  @Command
  fun closeBackground(invoke: Invoke) {
    val args = invoke.parseArgs(CloseBackgroundArgs::class.java)
    BackgroundModules.close(args.id.ifEmpty { null })
    invoke.resolve()
  }

  /**
   * The app has one proxy override for all its views. It holds the module on
   * the screen and the hidden copies to their own addresses, which connect
   * directly while anything else goes to a gateway that refuses it. It is off
   * while the node or a module with `web` is on the screen: they need the
   * network, and the hidden copies then have only their content policy.
   */
  private fun applyProxy(then: () -> Unit) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
      then()
      return
    }
    val alive = tabs.filter { it.view != null }
    val needsNet = alive.any { !it.isolated }
    val origins = alive.filter { it.isolated }.mapNotNull { it.view?.origin } + BackgroundModules.origins()
    val controller = ProxyController.getInstance()
    if (needsNet || origins.isEmpty()) {
      controller.clearProxyOverride({ activity.runOnUiThread(it) }, { then() })
      return
    }
    val config = ProxyConfig.Builder().addProxyRule(origins.first())
    for (origin in origins) {
      Uri.parse(origin).encodedAuthority?.let { config.addBypassRule(it) }
    }
    controller.setProxyOverride(config.build(), { activity.runOnUiThread(it) }, { then() })
  }

  @Command
  fun setLanguage(invoke: Invoke) {
    english = invoke.parseArgs(LanguageArgs::class.java).language == "en"
    // The channels are named in the system's settings: the same id, a new name.
    createNotificationChannels()
    invoke.resolve()
  }

  @Command
  fun notifyDownload(invoke: Invoke) {
    val args = invoke.parseArgs(DownloadNotificationArgs::class.java)
    val finished = args.status != "downloading"
    val title = when (args.status) {
      "ready" -> tr("Package сохранён", "Package saved")
      "failed" -> tr("Ошибка сохранения", "Saving failed")
      "cancelled" -> tr("Сохранение отменено", "Saving cancelled")
      else -> tr("Сохранение package", "Saving the package")
    }
    val notification = NotificationCompat.Builder(activity, DOWNLOAD_CHANNEL)
      .setSmallIcon(activity.applicationInfo.icon)
      .setContentTitle(title)
      .setContentText(args.message)
      .setOnlyAlertOnce(true)
      .setOngoing(!finished)
      .setAutoCancel(finished)
    if (finished) {
      notification.setProgress(0, 0, false)
    } else {
      notification.setProgress(100, (args.progress.coerceIn(0.0, 1.0) * 100).toInt(), false)
    }
    val built = notification.build()

    if (finished) {
      // The save is over: let go of the service and its wake lock first, so
      // the final notification replaces the ongoing one instead of being
      // swallowed by the service shutting down.
      downloadServiceStarted = false
      downloadNotification = null
      DownloadService.stopDownload()
      activity.stopService(Intent(activity, DownloadService::class.java))
      if (args.status == "cancelled") {
        NotificationManagerCompat.from(activity).cancel(DOWNLOAD_NOTIFICATION_ID)
        invoke.resolve()
        return
      }
    } else {
      // A save must outlive the screen turning off and the app leaving the
      // foreground: a foreground service keeps the process alive and, with its
      // wake lock, the network awake. It runs even when the notification
      // permission is refused; the user just does not see the notification.
      downloadNotification = built
      if (!downloadServiceStarted) {
        try {
          ContextCompat.startForegroundService(activity, Intent(activity, DownloadService::class.java))
          downloadServiceStarted = true
        } catch (_: RuntimeException) {
          // Refused when the app is already in the background; the save then
          // goes on as a plain task, as before.
        }
      }
    }

    if (
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
      ActivityCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) !=
        PackageManager.PERMISSION_GRANTED
    ) {
      invoke.resolve()
      return
    }
    NotificationManagerCompat.from(activity).notify(DOWNLOAD_NOTIFICATION_ID, built)
    invoke.resolve()
  }

  @Command
  fun open(invoke: Invoke) {
    val args = invoke.parseArgs(OpenNodeArgs::class.java)
    val nodeUri = Uri.parse(args.nodeUrl)
    val sourceNodeUri = Uri.parse(args.nodeOrigin)
    if (
      (nodeUri.scheme != "https" && nodeUri.scheme != "http") ||
      nodeUri.host.isNullOrEmpty() ||
      (sourceNodeUri.scheme != "https" && sourceNodeUri.scheme != "http") ||
      sourceNodeUri.host.isNullOrEmpty() ||
      args.cookieName !in setOf("access_token", "netsanctum_offline") ||
      args.cookieValue.isEmpty() ||
      args.cookieValue.any { it == ';' || it == '\r' || it == '\n' }
    ) {
      invoke.reject("Invalid node session")
      return
    }
    activity.runOnUiThread { openTab(args, args.newTab) }
    invoke.resolve()
  }

  /**
   * The views of one tab: what `open` used to put on the screen, kept now while
   * the person goes elsewhere. Returns how to load its page once the proxy is
   * in place, or null if it cannot be shown at all.
   */
  private fun buildTab(tab: NodeTab): TabView? {
    val args = tab.args
    val nodeUri = Uri.parse(args.nodeUrl)
    val sourceNodeUri = Uri.parse(args.nodeOrigin)
    // Cookies do not tell ports apart: each tab of the gateway has its own.
    val cookieName =
      if (args.cookieName == "netsanctum_offline") "netsanctum_offline_t${tab.id}" else args.cookieName
    return run {
      palette = org.json.JSONObject()
      val activityContent = activity.findViewById<ViewGroup>(android.R.id.content)
      val container = FrameLayout(activity).apply {
        setBackgroundColor(Color.BLACK)
        isClickable = true
        isFocusable = true
        elevation = dp(16).toFloat()
      }
      val content = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(Color.BLACK)
      }
      val customViewContainer = FrameLayout(activity).apply {
        visibility = View.GONE
        setBackgroundColor(Color.BLACK)
      }
      val toolbar = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(4), 0, dp(4), 0)
        setBackgroundColor(Color.rgb(5, 8, 7))
      }
      val webView = BackgroundMediaWebView(activity)
      webView.setBackgroundColor(Color.BLACK)
      val homeButton = toolbarButton("NC")
      val backButton = toolbarButton("<")
      val moduleButton = toolbarButton("MODULE").apply {
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
      }
      val languageButton = toolbarButton("LANG")
      val settingsButton = toolbarButton("SET")
      val tabsButton = tabCounterButton()
      toolbar.addView(homeButton)
      toolbar.addView(backButton)
      toolbar.addView(moduleButton, LinearLayout.LayoutParams(0, dp(44), 1f))
      toolbar.addView(
        tabsButton,
        LinearLayout.LayoutParams(dp(26), dp(26)).apply {
          gravity = Gravity.CENTER_VERTICAL
          setMargins(dp(8), 0, dp(8), 0)
        },
      )
      toolbar.addView(languageButton)
      toolbar.addView(settingsButton)
      tabsButton.setOnClickListener { showSwitcher() }
      swipeBetweenTabs(toolbar, tab)

      val page = FrameLayout(activity)
      page.addView(
        webView,
        FrameLayout.LayoutParams(
          ViewGroup.LayoutParams.MATCH_PARENT,
          ViewGroup.LayoutParams.MATCH_PARENT,
        ),
      )
      val loading = ProgressBar(activity)
      page.addView(
        loading,
        FrameLayout.LayoutParams(dp(40), dp(40), Gravity.CENTER),
      )
      content.addView(toolbar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(48)))
      content.addView(page, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))

      val contentLayout = FrameLayout.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT,
      )
      container.addView(content, contentLayout)
      container.addView(
        customViewContainer,
        FrameLayout.LayoutParams(
          ViewGroup.LayoutParams.MATCH_PARENT,
          ViewGroup.LayoutParams.MATCH_PARENT,
        ),
      )

      var customView: View? = null
      var customViewCallback: WebChromeClient.CustomViewCallback? = null
      var isFullscreen = false
      lateinit var nodeWebChromeClient: WebChromeClient
      var closeNode: (() -> Unit)? = null
      val tabWeb = if (args.web) WebTabs(page, args.moduleId) else null

      fun hideSystemBars() {
        val window = activity.window
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
          WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
      }

      fun showSystemBars() {
        val window = activity.window
        WindowCompat.getInsetsController(window, window.decorView)
          .show(WindowInsetsCompat.Type.systemBars())
      }

      ViewCompat.setOnApplyWindowInsetsListener(container) { _, insets ->
        val safeInsets = insets.getInsets(
          WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
        )
        if (isFullscreen) {
          contentLayout.setMargins(0, 0, 0, 0)
        } else {
          contentLayout.setMargins(
            safeInsets.left,
            safeInsets.top,
            safeInsets.right,
            safeInsets.bottom,
          )
        }
        content.layoutParams = contentLayout
        content.requestLayout()
        insets
      }

      homeButton.setOnClickListener { goHome() }
      backButton.setOnClickListener {
        if (customView != null) {
          nodeWebChromeClient.onHideCustomView()
        } else if (tabWeb?.goBack() == true) {
          // The page in the tab went back.
        } else if (webView.canGoBack()) {
          webView.goBack()
        } else {
          goHome()
        }
      }
      settingsButton.setOnClickListener {
        showSettings(
          settingsButton,
          webView,
          sourceNodeUri,
          args.moduleId,
          args.moduleTitle,
          args.modulePath,
        )
      }

      webView.settings.apply {
        javaScriptEnabled = true
        domStorageEnabled = !args.restricted
        mediaPlaybackRequiresUserGesture = false
        setGeolocationEnabled(args.restricted && args.location)
        useWideViewPort = true
        loadWithOverviewMode = false
        textZoom = 100
        allowFileAccess = false
        allowContentAccess = false
        javaScriptCanOpenWindowsAutomatically = false
        setSupportMultipleWindows(false)
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
      }
      val preferences = activity.getSharedPreferences("netsanctum_ui", Activity.MODE_PRIVATE)
      webView.settings.textZoom = preferences.getInt("text_zoom", 100)
      webView.keepScreenOn = preferences.getBoolean("keep_screen_on", false)
      webView.preserveMediaWhenHidden = !args.restricted && preferences.getBoolean("background_media", true)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        webView.setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_IMPORTANT, false)
      }
      val mediaOrigin = "${nodeUri.scheme}://${nodeUri.encodedAuthority}"
      if (!args.restricted) installMediaMessageListener(webView, nodeUri, args.moduleTitle, mediaOrigin)
      if (!args.restricted && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
        WebViewCompat.addDocumentStartJavaScript(
          webView,
          mediaBridgeScript(preferences.getBoolean("background_media", true)),
          setOf(mediaOrigin),
        )
      }

      nodeWebChromeClient = object : WebChromeClient() {
        override fun onShowCustomView(view: View, callback: CustomViewCallback) {
          if (customView != null) {
            callback.onCustomViewHidden()
            return
          }
          customView = view
          customViewCallback = callback
          isFullscreen = true

          content.visibility = View.GONE
          customViewContainer.visibility = View.VISIBLE
          customViewContainer.removeAllViews()
          customViewContainer.addView(
            view,
            FrameLayout.LayoutParams(
              ViewGroup.LayoutParams.MATCH_PARENT,
              ViewGroup.LayoutParams.MATCH_PARENT,
              Gravity.CENTER,
            ),
          )
          hideSystemBars()
          ViewCompat.requestApplyInsets(container)
        }

        override fun onHideCustomView() {
          if (customView == null) return
          isFullscreen = false
          customViewContainer.visibility = View.GONE
          customViewContainer.removeAllViews()
          content.visibility = View.VISIBLE

          showSystemBars()

          customViewCallback?.onCustomViewHidden()
          customView = null
          customViewCallback = null
          ViewCompat.requestApplyInsets(container)
        }

        override fun getVideoLoadingProgressView(): View {
          return ProgressBar(activity)
        }

        override fun onShowFileChooser(
          view: WebView,
          filePathCallback: ValueCallback<Array<Uri>>,
          fileChooserParams: FileChooserParams,
        ): Boolean = showNodeFileChooser(filePathCallback, fileChooserParams)

        override fun onPermissionRequest(request: PermissionRequest) {
          // The microphone (Vault voice notes, a module allowed to), the camera
          // of a module allowed to, and nothing else. A request for both is
          // refused whole unless both are allowed.
          val resources = request.resources
          val allowed = resources.isNotEmpty() && resources.all {
            when (it) {
              PermissionRequest.RESOURCE_AUDIO_CAPTURE -> !args.restricted || args.microphone
              PermissionRequest.RESOURCE_VIDEO_CAPTURE -> args.restricted && args.camera
              else -> false
            }
          }
          if (!allowed) {
            request.deny()
            return
          }
          // A WebView grant means nothing until the app itself holds
          // RECORD_AUDIO or CAMERA, which are runtime permissions: ask once,
          // and answer the page when the user has decided.
          val missing = resources
            .map {
              if (it == PermissionRequest.RESOURCE_VIDEO_CAPTURE) Manifest.permission.CAMERA
              else Manifest.permission.RECORD_AUDIO
            }
            .distinct()
            .filter {
              ActivityCompat.checkSelfPermission(activity, it) != PackageManager.PERMISSION_GRANTED
            }
          if (missing.isEmpty()) {
            request.grant(resources)
            return
          }
          pendingAudioRequest?.deny()
          pendingAudioRequest = request
          ActivityCompat.requestPermissions(
            activity,
            missing.toTypedArray(),
            AUDIO_PERMISSION_REQUEST,
          )
        }

        override fun onGeolocationPermissionsShowPrompt(
          origin: String,
          callback: GeolocationPermissions.Callback,
        ) {
          // Only a module allowed to, and only for this opening: nothing is kept.
          if (!args.restricted || !args.location) {
            callback.invoke(origin, false, false)
            return
          }
          val wanted = arrayOf(
            Manifest.permission.ACCESS_FINE_LOCATION,
            Manifest.permission.ACCESS_COARSE_LOCATION,
          )
          if (wanted.any {
              ActivityCompat.checkSelfPermission(activity, it) == PackageManager.PERMISSION_GRANTED
            }
          ) {
            callback.invoke(origin, true, false)
            return
          }
          pendingLocation?.let { (previous, answer) -> answer.invoke(previous, false, false) }
          pendingLocation = origin to callback
          ActivityCompat.requestPermissions(activity, wanted, LOCATION_PERMISSION_REQUEST)
        }

        override fun onGeolocationPermissionsHidePrompt() {
          pendingLocation = null
        }

        override fun onJsAlert(view: WebView, url: String, message: String, result: JsResult): Boolean {
          AlertDialog.Builder(activity)
            .setMessage(message)
            .setPositiveButton("OK") { d, _ ->
              d.dismiss()
              result.confirm()
            }
            .setOnCancelListener { d ->
              d.dismiss()
              result.cancel()
            }
            .show()
          return true
        }

        override fun onJsConfirm(view: WebView, url: String, message: String, result: JsResult): Boolean {
          AlertDialog.Builder(activity)
            .setMessage(message)
            .setPositiveButton("OK") { d, _ ->
              d.dismiss()
              result.confirm()
            }
            .setNegativeButton(tr("Отмена", "Cancel")) { d, _ ->
              d.dismiss()
              result.cancel()
            }
            .setOnCancelListener { d ->
              d.dismiss()
              result.cancel()
            }
            .show()
          return true
        }

        override fun onJsPrompt(
          view: WebView,
          url: String,
          message: String,
          defaultValue: String,
          result: JsPromptResult,
        ): Boolean {
          val input = EditText(activity).apply {
            setText(defaultValue)
          }
          AlertDialog.Builder(activity)
            .setMessage(message)
            .setView(input)
            .setPositiveButton("OK") { d, _ ->
              d.dismiss()
              result.confirm(input.text.toString())
            }
            .setNegativeButton(tr("Отмена", "Cancel")) { d, _ ->
              d.dismiss()
              result.cancel()
            }
            .setOnCancelListener { d ->
              d.dismiss()
              result.cancel()
            }
            .show()
          return true
        }
      }
      webView.webChromeClient = nodeWebChromeClient

      webView.webViewClient = object : WebViewClient() {
        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
          super.onPageStarted(view, url, favicon)
          loading.visibility = View.VISIBLE
          releaseMedia(view)
          if (!args.restricted) installMediaBridge(view, preferences.getBoolean("background_media", true))
        }

        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
          // A link out would carry data with it, and a download request would
          // use the node's session: a module gets neither.
          if (args.restricted) return !sameOrigin(nodeUri, request.url)
          if (request.isForMainFrame && isDownloadRequest(request.url)) {
            request.url.getQueryParameter("manifest")?.let { requestDownload(it) }
            return true
          }
          if (!request.isForMainFrame || sameOrigin(nodeUri, request.url)) return false
          activity.startActivity(Intent(Intent.ACTION_VIEW, request.url))
          return true
        }

        override fun onPageFinished(view: WebView, url: String) {
          super.onPageFinished(view, url)
          loading.visibility = View.GONE
          if (!args.restricted) installMediaBridge(view, preferences.getBoolean("background_media", true))
          if (
            args.cookieName == "access_token" &&
            sameOrigin(nodeUri, Uri.parse(url))
          ) {
            installDownloadBridge(view, nodeUri)
            installNativeNavigation(view, nodeUri, moduleButton, languageButton)
            applyToolbarTheme(view, toolbar)
          } else if (
            args.cookieName == "netsanctum_offline" &&
            sameOrigin(nodeUri, Uri.parse(url))
          ) {
            installOfflineStyles(view)
            installOfflineTheme(view, args.themeId, args.themeVars)
            paintToolbar(toolbar, offlineVars(args.themeVars))
            themeChoices = emptyList()
            moduleButton.text = if (args.restricted) args.moduleTitle else "OFFLINE"
            moduleButton.isEnabled = false
            languageButton.visibility = View.GONE
          }
        }

        override fun onReceivedError(
          view: WebView,
          request: WebResourceRequest,
          error: WebResourceError,
        ) {
          super.onReceivedError(view, request, error)
          if (request.isForMainFrame) {
            val message = TextUtils.htmlEncode(tr("Не удалось открыть узел: ${error.description}", "Could not open the node: ${error.description}"))
            view.loadDataWithBaseURL(
              null,
              "<html><body style='margin:0;padding:32px;background:#0a0d0b;color:#e9eee8;font-family:monospace'><h2>Netsanctum Client</h2><p>$message</p></body></html>",
              "text/html",
              "UTF-8",
              null,
            )
          }
        }
      }

      val cookies = CookieManager.getInstance()
      cookies.setAcceptCookie(true)
      cookies.setAcceptThirdPartyCookies(webView, false)
      val secure = if (nodeUri.scheme == "https") "; Secure" else ""
      cookies.setCookie(
        args.nodeUrl,
        "$cookieName=${args.cookieValue}; Path=/; HttpOnly; SameSite=Lax$secure",
      )
      cookies.flush()

      val handleBack = {
        if (customView != null) {
          nodeWebChromeClient.onHideCustomView()
        } else if (tabWeb?.goBack() == true) {
          // The page in the tab went back.
        } else if (webView.canGoBack()) {
          webView.goBack()
        } else {
          goHome()
        }
        true
      }
      var closed = false
      closeNode = closeNode@{
        if (closed) return@closeNode
        closed = true
        if (activeNodeContainer === container) {
          activeNodeContainer = null
          handleActiveNodeBack = null
          setActiveNodePipMode = null
          webTabs = null
        }
        if (customView != null) {
          nodeWebChromeClient.onHideCustomView()
        }
        cookies.setCookie(args.nodeUrl, "$cookieName=; Path=/; Max-Age=0$secure")
        releaseMedia(webView)
        webView.stopLoading()
        tabWeb?.close()
        if (args.restricted) {
          WebStorage.getInstance().deleteOrigin(mediaOrigin)
        }
        (container.parent as? ViewGroup)?.removeView(container)
        webView.destroy()
        showSystemBars()
      }
      val setPipMode = { inPip: Boolean ->
        toolbar.visibility = if (inPip) View.GONE else View.VISIBLE
        if (inPip || isFullscreen) hideSystemBars() else showSystemBars()
        webView.evaluateJavascript("window.__NETSANCTUM_SET_PIP_MODE__?.($inPip)", null)
      }
      container.visibility = View.GONE
      activityContent.addView(
        container,
        ViewGroup.LayoutParams(
          ViewGroup.LayoutParams.MATCH_PARENT,
          ViewGroup.LayoutParams.MATCH_PARENT,
        ),
      )
      ViewCompat.requestApplyInsets(container)
      // A module that may open the web gains nothing from a connection of its
      // own page, and the override would cut off its tabs as well. One held to
      // its address needs the proxy (see `applyProxy`).
      if (tab.isolated && !WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) {
        closeNode?.invoke()
        Toast.makeText(
          activity,
          tr(
            "Обновите Android System WebView: без этого модуль нельзя изолировать от сети",
            "Update Android System WebView: without it the module cannot be kept off the network",
          ),
          Toast.LENGTH_LONG,
        ).show()
        return null
      }
      return TabView(
        container = container,
        webView = webView,
        origin = mediaOrigin,
        moduleButton = moduleButton,
        tabsButton = tabsButton,
        web = tabWeb,
        close = { closeNode?.invoke() },
        back = handleBack,
        pip = setPipMode,
        load = { webView.loadUrl(args.nodeUrl) },
        showBars = { if (isFullscreen) hideSystemBars() else showSystemBars() },
      )
    }
  }

  // ---------- tabs ----------
  //
  // Everything that opens in the node view is a tab: a section of the node, an
  // offline package or an installed module. A tab keeps its page while the
  // person is elsewhere, up to MAX_ALIVE of them; the others sleep, with their
  // address, title and picture, and load again when shown. What the proxy
  // allows (`applyProxy`) decides one more rule: a module held to its own
  // address and a page that needs the network never live at once, so showing
  // one puts the others to sleep. A module with the microphone, the camera or
  // the location sleeps as soon as it is left.

  private inner class TabView(
    val container: FrameLayout,
    val webView: WebView,
    val origin: String,
    val moduleButton: Button,
    val tabsButton: TextView,
    val web: WebTabs?,
    val close: () -> Unit,
    val back: () -> Boolean,
    val pip: (Boolean) -> Unit,
    val load: () -> Unit,
    val showBars: () -> Unit,
  )

  private inner class NodeTab(val id: Int, val key: String, var args: OpenNodeArgs) {
    var view: TabView? = null
    var thumbnail: Bitmap? = null
    var lastShown = 0L
    var lastTitle = ""

    val isolated: Boolean get() = args.restricted && !args.web
    val devices: Boolean get() = args.restricted && (args.microphone || args.camera || args.location)

    val kind: String get() = when {
      key.startsWith("module:") -> tr("Модуль", "Module")
      key == "package" -> tr("Пакет", "Package")
      else -> tr("Узел", "Node")
    }

    fun title(): String {
      val shown = view?.moduleButton?.text?.toString()?.trim().orEmpty()
      val page = view?.webView?.title?.trim().orEmpty()
      val title = when {
        shown.isNotEmpty() && shown != "MODULE" && shown != "OFFLINE" -> shown
        page.isNotEmpty() && !page.startsWith("http") -> page
        args.moduleTitle.isNotEmpty() -> args.moduleTitle
        lastTitle.isNotEmpty() -> lastTitle
        else -> Uri.parse(args.nodeUrl).host ?: "—"
      }
      lastTitle = title
      return title
    }
  }

  private fun tabKey(args: OpenNodeArgs): String = when {
    args.restricted -> "module:${args.moduleId}"
    args.cookieName == "netsanctum_offline" -> "package"
    else -> "node:${args.modulePath.ifEmpty { "/" }}"
  }

  /**
   * Show what was asked for: the tab that has it already, or a new one. An
   * installed module or a package that opens again has a new session, so its
   * tab loads anew; only one package is open at a time.
   */
  private fun openTab(args: OpenNodeArgs, newTab: Boolean) {
    val key = tabKey(args)
    val existing = if (newTab) null else tabs.find { it.key == key }
    if (existing != null) {
      if (!key.startsWith("node:") || existing.args.cookieValue != args.cookieValue) {
        sleep(existing)
        existing.args = args
      }
      showTab(existing)
      return
    }
    if (tabs.size >= MAX_TABS) {
      tabs.filter { it !== shownTab }.minByOrNull { it.lastShown }?.let {
        closeTab(it)
        Toast.makeText(activity, tr("Закрыта самая давняя вкладка", "The oldest tab was closed"), Toast.LENGTH_SHORT).show()
      }
    }
    val tab = NodeTab(nextTabId++, key, args)
    tabs.add(tab)
    showTab(tab)
  }

  private fun showTab(tab: NodeTab) {
    closeSwitcher()
    val previous = shownTab
    if (previous != null && previous !== tab) leave(previous)
    for (other in tabs.toList()) {
      if (other !== tab && other.view != null && other.isolated != tab.isolated) sleep(other)
    }
    tab.lastShown = SystemClock.elapsedRealtime()
    shownTab = tab
    var fresh = false
    if (tab.view == null) {
      val built = buildTab(tab)
      if (built == null) {
        tabs.remove(tab)
        shownTab = null
        publishTabs()
        return
      }
      tab.view = built
      fresh = true
    }
    val view = tab.view ?: return
    var extra = tabs.count { it.view != null } - MAX_ALIVE
    for (other in tabs.filter { it.view != null && it !== tab }.sortedBy { it.lastShown }) {
      if (extra <= 0) break
      if (mediaWebView != null && mediaWebView === other.view?.webView) continue
      sleep(other)
      extra--
    }
    view.container.visibility = View.VISIBLE
    view.container.bringToFront()
    activeNodeContainer = view.container
    handleActiveNodeBack = view.back
    setActiveNodePipMode = view.pip
    webTabs = view.web
    view.showBars()
    ViewCompat.requestApplyInsets(view.container)
    refreshCounters()
    publishTabs()
    applyProxy { if (fresh && tab.view === view) view.load() }
  }

  /** Out of sight; it goes on unless it may use a device. */
  private fun leave(tab: NodeTab) {
    val view = tab.view ?: return
    tab.thumbnail = snapshot(view.webView) ?: tab.thumbnail
    tab.title()
    view.container.visibility = View.GONE
    if (activeNodeContainer === view.container) {
      activeNodeContainer = null
      handleActiveNodeBack = null
      setActiveNodePipMode = null
      webTabs = null
    }
    if (tab.devices) sleep(tab)
  }

  private fun sleep(tab: NodeTab) {
    val view = tab.view ?: return
    tab.title()
    tab.view = null
    view.close()
  }

  private fun closeTab(tab: NodeTab) {
    sleep(tab)
    tabs.remove(tab)
    if (shownTab === tab) shownTab = null
    refreshCounters()
    publishTabs()
    applyProxy {}
  }

  /** The shell, with every tab kept. */
  private fun goHome() {
    closeSwitcher()
    shownTab?.let { leave(it) }
    shownTab = null
    showBarsAgain()
    publishTabs()
    applyProxy {}
  }

  internal fun closeAllTabs() {
    closeSwitcher()
    for (tab in tabs.toList()) sleep(tab)
    tabs.clear()
    shownTab = null
    publishTabs()
  }

  private fun showBarsAgain() {
    val window = activity.window
    WindowCompat.getInsetsController(window, window.decorView).show(WindowInsetsCompat.Type.systemBars())
  }

  private fun refreshCounters() {
    for (tab in tabs) tab.view?.tabsButton?.text = tabs.size.toString()
  }

  private fun tabList(): JSArray {
    val list = JSArray()
    for (tab in tabs) {
      list.put(
        JSObject().apply {
          put("id", tab.id)
          put("title", tab.title())
          put("kind", tab.kind)
          put("shown", tab === shownTab)
          put("asleep", tab.view == null)
        },
      )
    }
    return list
  }

  /** The shell lists them on its home screen. */
  private fun publishTabs() {
    val list = tabList()
    val script = "(()=>{window.__NETSANCTUM_TABS__=$list;dispatchEvent(new CustomEvent('netsanctum-tabs'))})()"
    shellWebView?.post { shellWebView?.evaluateJavascript(script, null) }
  }

  private fun snapshot(view: View?): Bitmap? {
    if (view == null || view.width <= 0 || view.height <= 0) return null
    val scale = 0.3f
    return try {
      val bitmap = Bitmap.createBitmap(
        (view.width * scale).toInt().coerceAtLeast(1),
        (view.height * scale).toInt().coerceAtLeast(1),
        Bitmap.Config.RGB_565,
      )
      val canvas = Canvas(bitmap)
      canvas.scale(scale, scale)
      view.draw(canvas)
      bitmap
    } catch (_: Exception) {
      null
    } catch (_: OutOfMemoryError) {
      null
    }
  }

  /** A square with the number of tabs, as in a browser. */
  private fun tabCounterButton(): TextView = TextView(activity).apply {
    text = (tabs.size).coerceAtLeast(1).toString()
    gravity = Gravity.CENTER
    textSize = 11f
    typeface = Typeface.DEFAULT_BOLD
    setTextColor(Color.rgb(45, 212, 191))
    background = GradientDrawable().apply {
      setStroke(dp(2), Color.rgb(45, 212, 191))
      cornerRadius = dp(5).toFloat()
    }
    setPadding(0, 0, 0, 0)
    contentDescription = tr("Вкладки", "Tabs")
    isClickable = true
    isFocusable = true
  }

  /** A swipe along the toolbar goes to the tab beside. */
  private fun swipeBetweenTabs(toolbar: LinearLayout, tab: NodeTab) {
    val detector = GestureDetector(
      activity,
      object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(event: MotionEvent): Boolean = true

        override fun onFling(first: MotionEvent?, last: MotionEvent, speedX: Float, speedY: Float): Boolean {
          if (Math.abs(speedX) < dp(600) || Math.abs(speedX) < Math.abs(speedY) * 2) return false
          val index = tabs.indexOf(tab)
          if (index < 0 || tabs.size < 2) return false
          val next = if (speedX < 0) index + 1 else index - 1
          tabs.getOrNull(next)?.let { showTab(it) } ?: return false
          return true
        }
      },
    )
    val listener = View.OnTouchListener { _, event ->
      detector.onTouchEvent(event)
      false
    }
    toolbar.setOnTouchListener { _, event -> detector.onTouchEvent(event) }
    for (index in 0 until toolbar.childCount) toolbar.getChildAt(index).setOnTouchListener(listener)
  }

  private fun closeSwitcher() {
    switcher?.let { (it.parent as? ViewGroup)?.removeView(it) }
    switcher = null
  }

  /** Every tab as a card: tap to show, × or a swipe to close. */
  private fun showSwitcher() {
    closeSwitcher()
    shownTab?.let { shown ->
      shown.thumbnail = snapshot(shown.view?.webView) ?: shown.thumbnail
    }
    val teal = Color.rgb(45, 212, 191)
    val muted = Color.rgb(116, 130, 127)
    val content = activity.findViewById<ViewGroup>(android.R.id.content) ?: return
    val overlay = FrameLayout(activity).apply {
      setBackgroundColor(Color.rgb(5, 8, 7))
      isClickable = true
      elevation = dp(24).toFloat()
    }
    val column = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    val header = LinearLayout(activity).apply {
      orientation = LinearLayout.HORIZONTAL
      gravity = Gravity.CENTER_VERTICAL
      setPadding(dp(12), 0, dp(4), 0)
    }
    header.addView(
      TextView(activity).apply {
        text = tr("ВКЛАДКИ · ${tabs.size}", "TABS · ${tabs.size}")
        setTextColor(teal)
        textSize = 12f
        typeface = Typeface.DEFAULT_BOLD
      },
      LinearLayout.LayoutParams(0, dp(48), 1f).apply { gravity = Gravity.CENTER_VERTICAL },
    )
    val node = tabs.lastOrNull { it.key.startsWith("node:") }
    if (node != null) {
      header.addView(
        toolbarButton(tr("+ УЗЕЛ", "+ NODE")).apply {
          setOnClickListener { openTab(rootOf(node.args), newTab = true) }
        },
      )
    }
    header.addView(toolbarButton(tr("ДОМОЙ", "HOME")).apply { setOnClickListener { goHome() } })
    header.addView(toolbarButton("×").apply { setOnClickListener { closeSwitcher() } })
    column.addView(header)

    val columns = 2
    val grid = GridLayout(activity).apply {
      columnCount = columns
      setPadding(dp(6), 0, dp(6), dp(6))
    }
    val cardWidth = ((content.width - dp(12)) / columns - dp(12)).coerceAtLeast(dp(120))
    for (tab in tabs) {
      val card = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(6), dp(6), dp(6), dp(8))
        background = GradientDrawable().apply {
          setColor(Color.rgb(13, 28, 25))
          cornerRadius = dp(8).toFloat()
          setStroke(dp(if (tab === shownTab) 2 else 1), if (tab === shownTab) teal else Color.rgb(31, 52, 49))
        }
        isClickable = true
      }
      val picture = tab.thumbnail
      if (picture != null) {
        card.addView(
          ImageView(activity).apply {
            setImageBitmap(picture)
            scaleType = ImageView.ScaleType.CENTER_CROP
          },
          LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(150)),
        )
      } else {
        card.addView(
          TextView(activity).apply {
            text = tab.kind.take(1)
            gravity = Gravity.CENTER
            textSize = 28f
            setTextColor(muted)
            setBackgroundColor(Color.rgb(9, 16, 15))
          },
          LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(150)),
        )
      }
      val row = LinearLayout(activity).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
      }
      row.addView(
        TextView(activity).apply {
          text = tab.title()
          setTextColor(Color.rgb(233, 238, 232))
          textSize = 13f
          maxLines = 1
          ellipsize = TextUtils.TruncateAt.END
        },
        LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
      )
      row.addView(
        toolbarButton("×").apply {
          contentDescription = tr("Закрыть вкладку", "Close the tab")
          setOnClickListener { closeFromSwitcher(tab) }
        },
        LinearLayout.LayoutParams(dp(36), dp(36)),
      )
      card.addView(row)
      card.addView(
        TextView(activity).apply {
          text = if (tab.view == null) tr("${tab.kind} · спит", "${tab.kind} · asleep") else tab.kind
          setTextColor(muted)
          textSize = 11f
        },
      )
      card.setOnClickListener { showTab(tab) }
      card.setOnLongClickListener {
        AlertDialog.Builder(activity)
          .setTitle(tab.title())
          .setItems(arrayOf(tr("Закрыть", "Close"), tr("Закрыть остальные", "Close the others"))) { _, which ->
            if (which == 0) {
              closeFromSwitcher(tab)
            } else {
              for (other in tabs.toList()) if (other !== tab) closeTab(other)
              showSwitcher()
            }
          }
          .show()
        true
      }
      swipeToClose(card, tab)
      grid.addView(
        card,
        GridLayout.LayoutParams().apply {
          width = cardWidth
          setMargins(dp(6), dp(6), dp(6), dp(6))
        },
      )
    }
    if (tabs.isEmpty()) {
      grid.addView(
        TextView(activity).apply {
          text = tr("Открытых вкладок нет", "No tabs are open")
          setTextColor(muted)
          setPadding(dp(12), dp(24), dp(12), dp(24))
        },
      )
    }
    val scroll = ScrollView(activity).apply { addView(grid) }
    column.addView(scroll, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
    val columnLayout = FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    overlay.addView(column, columnLayout)
    ViewCompat.setOnApplyWindowInsetsListener(overlay) { _, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      columnLayout.setMargins(bars.left, bars.top, bars.right, bars.bottom)
      column.layoutParams = columnLayout
      insets
    }
    content.addView(overlay, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    ViewCompat.requestApplyInsets(overlay)
    switcher = overlay
  }

  private fun closeFromSwitcher(tab: NodeTab) {
    closeTab(tab)
    if (tabs.isEmpty()) goHome() else showSwitcher()
  }

  private fun swipeToClose(card: View, tab: NodeTab) {
    val detector = GestureDetector(
      activity,
      object : GestureDetector.SimpleOnGestureListener() {
        override fun onFling(first: MotionEvent?, last: MotionEvent, speedX: Float, speedY: Float): Boolean {
          if (Math.abs(speedX) < dp(800) || Math.abs(speedX) < Math.abs(speedY) * 2) return false
          card.animate().translationX(if (speedX > 0) card.width.toFloat() else -card.width.toFloat())
            .alpha(0f).setDuration(150).withEndAction { closeFromSwitcher(tab) }.start()
          return true
        }
      },
    )
    card.setOnTouchListener { _, event ->
      detector.onTouchEvent(event)
      false
    }
  }

  /** A new tab of the node at its start page, with the same session. */
  private fun rootOf(args: OpenNodeArgs): OpenNodeArgs = OpenNodeArgs().also {
    it.nodeUrl = args.nodeOrigin
    it.nodeOrigin = args.nodeOrigin
    it.moduleId = ""
    it.moduleTitle = ""
    it.modulePath = ""
    it.cookieName = args.cookieName
    it.cookieValue = args.cookieValue
  }

  @Command
  fun focusTab(invoke: Invoke) {
    val args = invoke.parseArgs(TabArgs::class.java)
    activity.runOnUiThread {
      val tab = tabs.find { (args.id != 0 && it.id == args.id) || (args.key.isNotEmpty() && it.key == args.key) }
      if (tab != null) showTab(tab)
      invoke.resolve(JSObject().apply { put("focused", tab != null) })
    }
  }

  @Command
  fun closeTabs(invoke: Invoke) {
    val args = invoke.parseArgs(TabArgs::class.java)
    activity.runOnUiThread {
      val closing = tabs.filter {
        (args.id != 0 && it.id == args.id) ||
          (args.key.isNotEmpty() && it.key == args.key) ||
          (args.prefix.isNotEmpty() && it.key.startsWith(args.prefix))
      }
      val wasShown = closing.any { it === shownTab }
      for (tab in closing) closeTab(tab)
      if (wasShown) goHome()
      invoke.resolve()
    }
  }

  /** Whether the tab is the one in front of the person now. */
  @Command
  fun isShown(invoke: Invoke) {
    val args = invoke.parseArgs(TabArgs::class.java)
    activity.runOnUiThread {
      val shown = !activityPaused && switcher == null && shownTab?.key == args.key && shownTab?.view != null
      invoke.resolve(JSObject().apply { put("shown", shown) })
    }
  }

  @Command
  fun showTabs(invoke: Invoke) {
    activity.runOnUiThread { showSwitcher() }
    invoke.resolve()
  }

  /** `modules::installed::web::Command`, or only the state of the tabs. */
  @Command
  fun web(invoke: Invoke) {
    val args = invoke.parseArgs(WebArgs::class.java)
    activity.runOnUiThread {
      try {
        if (args.forget.isNotEmpty()) forgetSites(args.forget)
        // The module's own tab, shown or not: another's are not its business.
        val own = if (args.module.isEmpty()) webTabs
        else tabs.find { it.key == "module:${args.module}" }?.view?.web
        own?.downloads?.directory = args.downloads.takeIf { it.isNotEmpty() }?.let(::File)
        if (args.command.isNotEmpty()) {
          val open = own ?: throw IllegalStateException("Модуль закрыт")
          open.run(org.json.JSONObject(args.command), args.maxTabs)
        }
        invoke.resolve(own?.state() ?: JSObject().apply { put("tabs", JSArray()) })
      } catch (error: Exception) {
        invoke.reject(error.message ?: "web")
      }
    }
  }

  private fun webProfile(moduleId: String) = "module-$moduleId"

  private fun forgetSites(moduleId: String) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) return
    val profile = ProfileStore.getInstance().getProfile(webProfile(moduleId)) ?: return
    profile.cookieManager.removeAllCookies(null)
    profile.cookieManager.flush()
    profile.webStorage.deleteAllData()
  }

  /**
   * Web pages over the lower part of a module's page. They have a profile of
   * their own, so the node's session is not among their cookies, and nothing
   * here gives them a way to the app or to the module.
   */
  private inner class WebTabs(private val page: FrameLayout, private val moduleId: String) {
    private inner class Tab(val id: Int, val view: WebView) {
      var loading = true
      var url = ""
    }

    private val tabs = ArrayList<Tab>()
    private var active: Int? = null
    private var top = 0
    val downloads = WebDownloads()

    private fun isWeb(uri: Uri): Boolean {
      val host = uri.host ?: return false
      return (uri.scheme == "https" || uri.scheme == "http") && !host.endsWith(".localhost")
    }

    private fun tab(command: org.json.JSONObject): Tab =
      tabs.find { it.id == command.getInt("tab") }
        ?: throw IllegalArgumentException("Нет такой вкладки")

    fun run(command: org.json.JSONObject, maxTabs: Int) {
      when (command.getString("do")) {
        "open" -> open(command.getString("url"), maxTabs)
        "go" -> tab(command).view.loadUrl(command.getString("url"))
        "back" -> tab(command).view.goBack()
        "forward" -> tab(command).view.goForward()
        "reload" -> tab(command).view.reload()
        "close" -> close(tab(command))
        "show" -> {
          active = if (command.isNull("tab")) null else tab(command).id
          top = dp(command.getDouble("top").toInt())
        }
        "clear" -> {
          forgetSites(moduleId)
          tabs.forEach { it.view.clearCache(true) }
        }
        "dismiss" -> downloads.dismiss(command.getString("download"))
        else -> throw IllegalArgumentException("Неизвестная команда")
      }
      arrange()
    }

    private fun open(url: String, maxTabs: Int) {
      if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
        throw IllegalStateException(
          "Обновите Android System WebView: без этого сайты нельзя отделить от узла",
        )
      }
      if (tabs.size >= maxTabs) throw IllegalStateException("Слишком много вкладок")
      if (!isWeb(Uri.parse(url))) throw IllegalArgumentException("Этот адрес не открыть")
      val view = WebView(activity)
      // Before anything else is done with the view.
      WebViewCompat.setProfile(view, webProfile(moduleId))
      val tab = Tab(++lastWebTab, view)
      tab.url = url
      view.settings.apply {
        javaScriptEnabled = true
        domStorageEnabled = true
        useWideViewPort = true
        loadWithOverviewMode = true
        builtInZoomControls = true
        displayZoomControls = false
        allowFileAccess = false
        allowContentAccess = false
        javaScriptCanOpenWindowsAutomatically = false
        setSupportMultipleWindows(false)
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        BrowserAgent.apply(this)
      }
      val cookies = WebViewCompat.getProfile(view).cookieManager
      view.setDownloadListener { address, agent, disposition, type, _ ->
        downloads.start(address, agent, disposition, type, cookies.getCookie(address), tab.url)
      }
      view.webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
          request.isForMainFrame && !isWeb(request.url)

        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
          tab.loading = true
          tab.url = url
        }

        override fun onPageFinished(view: WebView, url: String) {
          tab.loading = false
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
          tab.url = url
        }
      }
      view.webChromeClient = object : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) = request.deny()

        override fun onShowFileChooser(
          view: WebView,
          filePathCallback: ValueCallback<Array<Uri>>,
          fileChooserParams: FileChooserParams,
        ): Boolean = showNodeFileChooser(filePathCallback, fileChooserParams)
      }
      tabs.add(tab)
      active = tab.id
      page.addView(view)
      view.loadUrl(url)
    }

    private fun close(tab: Tab) {
      val place = tabs.indexOf(tab)
      tabs.remove(tab)
      if (active == tab.id) active = (tabs.getOrNull(place) ?: tabs.lastOrNull())?.id
      page.removeView(tab.view)
      tab.view.destroy()
    }

    private fun arrange() {
      for (tab in tabs) {
        tab.view.visibility = if (tab.id == active) View.VISIBLE else View.GONE
        tab.view.layoutParams = FrameLayout.LayoutParams(
          ViewGroup.LayoutParams.MATCH_PARENT,
          ViewGroup.LayoutParams.MATCH_PARENT,
        ).apply { topMargin = top }
      }
    }

    fun goBack(): Boolean {
      val view = tabs.find { it.id == active }?.view ?: return false
      if (!view.canGoBack()) return false
      view.goBack()
      return true
    }

    fun close() {
      for (tab in tabs.toList()) close(tab)
    }

    fun state(): JSObject {
      val list = JSArray()
      for (tab in tabs) {
        list.put(
          JSObject().apply {
            put("id", tab.id)
            put("url", tab.url)
            put("title", tab.view.title.orEmpty().take(200))
            put("loading", tab.loading)
          },
        )
      }
      return JSObject().apply {
        put("downloads", downloads.state())
        active?.let { put("active", it) }
        put("tabs", list)
      }
    }
  }

  private fun installMediaBridge(webView: WebView, backgroundMedia: Boolean) {
    webView.evaluateJavascript(mediaBridgeScript(backgroundMedia), null)
  }

  private fun mediaBridgeScript(backgroundMedia: Boolean): String =
    """
      (() => {
        if (window.top !== window) return;
        window.__NETSANCTUM_BACKGROUND_MEDIA__ = $backgroundMedia;
        if (window.__NETSANCTUM_MEDIA_INSTALLED__) return;
        window.__NETSANCTUM_MEDIA_INSTALLED__ = true;
        const nativeHidden = Object.getOwnPropertyDescriptor(Document.prototype, 'hidden')?.get?.bind(document);
        const nativeVisibility = Object.getOwnPropertyDescriptor(Document.prototype, 'visibilityState')?.get?.bind(document);
        try {
          Object.defineProperty(document, 'hidden', { get: () => window.__NETSANCTUM_BACKGROUND_MEDIA__ ? false : (nativeHidden?.() ?? false), configurable: true });
          Object.defineProperty(document, 'visibilityState', { get: () => window.__NETSANCTUM_BACKGROUND_MEDIA__ ? 'visible' : (nativeVisibility?.() ?? 'visible'), configurable: true });
          Object.defineProperty(document, 'webkitHidden', { get: () => window.__NETSANCTUM_BACKGROUND_MEDIA__ ? false : document.hidden, configurable: true });
          Object.defineProperty(document, 'webkitVisibilityState', { get: () => window.__NETSANCTUM_BACKGROUND_MEDIA__ ? 'visible' : document.visibilityState, configurable: true });
        } catch (_) {}

        const preservePlayback = (event) => {
          if (window.__NETSANCTUM_BACKGROUND_MEDIA__) event.stopImmediatePropagation();
        };
        window.addEventListener('visibilitychange', preservePlayback, true);
        document.addEventListener('visibilitychange', preservePlayback, true);

        let active = null;
        let lastUpdate = 0;
        let pipMode = false;
        let pipVideo = null;
        const tracked = new WeakSet();
        const handledEvents = new WeakSet();
        const absoluteUrl = (value) => {
          if (!value) return '';
          try { return new URL(value, location.href).href; } catch (_) { return ''; }
        };
        const send = (force = false) => {
          if (!active || active.ended) {
            window.NetsanctumMedia?.postMessage(JSON.stringify({ active: false }));
            active = null;
            return;
          }
          const now = Date.now();
          if (!force && now - lastUpdate < 900) return;
          lastUpdate = now;
          const metadata = navigator.mediaSession?.metadata;
          const artwork = metadata?.artwork?.length
            ? metadata.artwork[metadata.artwork.length - 1].src
            : active.dataset.artwork || (active instanceof HTMLVideoElement ? active.poster : '') ||
              document.querySelector('meta[property="og:image"], meta[name="twitter:image"]')?.content || '';
          window.NetsanctumMedia?.postMessage(JSON.stringify({
            active: true,
            playing: !active.paused && !active.ended,
            title: metadata?.title || active.dataset.title || active.getAttribute('aria-label') || document.title || '',
            artist: metadata?.artist || active.dataset.artist || '',
            album: metadata?.album || '',
            artwork: absoluteUrl(artwork),
            position: Number.isFinite(active.currentTime) ? active.currentTime : 0,
            duration: Number.isFinite(active.duration) ? active.duration : -1,
            playbackRate: Number.isFinite(active.playbackRate) ? active.playbackRate : 1,
            kind: active instanceof HTMLVideoElement ? 'video' : 'audio',
            videoWidth: active instanceof HTMLVideoElement ? active.videoWidth : 0,
            videoHeight: active instanceof HTMLVideoElement ? active.videoHeight : 0,
            backgroundAllowed: !!window.__NETSANCTUM_BACKGROUND_MEDIA__
          }));
        };
        const setPipMode = (enabled) => {
          pipMode = enabled;
          pipVideo?.removeAttribute('data-netsanctum-pip-video');
          pipVideo = null;
          document.documentElement.toggleAttribute('data-netsanctum-pip', enabled);
          if (!enabled) return true;
          const video = active instanceof HTMLVideoElement
            ? active
            : [...document.querySelectorAll('video')].find(item => !item.paused && !item.ended);
          if (!video) {
            document.documentElement.removeAttribute('data-netsanctum-pip');
            pipMode = false;
            return false;
          }
          let style = document.getElementById('netsanctum-pip-style');
          if (!style) {
            style = document.createElement('style');
            style.id = 'netsanctum-pip-style';
            style.textContent = `
              html[data-netsanctum-pip], html[data-netsanctum-pip] body {
                overflow: hidden !important;
                background: #000 !important;
              }
              video[data-netsanctum-pip-video] {
                position: fixed !important;
                inset: 0 !important;
                width: 100vw !important;
                height: 100vh !important;
                max-width: none !important;
                max-height: none !important;
                object-fit: contain !important;
                background: #000 !important;
                z-index: 2147483647 !important;
              }
            `;
            (document.head || document.documentElement).appendChild(style);
          }
          pipVideo = video;
          pipVideo.setAttribute('data-netsanctum-pip-video', '');
          return true;
        };
        window.__NETSANCTUM_SET_PIP_MODE__ = setPipMode;
        const use = (event) => {
          if (handledEvents.has(event)) return;
          handledEvents.add(event);
          if (!(event.target instanceof HTMLMediaElement)) return;
          if (event.type === 'play' || event.type === 'playing' || !active || active === event.target || active.ended) {
            active = event.target;
          } else {
            return;
          }
          if (pipMode && active instanceof HTMLVideoElement && active !== pipVideo) setPipMode(true);
          send(true);
        };
        ['play', 'playing', 'pause', 'ended', 'loadedmetadata', 'durationchange', 'ratechange', 'emptied']
          .forEach(name => document.addEventListener(name, use, true));
        document.addEventListener('timeupdate', use, true);
        document.addEventListener('netsanctum:mediachange', (event) => {
          const media = event.detail?.media;
          if (event.detail?.active === false) {
            if (!media || active === media) {
              window.NetsanctumMedia?.postMessage(JSON.stringify({ active: false }));
              active = null;
            }
            return;
          }
          if (media instanceof HTMLMediaElement) active = media;
          send(true);
        }, true);
        const trackDetached = (media) => {
          if (tracked.has(media)) return;
          tracked.add(media);
          ['play', 'playing', 'pause', 'ended', 'loadedmetadata', 'durationchange', 'ratechange', 'emptied', 'timeupdate']
            .forEach(name => media.addEventListener(name, use));
        };
        const nativePlay = HTMLMediaElement.prototype.play;
        HTMLMediaElement.prototype.play = function(...args) {
          trackDetached(this);
          return nativePlay.apply(this, args);
        };
        const NativeAudio = window.Audio;
        window.Audio = new Proxy(NativeAudio, {
          apply(target, receiver, args) {
            const media = Reflect.apply(target, receiver, args);
            trackDetached(media);
            return media;
          },
          construct(target, args, newTarget) {
            const media = Reflect.construct(target, args, newTarget);
            trackDetached(media);
            return media;
          }
        });
        window.__NETSANCTUM_MEDIA_CONTROL__ = (action, value) => {
          if (!active) active = [...document.querySelectorAll('audio,video')].find(item => !item.paused) || null;
          if (!active) return;
          if (window.__NETSANCTUM_MEDIA_ACTION__?.(action, value)) {
            setTimeout(() => send(true), 0);
            return;
          }
          if (action === 'play') {
            active.play().then(() => send(true)).catch(() => send(true));
            return;
          } else if (action === 'pause') active.pause();
          else if (action === 'seek') active.currentTime = Math.max(0, Math.min(active.duration || Infinity, Number(value) || 0));
          else if (action === 'back') active.currentTime = Math.max(0, active.currentTime - 10);
          else if (action === 'forward') active.currentTime = Math.min(active.duration || Infinity, active.currentTime + 10);
          send(true);
        };
        active = [...document.querySelectorAll('audio,video')].find(item => !item.paused) || null;
        if (active) send(true);
      })();
    """.trimIndent()

  private fun installDownloadBridge(webView: WebView, nodeUri: Uri) {
    val origin = "${nodeUri.scheme}://${nodeUri.encodedAuthority}"
    val script = """
      (() => {
        if (location.origin !== ${org.json.JSONObject.quote(origin)} || window.__NETSANCTUM_CLIENT__) return;
        Object.defineProperty(window, "__NETSANCTUM_CLIENT__", {
          value: Object.freeze({
            version: 1,
            requestDownload(manifestUrl) {
              const manifest = new URL(manifestUrl, location.href);
              if (manifest.origin !== location.origin) throw new Error("Manifest must use the node origin");
              const bridge = new URL("https://mobile.netsanctum.invalid/download-package");
              bridge.searchParams.set("manifest", manifest.pathname + manifest.search);
              location.href = bridge.href;
            }
          }),
          configurable: false,
          writable: false
        });
        window.__NETSANCTUM_DESKTOP__ = window.__NETSANCTUM_CLIENT__;
        document.documentElement.classList.add("has-outpost-bridge");
        document.querySelector('body > nav')?.style.setProperty('display', 'none', 'important');
      })();
    """.trimIndent()
    webView.evaluateJavascript(script, null)
  }

  private fun installOfflineStyles(webView: WebView) {
    val script = """
      (() => {
        let viewport = document.querySelector('meta[name="viewport"]');
        if (!viewport) {
          viewport = document.createElement('meta');
          viewport.name = 'viewport';
          document.head.appendChild(viewport);
        }
        viewport.content = 'width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no, viewport-fit=cover';
        document.querySelector('body > nav')?.style.setProperty('display', 'none', 'important');
        if (document.getElementById('netsanctum-mobile-offline')) return;
        const style = document.createElement('style');
        style.id = 'netsanctum-mobile-offline';
        style.textContent = `
          html, body { width: 100% !important; max-width: 100vw !important; min-width: 0 !important; overflow-x: hidden !important; }
          main, img, video, audio, canvas, svg { max-width: 100% !important; min-width: 0 !important; }
          video { width: 100% !important; height: auto !important; object-fit: contain !important; }
          :fullscreen, :-webkit-full-screen { width: 100vw !important; height: 100vh !important; max-width: 100vw !important; max-height: 100vh !important; margin: 0 !important; padding: 0 !important; background: #000 !important; }
          :fullscreen video, :-webkit-full-screen video { width: 100% !important; height: 100% !important; max-width: 100vw !important; max-height: 100vh !important; object-fit: contain !important; }
        `;
        document.head.appendChild(style);
      })();
    """.trimIndent()
    webView.evaluateJavascript(script, null)
  }

  private data class ThemeChoice(val id: String, val label: String, val selected: Boolean)

  /** The themes the open node offers, as its page last listed them. */
  private var themeChoices: List<ThemeChoice> = emptyList()

  private fun installNativeNavigation(
    webView: WebView,
    nodeUri: Uri,
    moduleButton: Button,
    languageButton: Button,
  ) {
    val script = """
      (() => {
        const selects = [...document.querySelectorAll('body > nav select')];
        const languages = document.querySelector('body > nav select[name="lang"]');
        const modules = selects.find(select => select !== languages && [...select.options].some(option => option.value.startsWith('/')));
        document.querySelector('body > nav')?.style.setProperty('display', 'none', 'important');
        return JSON.stringify({
          modules: modules ? [...modules.options].filter(option => option.value.startsWith('/') && !option.value.startsWith('/set-language')).map(option => ({ label: option.textContent.trim(), path: option.value, selected: option.selected })) : [],
          language: languages?.selectedOptions[0]?.textContent.trim().toUpperCase() || 'EN',
          themes: [...document.querySelectorAll('body > nav select[name="theme"] option')].map(option => ({ label: option.textContent.trim(), id: option.value, selected: option.selected }))
        });
      })();
    """.trimIndent()
    webView.evaluateJavascript(script) { raw ->
      try {
        val encoded = org.json.JSONTokener(raw).nextValue() as String
        val navigation = org.json.JSONObject(encoded)
        val themes = navigation.getJSONArray("themes")
        themeChoices = (0 until themes.length()).map { index ->
          val theme = themes.getJSONObject(index)
          ThemeChoice(theme.getString("id"), theme.getString("label"), theme.optBoolean("selected"))
        }
        val modules = navigation.getJSONArray("modules")
        val labels = ArrayList<String>()
        val paths = ArrayList<String>()
        var selected = 0
        for (index in 0 until modules.length()) {
          val module = modules.getJSONObject(index)
          val path = module.getString("path")
          if (!validRelativeUrl(path)) continue
          labels.add(module.getString("label"))
          paths.add(path)
          if (module.optBoolean("selected")) selected = labels.lastIndex
        }
        if (labels.isNotEmpty()) {
          moduleButton.text = labels[selected]
          moduleButton.isEnabled = true
          moduleButton.setOnClickListener {
            showChoicePopup(moduleButton, labels, selected) { index ->
              webView.loadUrl("${nodeUri.scheme}://${nodeUri.encodedAuthority}${paths[index]}")
            }
          }
        }
        val currentLanguage = navigation.optString("language", "EN")
        languageButton.text = currentLanguage
        languageButton.setOnClickListener {
          val languages = listOf("RU", "EN")
          showChoicePopup(languageButton, languages, languages.indexOf(currentLanguage)) { index ->
            setLanguage(webView, if (index == 0) "ru" else "en")
          }
        }
      } catch (_: Exception) {
        moduleButton.text = "MODULE"
      }
    }
  }

  private fun setLanguage(webView: WebView, language: String) {
    val script = """
      fetch('/set-language', {
        method: 'POST',
        credentials: 'same-origin',
        headers: {'Content-Type': 'application/x-www-form-urlencoded'},
        body: 'lang=$language&next_url=' + encodeURIComponent(location.pathname + location.search)
      }).then(() => location.reload());
    """.trimIndent()
    webView.evaluateJavascript(script, null)
  }

  /** Paints the toolbar as the page is themed, and tells the shell the theme. */
  private fun applyToolbarTheme(webView: WebView, toolbar: LinearLayout) {
    val script = """
      (() => {
        const root = document.documentElement;
        const id = root.getAttribute('data-theme');
        if (!id) return null;
        const computed = getComputedStyle(root);
        const steps = [50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950];
        const names = ['black', 'white', ...steps.map(n => 'zinc-' + n), ...steps.map(n => 'teal-' + n), 'font-system-mono', 'uppercase', 'tracking-scale', 'radius'];
        const report = { theme: id };
        for (const name of names) {
          const value = computed.getPropertyValue('--ns-' + name).trim();
          if (value) report['--ns-' + name] = value;
        }
        return JSON.stringify(report);
      })();
    """.trimIndent()
    webView.evaluateJavascript(script) { raw ->
      try {
        val report = org.json.JSONObject(org.json.JSONTokener(raw).nextValue() as String)
        paintToolbar(toolbar, report)
        shellWebView?.evaluateJavascript("window.__NETSANCTUM_THEME__?.($report)", null)
      } catch (_: Exception) {
        // A node without themes keeps the toolbar's own colours.
      }
    }
  }

  /** The colours last painted, for the menus opened from the toolbar. */
  private var palette = org.json.JSONObject()

  private fun themeColor(name: String, fallback: Int): Int =
    channelColor(palette.optString(name)) ?: fallback

  private fun paintToolbar(toolbar: LinearLayout, vars: org.json.JSONObject) {
    palette = vars
    channelColor(vars.optString("--ns-zinc-950"))?.let { toolbar.setBackgroundColor(it) }
    channelColor(vars.optString("--ns-teal-400"))?.let { accent ->
      for (index in 0 until toolbar.childCount) (toolbar.getChildAt(index) as? Button)?.setTextColor(accent)
    }
  }

  private fun offlineVars(json: String): org.json.JSONObject =
    try {
      org.json.JSONObject(json)
    } catch (_: Exception) {
      org.json.JSONObject()
    }

  /** Shows a saved package in the theme the node last had. */
  private fun installOfflineTheme(webView: WebView, id: String, vars: String) {
    if (id.isEmpty()) return
    val script = """
      (() => {
        const root = document.documentElement;
        root.setAttribute('data-theme', ${org.json.JSONObject.quote(id)});
        for (const [name, value] of Object.entries(${offlineVars(vars)})) root.style.setProperty(name, value);
      })();
    """.trimIndent()
    webView.evaluateJavascript(script, null)
  }

  /** A theme variable is three channel numbers, e.g. "46 52 64". */
  private fun channelColor(value: String): Int? {
    val channels = value.split(' ').mapNotNull { it.toIntOrNull() }.filter { it in 0..255 }
    return if (channels.size == 3) Color.rgb(channels[0], channels[1], channels[2]) else null
  }

  private fun setTheme(webView: WebView, id: String) {
    val script = """
      (() => {
        const select = document.querySelector('body > nav select[name="theme"]');
        if (!select) return;
        select.value = ${org.json.JSONObject.quote(id)};
        select.form?.requestSubmit();
      })();
    """.trimIndent()
    webView.evaluateJavascript(script, null)
  }

  private fun showSettings(
    anchor: Button,
    webView: WebView,
    nodeUri: Uri,
    moduleId: String,
    moduleTitle: String,
    modulePath: String,
  ) {
    val preferences = activity.getSharedPreferences("netsanctum_ui", Activity.MODE_PRIVATE)
    val scales = listOf(90, 100, 115, 130)
    val currentScale = preferences.getInt("text_zoom", 100)
    val keepScreenOn = preferences.getBoolean("keep_screen_on", false)
    val backgroundMedia = preferences.getBoolean("background_media", true)
    val choices = scales.map { tr("ТЕКСТ $it%", "TEXT $it%") } +
      listOf(
        if (keepScreenOn) tr("ЭКРАН: НЕ ГАСИТЬ", "SCREEN: STAYS ON") else tr("ЭКРАН: ОБЫЧНО", "SCREEN: NORMAL"),
        if (backgroundMedia) tr("ФОНОВОЕ МЕДИА: ВКЛ", "BACKGROUND MEDIA: ON") else tr("ФОНОВОЕ МЕДИА: ВЫКЛ", "BACKGROUND MEDIA: OFF"),
        tr("ДОБАВИТЬ ЯРЛЫК", "ADD A SHORTCUT"),
        tr("ОЧИСТИТЬ WEB-КЭШ", "CLEAR THE WEB CACHE"),
      ) +
      listOfNotNull(themeChoices.find { it.selected }?.let { tr("ТЕМА: ${it.label}", "THEME: ${it.label}") })
    showChoicePopup(anchor, choices, scales.indexOf(currentScale)) { index ->
      when {
        index < scales.size -> {
          val scale = scales[index]
          preferences.edit().putInt("text_zoom", scale).apply()
          webView.settings.textZoom = scale
        }
        index == scales.size -> {
          val enabled = !keepScreenOn
          preferences.edit().putBoolean("keep_screen_on", enabled).apply()
          webView.keepScreenOn = enabled
        }
        index == scales.size + 1 -> {
          val enabled = !backgroundMedia
          preferences.edit().putBoolean("background_media", enabled).apply()
          (webView as? BackgroundMediaWebView)?.preserveMediaWhenHidden = enabled
          if (mediaWebView === webView) mediaBackgroundAllowed = enabled
          webView.evaluateJavascript(
            "window.__NETSANCTUM_BACKGROUND_MEDIA__=${if (enabled) "true" else "false"}",
            null,
          )
        }
        index == scales.size + 2 ->
          showShortcutDialog(webView, nodeUri, moduleId, moduleTitle, modulePath)
        index == scales.size + 3 -> webView.clearCache(true)
        else -> {
          val themes = themeChoices
          showChoicePopup(anchor, themes.map { it.label }, themes.indexOfFirst { it.selected }) { chosen ->
            setTheme(webView, themes[chosen].id)
          }
        }
      }
    }
  }

  private fun showShortcutDialog(
    webView: WebView,
    nodeUri: Uri,
    knownModuleId: String,
    knownModuleTitle: String,
    knownModulePath: String,
  ) {
    if (
      knownModuleTitle.isNotEmpty() &&
      validRelativeUrl(knownModulePath) &&
      (knownModuleId.isEmpty() || validId(knownModuleId))
    ) {
      showShortcutFields(nodeUri, knownModuleId, knownModuleTitle, knownModulePath)
      return
    }
    val script = """
      (() => {
        const selects = [...document.querySelectorAll('body > nav select')];
        const language = document.querySelector('body > nav select[name="lang"]');
        const select = selects.find(item => item !== language && [...item.options].some(option => option.value.startsWith('/')));
        if (!select) return null;
        const options = [...select.options].filter(option => option.value.startsWith('/') && !option.value.startsWith('/set-language'));
        const current = select.selectedOptions[0] || options
          .filter(option => location.pathname.startsWith(new URL(option.value, location.href).pathname))
          .sort((left, right) => right.value.length - left.value.length)[0];
        if (!current) return null;
        const explicitId = current.dataset.moduleId
          || document.querySelector('meta[name="netsanctum-module-id"]')?.content
          || document.documentElement.dataset.moduleId
          || document.body?.dataset.moduleId
          || '';
        return JSON.stringify({
          id: explicitId,
          title: current.textContent.trim(),
          path: current.value
        });
      })();
    """.trimIndent()
    webView.evaluateJavascript(script) { raw ->
      activity.runOnUiThread {
        try {
          val encoded = org.json.JSONTokener(raw).nextValue() as? String
          val module = encoded?.let { org.json.JSONObject(it) }
          val moduleId = module?.optString("id", "")?.trim().orEmpty()
          val moduleTitle = module?.optString("title", "")?.trim().orEmpty()
          val modulePath = module?.optString("path", "")?.trim().orEmpty()
          if (
            moduleTitle.isEmpty() ||
            !validRelativeUrl(modulePath) ||
            (moduleId.isNotEmpty() && !validId(moduleId))
          ) {
            Toast.makeText(activity, tr("Не удалось определить активный модуль", "Could not tell which module is open"), Toast.LENGTH_SHORT).show()
            return@runOnUiThread
          }

          showShortcutFields(nodeUri, moduleId, moduleTitle, modulePath)
        } catch (_: Exception) {
          Toast.makeText(activity, tr("Не удалось определить активный модуль", "Could not tell which module is open"), Toast.LENGTH_SHORT).show()
        }
      }
    }
  }

  private fun showShortcutFields(
    nodeUri: Uri,
    moduleId: String,
    moduleTitle: String,
    modulePath: String,
  ) {
    val fields = LinearLayout(activity).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(dp(20), dp(8), dp(20), 0)
    }
    val nameInput = EditText(activity).apply {
      hint = tr("Название ярлыка", "Shortcut name")
      setText("$moduleTitle · ${nodeUri.host}")
      setSelectAllOnFocus(true)
      maxLines = 1
    }
    val iconInput = EditText(activity).apply {
      hint = tr("Значок (1–2 символа)", "Icon (1–2 characters)")
      setText(defaultIconText(moduleTitle))
      setSelectAllOnFocus(true)
      maxLines = 1
    }
    fields.addView(nameInput)
    fields.addView(iconInput)
    val dialog = AlertDialog.Builder(activity)
      .setTitle(tr("Умный ярлык", "Smart shortcut"))
      .setMessage(tr("Ярлык откроет «$moduleTitle» онлайн или предложит доступную офлайн-версию.", "The shortcut opens “$moduleTitle” online or offers a saved offline version."))
      .setView(fields)
      .setNegativeButton(tr("Отмена", "Cancel"), null)
      .setPositiveButton(tr("Добавить", "Add"), null)
      .create()
    dialog.setOnShowListener {
      dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
        val error = createPinnedShortcut(
          nodeUri.toString().trimEnd('/'),
          moduleId,
          moduleTitle,
          modulePath,
          nameInput.text.toString(),
          iconInput.text.toString(),
        )
        if (error == null) {
          Toast.makeText(activity, tr("Запрос на добавление ярлыка отправлен", "Asked the launcher to add the shortcut"), Toast.LENGTH_SHORT).show()
          dialog.dismiss()
        } else {
          Toast.makeText(activity, error, Toast.LENGTH_LONG).show()
        }
      }
    }
    dialog.show()
  }

  private fun showChoicePopup(
    anchor: Button,
    choices: List<String>,
    selected: Int,
    onSelect: (Int) -> Unit,
  ) {
    val surface = themeColor("--ns-zinc-950", Color.rgb(7, 13, 11))
    val accent = themeColor("--ns-teal-400", Color.rgb(45, 212, 191))
    val text = themeColor("--ns-zinc-300", Color.rgb(190, 201, 194))
    val highlight = themeColor("--ns-zinc-800", Color.rgb(13, 35, 29))
    val panel = LinearLayout(activity).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(dp(1), dp(1), dp(1), dp(1))
      background = GradientDrawable().apply {
        setColor(surface)
        setStroke(dp(1), accent)
      }
    }
    val popup = PopupWindow(
      panel,
      maxOf(anchor.width, dp(210)),
      ViewGroup.LayoutParams.WRAP_CONTENT,
      true,
    ).apply {
      isOutsideTouchable = true
      elevation = dp(8).toFloat()
      setBackgroundDrawable(GradientDrawable().apply { setColor(surface) })
    }
    choices.forEachIndexed { index, label ->
      panel.addView(TextView(activity).apply {
        this.text = label
        setTextColor(if (index == selected) accent else text)
        setBackgroundColor(if (index == selected) highlight else Color.TRANSPARENT)
        textSize = 12f
        setPadding(dp(14), dp(13), dp(14), dp(13))
        setOnClickListener {
          popup.dismiss()
          onSelect(index)
        }
      })
    }
    popup.showAsDropDown(anchor, 0, dp(2))
  }

  private fun toolbarButton(label: String): Button = Button(activity).apply {
    text = label
    isAllCaps = false
    setTextColor(Color.rgb(45, 212, 191))
    setBackgroundColor(Color.TRANSPARENT)
    textSize = 11f
    minWidth = 0
    minimumWidth = 0
    setPadding(dp(10), 0, dp(10), 0)
  }

  private fun createPinnedShortcut(
    nodeOrigin: String,
    moduleId: String,
    moduleTitle: String,
    modulePath: String,
    requestedName: String,
    requestedIconText: String,
  ): String? {
    val nodeUri = Uri.parse(nodeOrigin)
    val name = requestedName.trim().take(40)
    val iconText = requestedIconText.trim().take(2).uppercase()
    if (
      (nodeUri.scheme != "https" && nodeUri.scheme != "http") ||
      nodeUri.host.isNullOrEmpty() ||
      (moduleId.isNotEmpty() && !validId(moduleId)) ||
      moduleTitle.trim().isEmpty() ||
      moduleTitle.length > 256 ||
      !validRelativeUrl(modulePath) ||
      name.isEmpty() ||
      iconText.isEmpty() ||
      !iconText.all { it.isLetterOrDigit() }
    ) {
      return tr("Некорректные параметры ярлыка", "Invalid shortcut")
    }
    if (!ShortcutManagerCompat.isRequestPinShortcutSupported(activity)) {
      return tr("Launcher не поддерживает ярлыки", "The launcher does not support shortcuts")
    }
    val normalizedOrigin = nodeOrigin.trimEnd('/')
    val shortcutIntent = Intent(activity, MainActivity::class.java).apply {
      action = ACTION_OPEN_SMART_MODULE
      putExtra(EXTRA_NODE_ORIGIN, normalizedOrigin)
      putExtra(EXTRA_MODULE_ID, moduleId)
      putExtra(EXTRA_MODULE_TITLE, moduleTitle.trim())
      putExtra(EXTRA_MODULE_PATH, modulePath)
      flags = Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
    }
    val shortcutKey = if (moduleId.isNotEmpty()) moduleId else modulePath
    val shortcut = ShortcutInfoCompat.Builder(
      activity,
      "$normalizedOrigin:$shortcutKey".hashCode().toUInt().toString(16),
    )
      .setShortLabel(name)
      .setLongLabel("$name · ${nodeUri.host}")
      .setIcon(IconCompat.createWithBitmap(shortcutIcon(iconText)))
      .setIntent(shortcutIntent)
      .build()
    return if (ShortcutManagerCompat.requestPinShortcut(activity, shortcut, null)) {
      null
    } else {
      tr("Не удалось добавить ярлык", "Could not add the shortcut")
    }
  }

  private fun defaultIconText(title: String): String {
    val words = title.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    return words.mapNotNull { it.firstOrNull() }.take(2).joinToString("").uppercase()
      .ifEmpty { "NC" }
  }

  private fun validRelativeUrl(value: String): Boolean {
    val uri = Uri.parse(value)
    return value.length <= 4096 &&
      value.startsWith("/") &&
      !value.startsWith("//") &&
      uri.scheme == null &&
      uri.authority == null &&
      uri.fragment == null
  }

  private fun validId(value: String): Boolean =
    value.isNotEmpty() && value.length <= 160 && value.all {
      it.isLetterOrDigit() || it == '_' || it == '-' || it == '.'
    }

  private fun captureShortcut(intent: Intent): Boolean {
    if (intent.action != ACTION_OPEN_SMART_MODULE && intent.action != LEGACY_ACTION_OPEN_OFFLINE_MODULE) return false
    val nodeOrigin = intent.getStringExtra(EXTRA_NODE_ORIGIN) ?: return false
    val moduleId = intent.getStringExtra(EXTRA_MODULE_ID) ?: return false
    val moduleTitle = intent.getStringExtra(EXTRA_MODULE_TITLE) ?: moduleId
    val modulePath = intent.getStringExtra(EXTRA_MODULE_PATH) ?: ""
    val nodeUri = Uri.parse(nodeOrigin)
    if (
      (nodeUri.scheme != "https" && nodeUri.scheme != "http") ||
      nodeUri.host.isNullOrEmpty() ||
      (moduleId.isNotEmpty() && !validId(moduleId)) ||
      (modulePath.isNotEmpty() && !validRelativeUrl(modulePath))
    ) return false
    pendingShortcutNode = nodeOrigin
    pendingShortcutModule = moduleId
    pendingShortcutTitle = moduleTitle
    pendingShortcutPath = modulePath
    intent.action = null
    return true
  }

  private fun dispatchPendingShortcut() {
    val nodeOrigin = pendingShortcutNode ?: return
    val moduleId = pendingShortcutModule ?: return
    val moduleTitle = pendingShortcutTitle ?: return
    val modulePath = pendingShortcutPath ?: return
    val payload = org.json.JSONObject().apply {
      put("nodeOrigin", nodeOrigin)
      put("moduleId", moduleId)
      put("moduleTitle", moduleTitle)
      put("modulePath", modulePath)
    }
    pendingShortcutNode = null
    pendingShortcutModule = null
    pendingShortcutTitle = null
    pendingShortcutPath = null
    shellWebView?.post {
      shellWebView?.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('netsanctum-open-shortcut',{detail:$payload}))",
        null,
      )
    }
  }

  private fun shortcutIcon(iconText: String): Bitmap {
    val size = 192
    val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bitmap)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    paint.color = Color.rgb(5, 13, 10)
    canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), paint)
    paint.style = Paint.Style.STROKE
    paint.strokeWidth = 8f
    paint.color = Color.rgb(45, 212, 191)
    canvas.drawRect(12f, 12f, size - 12f, size - 12f, paint)
    paint.style = Paint.Style.FILL
    paint.typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
    paint.textAlign = Paint.Align.CENTER
    paint.textSize = 58f
    val initials = iconText.take(2).uppercase(Locale.ROOT).ifEmpty { "NC" }
    val baseline = size / 2f - (paint.ascent() + paint.descent()) / 2f
    canvas.drawText(initials, size / 2f, baseline, paint)
    return bitmap
  }

  private fun getOrCreateVaultKey(): SecretKey {
    val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    (keyStore.getKey(VAULT_KEY_ALIAS, null) as? SecretKey)?.let { return it }
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
      init(
        KeyGenParameterSpec.Builder(
          VAULT_KEY_ALIAS,
          KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
          .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
          .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
          .build(),
      )
      generateKey()
    }
  }

  private fun clearStoredVaultKey() {
    activity.getSharedPreferences(VAULT_PREFS, Activity.MODE_PRIVATE).edit().clear().apply()
    val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    if (keyStore.containsAlias(VAULT_KEY_ALIAS)) keyStore.deleteEntry(VAULT_KEY_ALIAS)
  }

  private fun installMediaMessageListener(
    webView: WebView,
    nodeUri: Uri,
    moduleTitle: String,
    mediaOrigin: String,
  ) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return
    WebViewCompat.addWebMessageListener(webView, MEDIA_BRIDGE, setOf(mediaOrigin)) {
        sourceView, message, sourceOrigin, isMainFrame, _ ->
      val payload = message.data ?: return@addWebMessageListener
      if (!isMainFrame || sourceOrigin == null || !sameOrigin(nodeUri, sourceOrigin) || payload.length > 32_768) {
        return@addWebMessageListener
      }
      val update = try {
        org.json.JSONObject(payload)
      } catch (_: Exception) {
        return@addWebMessageListener
      }
      activity.runOnUiThread { updateMediaSession(sourceView, moduleTitle, update) }
    }
  }

  private fun updateMediaSession(webView: WebView, moduleTitle: String, update: org.json.JSONObject) {
    if (!update.optBoolean("active")) {
      if (mediaWebView !== webView) return
      mediaPlaying = false
      mediaIsVideo = false
      backgroundPlaybackExpected = false
      backgroundResumeAttempts = 0
      mediaHandler.removeCallbacks(resumeBackgroundMedia)
      updatePlaybackState()
      releaseMediaWakeLock()
      publishMediaNotification()
      mediaHandler.removeCallbacks(releaseInactiveMedia)
      mediaHandler.postDelayed(releaseInactiveMedia, MEDIA_TRANSITION_GRACE_MS)
      return
    }
    mediaHandler.removeCallbacks(releaseInactiveMedia)
    mediaHandler.removeCallbacks(stopMediaService)
    val previousTitle = mediaTitle
    mediaWebView = webView
    val reportedPlaying = update.optBoolean("playing")
    mediaIsVideo = update.optString("kind") == "video"
    mediaBackgroundAllowed = update.optBoolean("backgroundAllowed", true)
    val shouldResumeInBackground = activityPaused &&
      backgroundPlaybackExpected &&
      mediaBackgroundAllowed &&
      backgroundResumeAttempts > 0
    mediaPlaying = reportedPlaying || shouldResumeInBackground
    mediaVideoWidth = update.optInt("videoWidth", 16).coerceAtLeast(1)
    mediaVideoHeight = update.optInt("videoHeight", 9).coerceAtLeast(1)
    mediaTitle = update.optString("title").trim().take(256).ifEmpty { moduleTitle.ifEmpty { "Netsanctum Client" } }
    mediaSubtitle = update.optString("artist").trim().take(256)
      .ifEmpty { update.optString("album").trim().take(256) }
      .ifEmpty { moduleTitle.ifEmpty { "Netsanctum" } }
    mediaPositionMs = (update.optDouble("position", 0.0).coerceAtLeast(0.0) * 1_000).toLong()
    mediaDurationMs = update.optDouble("duration", -1.0)
      .takeIf { it.isFinite() && it >= 0.0 }
      ?.times(1_000)
      ?.toLong() ?: -1L
    mediaPlaybackRate = update.optDouble("playbackRate", 1.0)
      .takeIf { it.isFinite() && it > 0.0 }
      ?.toFloat() ?: 1f

    ensureMediaSession()
    updatePlaybackState()
    val artworkUrl = update.optString("artwork").trim()
    if (artworkUrl != mediaArtworkUrl) {
      mediaArtworkUrl = artworkUrl
      mediaArtworkSource = null
      mediaArtwork = makeMediaArtwork(mediaTitle)
      updateMediaMetadata()
      if (artworkUrl.isNotEmpty()) loadMediaArtwork(webView, artworkUrl)
    } else {
      if (previousTitle != mediaTitle) mediaArtwork = makeMediaArtwork(mediaTitle, mediaArtworkSource)
      updateMediaMetadata()
    }

    if (mediaPlaying) {
      acquireMediaWakeLock()
      startMediaService()
    } else {
      releaseMediaWakeLock()
      mediaHandler.postDelayed(stopMediaService, MEDIA_PAUSE_GRACE_MS)
    }
    publishMediaNotification()
  }

  private fun ensureMediaSession() {
    if (mediaSession != null) return
    mediaSession = MediaSession(activity, "NetsanctumMedia").apply {
      setCallback(object : MediaSession.Callback() {
        override fun onPlay() = requestMediaPlay()
        override fun onPause() = requestMediaPause()
        override fun onStop() = requestMediaPause()
        override fun onSeekTo(position: Long) = controlMedia("seek", position / 1_000.0)
        override fun onRewind() = controlMedia("back")
        override fun onFastForward() = controlMedia("forward")
        override fun onSkipToNext() = controlMedia("nexttrack")
        override fun onSkipToPrevious() = controlMedia("previoustrack")
      })
      setSessionActivity(contentIntent())
      isActive = true
    }
  }

  private fun updatePlaybackState() {
    val actions = PlaybackState.ACTION_PLAY or
      PlaybackState.ACTION_PAUSE or
      PlaybackState.ACTION_PLAY_PAUSE or
      PlaybackState.ACTION_SEEK_TO or
      PlaybackState.ACTION_REWIND or
      PlaybackState.ACTION_FAST_FORWARD or
      PlaybackState.ACTION_SKIP_TO_NEXT or
      PlaybackState.ACTION_SKIP_TO_PREVIOUS or
      PlaybackState.ACTION_STOP
    val state = if (mediaPlaying) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED
    mediaSession?.setPlaybackState(
      PlaybackState.Builder()
        .setActions(actions)
        .setState(state, mediaPositionMs, if (mediaPlaying) mediaPlaybackRate else 0f, SystemClock.elapsedRealtime())
        .build(),
    )
  }

  private fun updateMediaMetadata() {
    val metadata = MediaMetadata.Builder()
      .putString(MediaMetadata.METADATA_KEY_TITLE, mediaTitle)
      .putString(MediaMetadata.METADATA_KEY_ARTIST, mediaSubtitle)
      .putString(MediaMetadata.METADATA_KEY_ALBUM, "Netsanctum Client")
      .putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, mediaArtwork)
      .putBitmap(MediaMetadata.METADATA_KEY_DISPLAY_ICON, mediaArtwork)
    if (mediaDurationMs >= 0) metadata.putLong(MediaMetadata.METADATA_KEY_DURATION, mediaDurationMs)
    mediaSession?.setMetadata(metadata.build())
  }

  private fun controlMedia(action: String, value: Double? = null) {
    val webView = mediaWebView ?: return
    val argument = value?.toString() ?: "null"
    webView.post {
      if (mediaWebView !== webView) return@post
      webView.evaluateJavascript(
        "window.__NETSANCTUM_MEDIA_CONTROL__?.(${org.json.JSONObject.quote(action)},$argument)",
        null,
      )
    }
  }

  private fun handleMediaIntent(action: String?): Boolean {
    when (action) {
      ACTION_MEDIA_PLAY -> requestMediaPlay()
      ACTION_MEDIA_PAUSE -> requestMediaPause()
      ACTION_MEDIA_BACK -> controlMedia("back")
      ACTION_MEDIA_FORWARD -> controlMedia("forward")
      ACTION_MEDIA_PREVIOUS -> controlMedia("previoustrack")
      ACTION_MEDIA_NEXT -> controlMedia("nexttrack")
      else -> return false
    }
    return true
  }

  private fun requestMediaPlay() {
    if (activityPaused && mediaBackgroundAllowed) {
      backgroundPlaybackExpected = true
      backgroundResumeAttempts = BACKGROUND_RESUME_ATTEMPTS
      scheduleBackgroundResume()
    }
    controlMedia("play")
  }

  private fun requestMediaPause() {
    mediaPlaying = false
    backgroundPlaybackExpected = false
    backgroundResumeAttempts = 0
    mediaHandler.removeCallbacks(resumeBackgroundMedia)
    controlMedia("pause")
  }

  private fun acquireMediaWakeLock() {
    if (mediaWakeLock?.isHeld == true) return
    mediaWakeLock = (activity.getSystemService(Context.POWER_SERVICE) as PowerManager)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Netsanctum:MediaPlayback")
      .apply {
        setReferenceCounted(false)
        acquire(12 * 60 * 60 * 1_000L)
      }
  }

  private fun releaseMediaWakeLock() {
    mediaWakeLock?.takeIf { it.isHeld }?.release()
    mediaWakeLock = null
  }

  private fun startMediaService() {
    if (mediaServiceStarted) return
    try {
      mediaServiceStarted = true
      ContextCompat.startForegroundService(activity, Intent(activity, MediaPlaybackService::class.java))
    } catch (_: RuntimeException) {
      mediaServiceStarted = false
    }
  }

  private fun publishMediaNotification() {
    try {
      activity.getSystemService(NotificationManager::class.java)
        .notify(MEDIA_NOTIFICATION_ID, buildMediaNotification())
    } catch (_: SecurityException) {
      requestNotificationPermission()
    }
  }

  internal fun buildMediaNotification(): Notification {
    val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      Notification.Builder(activity, MEDIA_CHANNEL)
    } else {
      @Suppress("DEPRECATION")
      Notification.Builder(activity)
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) builder.setColorized(true)
    val toggleAction = if (mediaPlaying) ACTION_MEDIA_PAUSE else ACTION_MEDIA_PLAY
    val toggleIcon = if (mediaPlaying) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play
    return builder
      .setSmallIcon(activity.applicationInfo.icon)
      .setLargeIcon(mediaArtwork ?: makeMediaArtwork(mediaTitle))
      .setContentTitle(mediaTitle)
      .setContentText(mediaSubtitle)
      .setSubText("NETSANCTUM")
      .setColor(Color.rgb(5, 18, 16))
      .setCategory(Notification.CATEGORY_TRANSPORT)
      .setVisibility(Notification.VISIBILITY_PUBLIC)
      .setOnlyAlertOnce(true)
      .setShowWhen(false)
      .setOngoing(mediaPlaying)
      .setContentIntent(contentIntent())
      .addAction(notificationAction(android.R.drawable.ic_media_previous, tr("Предыдущий", "Previous"), ACTION_MEDIA_PREVIOUS, 1))
      .addAction(notificationAction(toggleIcon, if (mediaPlaying) tr("Пауза", "Pause") else tr("Играть", "Play"), toggleAction, 2))
      .addAction(notificationAction(android.R.drawable.ic_media_next, tr("Следующий", "Next"), ACTION_MEDIA_NEXT, 3))
      .setStyle(
        Notification.MediaStyle()
          .setMediaSession(mediaSession?.sessionToken)
          .setShowActionsInCompactView(0, 1, 2),
      )
      .build()
  }

  private fun notificationAction(icon: Int, title: String, action: String, requestCode: Int): Notification.Action =
    Notification.Action.Builder(Icon.createWithResource(activity, icon), title, PendingIntent.getBroadcast(
      activity,
      requestCode,
      Intent(activity, MediaActionReceiver::class.java).setAction(action),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )).build()

  private fun contentIntent(): PendingIntent {
    val intent = activity.packageManager.getLaunchIntentForPackage(activity.packageName)
      ?: Intent(activity, activity::class.java)
    return PendingIntent.getActivity(
      activity,
      0,
      intent,
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
  }

  private fun loadMediaArtwork(webView: WebView, artworkUrl: String) {
    val pageUri = Uri.parse(webView.url ?: return)
    val artworkUri = Uri.parse(artworkUrl)
    if (artworkUri.scheme !in setOf("https", "http") || !sameOrigin(pageUri, artworkUri)) return
    val cookie = CookieManager.getInstance().getCookie(artworkUrl)
    artworkExecutor.execute {
      val bitmap = try {
        val connection = URL(artworkUrl).openConnection() as HttpURLConnection
        connection.connectTimeout = 5_000
        connection.readTimeout = 10_000
        connection.instanceFollowRedirects = false
        cookie?.let { connection.setRequestProperty("Cookie", it) }
        val data = connection.inputStream.use { input ->
          val bytes = ByteArrayOutputStream()
          val buffer = ByteArray(16_384)
          var total = 0
          while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            total += read
            if (total > MAX_ARTWORK_BYTES) throw IllegalArgumentException("Artwork is too large")
            bytes.write(buffer, 0, read)
          }
          bytes.toByteArray()
        }
        connection.disconnect()
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        var sampleSize = 1
        while (bounds.outWidth / sampleSize > 1_024 || bounds.outHeight / sampleSize > 1_024) {
          sampleSize *= 2
        }
        BitmapFactory.decodeByteArray(
          data,
          0,
          data.size,
          BitmapFactory.Options().apply { inSampleSize = sampleSize },
        )
      } catch (_: Exception) {
        null
      }
      if (bitmap != null) {
        activity.runOnUiThread {
          if (mediaWebView === webView && mediaArtworkUrl == artworkUrl) {
            mediaArtworkSource = bitmap
            mediaArtwork = makeMediaArtwork(mediaTitle, bitmap)
            updateMediaMetadata()
            publishMediaNotification()
          }
        }
      }
    }
  }

  private fun makeMediaArtwork(title: String, source: Bitmap? = null): Bitmap {
    val size = 512
    val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bitmap)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    if (source != null) {
      val sourceRatio = source.width.toFloat() / source.height
      val targetRatio = 1f
      val crop = if (sourceRatio > targetRatio) {
        val width = (source.height * targetRatio).toInt()
        Rect((source.width - width) / 2, 0, (source.width + width) / 2, source.height)
      } else {
        val height = (source.width / targetRatio).toInt()
        Rect(0, (source.height - height) / 2, source.width, (source.height + height) / 2)
      }
      canvas.drawBitmap(source, crop, Rect(0, 0, size, size), paint)
      paint.color = Color.argb(196, 2, 9, 8)
      canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), paint)
    } else {
      paint.shader = LinearGradient(
        0f,
        0f,
        size.toFloat(),
        size.toFloat(),
        intArrayOf(Color.rgb(2, 9, 8), Color.rgb(5, 24, 21), Color.rgb(9, 45, 39)),
        null,
        Shader.TileMode.CLAMP,
      )
      canvas.drawRect(0f, 0f, size.toFloat(), size.toFloat(), paint)
    }
    paint.shader = null
    paint.style = Paint.Style.STROKE
    paint.strokeWidth = 8f
    paint.color = Color.rgb(45, 212, 191)
    canvas.drawRect(24f, 24f, size - 24f, size - 24f, paint)
    paint.style = Paint.Style.FILL
    paint.color = Color.rgb(45, 212, 191)
    canvas.drawRect(24f, 24f, 104f, 36f, paint)
    canvas.drawRect(size - 36f, 24f, size - 24f, 132f, paint)
    canvas.drawRect(24f, size - 42f, size - 148f, size - 24f, paint)
    paint.typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
    paint.textAlign = Paint.Align.LEFT
    paint.color = Color.WHITE
    paint.textSize = 64f
    canvas.drawText("NS", 54f, 224f, paint)
    paint.color = Color.rgb(153, 246, 228)
    paint.textSize = 21f
    paint.letterSpacing = 0.18f
    canvas.drawText("NETSANCTUM", 58f, 266f, paint)
    paint.color = Color.argb(210, 229, 241, 238)
    paint.textSize = 18f
    paint.letterSpacing = 0.02f
    val caption = title.uppercase(Locale.ROOT).replace(Regex("\\s+"), " ").take(32)
    canvas.drawText(caption, 58f, 398f, paint)
    return bitmap
  }

  private fun releaseMedia(webView: WebView? = null) {
    if (webView != null && mediaWebView !== webView) return
    mediaHandler.removeCallbacks(releaseInactiveMedia)
    mediaHandler.removeCallbacks(stopMediaService)
    mediaHandler.removeCallbacks(resumeBackgroundMedia)
    releaseMediaWakeLock()
    MediaPlaybackService.stopPlayback()
    activity.stopService(Intent(activity, MediaPlaybackService::class.java))
    mediaServiceStarted = false
    activity.getSystemService(NotificationManager::class.java).cancel(MEDIA_NOTIFICATION_ID)
    mediaSession?.isActive = false
    mediaSession?.release()
    mediaSession = null
    mediaWebView = null
    mediaPlaying = false
    mediaIsVideo = false
    backgroundPlaybackExpected = false
    backgroundResumeAttempts = 0
    mediaArtwork = null
    mediaArtworkSource = null
    mediaArtworkUrl = null
  }

  private fun enterPictureInPicture() {
    if (
      Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
      !mediaPlaying ||
      !mediaIsVideo ||
      !mediaBackgroundAllowed ||
      activeNodeContainer == null ||
      activity.isFinishing ||
      activity.isInPictureInPictureMode
    ) {
      return
    }
    val aspectRatio = when {
      mediaVideoWidth.toDouble() / mediaVideoHeight < 100.0 / 239.0 -> Rational(100, 239)
      mediaVideoWidth.toDouble() / mediaVideoHeight > 239.0 / 100.0 -> Rational(239, 100)
      else -> Rational(mediaVideoWidth, mediaVideoHeight)
    }
    val params = PictureInPictureParams.Builder()
      .setAspectRatio(aspectRatio)
      .build()
    val setPipMode = setActiveNodePipMode ?: return
    setPipMode(true)
    try {
      if (!activity.enterPictureInPictureMode(params)) setPipMode(false)
    } catch (_: IllegalArgumentException) {
      setPipMode(false)
    } catch (_: IllegalStateException) {
      setPipMode(false)
    }
  }

  private fun pictureInPictureModeChanged(inPictureInPictureMode: Boolean) {
    setActiveNodePipMode?.invoke(inPictureInPictureMode)
  }

  private fun activityPaused() {
    activityPaused = true
    backgroundPlaybackExpected = mediaPlaying && mediaBackgroundAllowed
    backgroundResumeAttempts = if (backgroundPlaybackExpected) BACKGROUND_RESUME_ATTEMPTS else 0
    if (backgroundPlaybackExpected) scheduleBackgroundResume()
  }

  private fun activityResumed() {
    activityPaused = false
    mediaHandler.removeCallbacks(resumeBackgroundMedia)
    if (backgroundPlaybackExpected) controlMedia("play")
    backgroundPlaybackExpected = false
    backgroundResumeAttempts = 0
  }

  private fun scheduleBackgroundResume() {
    mediaHandler.removeCallbacks(resumeBackgroundMedia)
    mediaWebView?.onResume()
    mediaHandler.postDelayed(resumeBackgroundMedia, 250)
  }

  private fun handleBackPressed(): Boolean {
    if (switcher != null) {
      closeSwitcher()
      return true
    }
    return handleActiveNodeBack?.invoke() ?: false
  }

  private fun dp(value: Int): Int =
    (value * activity.resources.displayMetrics.density).toInt()

  private fun isDownloadRequest(uri: Uri): Boolean =
    uri.scheme == "https" &&
      uri.host == "mobile.netsanctum.invalid" &&
      uri.path == "/download-package"

  private fun requestDownload(manifestUrl: String) {
    val manifest = Uri.parse(manifestUrl)
    if (
      manifestUrl.length > 4096 ||
      !manifestUrl.startsWith("/") ||
      manifestUrl.startsWith("//") ||
      manifest.scheme != null ||
      manifest.authority != null ||
      manifest.fragment != null
    ) {
      Toast.makeText(activity, tr("Некорректный manifest", "Invalid manifest"), Toast.LENGTH_SHORT).show()
      return
    }
    requestNotificationPermission()
    val quotedManifest = org.json.JSONObject.quote(manifestUrl)
    shellWebView?.post {
      shellWebView?.evaluateJavascript(
        "window.dispatchEvent(new CustomEvent('netsanctum-download-request',{detail:$quotedManifest}))",
        null,
      )
    }
    Toast.makeText(activity, tr("Загрузка package начата", "Package download started"), Toast.LENGTH_SHORT).show()
  }

  private fun answerLocationRequest(granted: Boolean) {
    val (origin, callback) = pendingLocation ?: return
    pendingLocation = null
    activity.runOnUiThread { callback.invoke(origin, granted, false) }
  }

  private fun answerAudioRequest(granted: Boolean) {
    val request = pendingAudioRequest ?: return
    pendingAudioRequest = null
    activity.runOnUiThread {
      if (granted) request.grant(request.resources) else request.deny()
    }
  }

  private fun requestNotificationPermission() {
    if (
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
      !notificationPermissionRequested &&
      ActivityCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) !=
        PackageManager.PERMISSION_GRANTED
    ) {
      notificationPermissionRequested = true
      ActivityCompat.requestPermissions(
        activity,
        arrayOf(Manifest.permission.POST_NOTIFICATIONS),
        NOTIFICATION_PERMISSION_REQUEST,
      )
    }
  }

  private fun createNotificationChannels() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
    val downloadChannel = NotificationChannel(
      DOWNLOAD_CHANNEL,
      tr("Загрузки Netsanctum Client", "Netsanctum Client downloads"),
      NotificationManager.IMPORTANCE_LOW,
    )
    val mediaChannel = NotificationChannel(
      MEDIA_CHANNEL,
      tr("Медиа Netsanctum Client", "Netsanctum Client media"),
      NotificationManager.IMPORTANCE_LOW,
    ).apply {
      description = tr("Управление аудио и видео из модулей Netsanctum", "Controls for audio and video from Netsanctum modules")
      setShowBadge(false)
    }
    activity.getSystemService(NotificationManager::class.java)
      .createNotificationChannels(listOf(downloadChannel, mediaChannel))
  }

  companion object {
    private const val MAX_TABS = 8
    private const val MAX_ALIVE = 3
    @Volatile private var activePlugin: WeakReference<NodeViewPlugin>? = null
    private const val DOWNLOAD_CHANNEL = "netsanctum_downloads"
    internal const val DOWNLOAD_NOTIFICATION_ID = 4101
    private const val NOTIFICATION_PERMISSION_REQUEST = 4102
    internal const val AUDIO_PERMISSION_REQUEST = 4103
    internal const val LOCATION_PERMISSION_REQUEST = 4104
    private const val MEDIA_CHANNEL = "netsanctum_media"
    internal const val MEDIA_NOTIFICATION_ID = 4201
    private const val MEDIA_BRIDGE = "NetsanctumMedia"
    private const val MAX_ARTWORK_BYTES = 8 * 1024 * 1024
    private const val MEDIA_TRANSITION_GRACE_MS = 30_000L
    private const val MEDIA_PAUSE_GRACE_MS = 30_000L
    private const val BACKGROUND_RESUME_ATTEMPTS = 3
    internal const val ACTION_MEDIA_PLAY = "dev.netsanctum.desktop.MEDIA_PLAY"
    internal const val ACTION_MEDIA_PAUSE = "dev.netsanctum.desktop.MEDIA_PAUSE"
    internal const val ACTION_MEDIA_BACK = "dev.netsanctum.desktop.MEDIA_BACK"
    internal const val ACTION_MEDIA_FORWARD = "dev.netsanctum.desktop.MEDIA_FORWARD"
    internal const val ACTION_MEDIA_PREVIOUS = "dev.netsanctum.desktop.MEDIA_PREVIOUS"
    internal const val ACTION_MEDIA_NEXT = "dev.netsanctum.desktop.MEDIA_NEXT"
    private const val ACTION_OPEN_SMART_MODULE = "dev.netsanctum.desktop.OPEN_SMART_MODULE"
    private const val LEGACY_ACTION_OPEN_OFFLINE_MODULE = "dev.netsanctum.desktop.OPEN_OFFLINE_MODULE"
    private const val EXTRA_NODE_ORIGIN = "node_origin"
    private const val EXTRA_MODULE_ID = "module_id"
    private const val EXTRA_MODULE_TITLE = "module_title"
    private const val EXTRA_MODULE_PATH = "module_path"
    private const val VAULT_PREFS = "netsanctum_vault_key"
    private const val VAULT_KEY_ALIAS = "netsanctum_vault_key_v1"

    internal fun dispatchMediaAction(action: String?) {
      activePlugin?.get()?.handleMediaIntent(action)
    }

    internal fun foregroundMediaNotification(): Notification? =
      activePlugin?.get()?.takeIf { it.mediaPlaying }?.buildMediaNotification()

    internal fun foregroundDownloadNotification(): Notification? =
      activePlugin?.get()?.downloadNotification

    internal fun downloadServiceStopped() {
      activePlugin?.get()?.downloadServiceStarted = false
    }

    internal fun mediaServiceStopped() {
      activePlugin?.get()?.mediaServiceStarted = false
    }

    internal fun enterPictureInPicture() {
      activePlugin?.get()?.enterPictureInPicture()
    }

    internal fun pictureInPictureModeChanged(inPictureInPictureMode: Boolean) {
      activePlugin?.get()?.pictureInPictureModeChanged(inPictureInPictureMode)
    }

    internal fun audioPermissionResult(granted: Boolean) {
      activePlugin?.get()?.answerAudioRequest(granted)
    }

    internal fun locationPermissionResult(granted: Boolean) {
      activePlugin?.get()?.answerLocationRequest(granted)
    }

    internal fun handleBackPressed(): Boolean =
      activePlugin?.get()?.handleBackPressed() ?: false

    internal fun activityPaused() {
      activePlugin?.get()?.activityPaused()
    }

    internal fun activityResumed() {
      activePlugin?.get()?.activityResumed()
    }

    internal fun activityDestroyed(destroyedActivity: Activity) {
      BackgroundModules.detachAll(destroyedActivity)
      val plugin = activePlugin?.get()?.takeIf { it.activity === destroyedActivity } ?: return
      BackgroundModules.changed = null
      plugin.closeAllTabs()
      plugin.releaseMedia()
      activePlugin = null
    }
  }

  private fun sameOrigin(expected: Uri, actual: Uri): Boolean {
    fun effectivePort(uri: Uri): Int = when {
      uri.port != -1 -> uri.port
      uri.scheme == "https" -> 443
      else -> 80
    }
    return expected.scheme == actual.scheme &&
      expected.host == actual.host &&
      effectivePort(expected) == effectivePort(actual)
  }
}

class MediaActionReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    NodeViewPlugin.dispatchMediaAction(intent.action)
  }
}

class MediaPlaybackService : Service() {
  override fun onCreate() {
    super.onCreate()
    activeService = WeakReference(this)
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val notification = NodeViewPlugin.foregroundMediaNotification()
    if (notification == null) {
      stopSelf()
      return START_NOT_STICKY
    }
    startForeground(NodeViewPlugin.MEDIA_NOTIFICATION_ID, notification)
    return START_NOT_STICKY
  }

  override fun onDestroy() {
    if (activeService?.get() === this) activeService = null
    NodeViewPlugin.mediaServiceStopped()
    super.onDestroy()
  }

  private fun stopPlaybackService() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
      stopForeground(STOP_FOREGROUND_DETACH)
    } else {
      @Suppress("DEPRECATION")
      stopForeground(false)
    }
    stopSelf()
  }

  companion object {
    @Volatile private var activeService: WeakReference<MediaPlaybackService>? = null

    internal fun stopPlayback() {
      activeService?.get()?.stopPlaybackService()
    }
  }
}

/**
 * Keeps a package save alive while the app is in the background or the screen
 * is off. Without it Android freezes the process and the transfer stalls until
 * the app is opened again.
 */
class DownloadService : Service() {
  private var wakeLock: PowerManager.WakeLock? = null

  override fun onCreate() {
    super.onCreate()
    activeService = WeakReference(this)
    wakeLock = (getSystemService(Context.POWER_SERVICE) as PowerManager)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Netsanctum:PackageDownload")
      .apply {
        setReferenceCounted(false)
        // Bounded, so a save that never reports its end cannot hold the CPU forever.
        acquire(2 * 60 * 60 * 1_000L)
      }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val notification = NodeViewPlugin.foregroundDownloadNotification()
    if (notification == null) {
      stopSelf()
      return START_NOT_STICKY
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(
        NodeViewPlugin.DOWNLOAD_NOTIFICATION_ID,
        notification,
        android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
      )
    } else {
      startForeground(NodeViewPlugin.DOWNLOAD_NOTIFICATION_ID, notification)
    }
    return START_NOT_STICKY
  }

  override fun onDestroy() {
    wakeLock?.takeIf { it.isHeld }?.release()
    wakeLock = null
    if (activeService?.get() === this) activeService = null
    NodeViewPlugin.downloadServiceStopped()
    super.onDestroy()
  }

  private fun stopDownloadService() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
      stopForeground(STOP_FOREGROUND_DETACH)
    } else {
      @Suppress("DEPRECATION")
      stopForeground(false)
    }
    stopSelf()
  }

  companion object {
    @Volatile private var activeService: WeakReference<DownloadService>? = null

    internal fun stopDownload() {
      activeService?.get()?.stopDownloadService()
    }
  }
}
