package dev.netsanctum.desktop

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import java.lang.ref.WeakReference

/**
 * The hidden copies of installed modules with `background`: a WebView each,
 * made with the application's context so it outlives the activity for as long
 * as the process does. [ModuleBackgroundService] keeps the process, with a
 * notification that names them and can stop them all.
 *
 * Such a view is never shown. It gets no device, no dialog, no file chooser,
 * no new window and no download, and follows no link out of its own address.
 * Everything here runs on the main thread.
 */
internal object BackgroundModules {
  const val COOKIE = "netsanctum_background"

  private class Copy(
    val id: String,
    val title: String,
    val url: String,
    val origin: String,
    val webView: AwakeWebView,
  )

  private val copies = linkedMapOf<String, Copy>()
  private val main = Handler(Looper.getMainLooper())
  private var attachedTo: WeakReference<Activity>? = null
  private var appContext: Context? = null

  /**
   * Told when the set of copies changes, because the app's one proxy depends on
   * it; calls its argument once the proxy is in place.
   */
  @Volatile var changed: ((then: () -> Unit) -> Unit)? = null

  /**
   * Set while the compiled-in module `devices` is on: it needs the service but
   * has no view here. Called when the person presses the notification's button.
   */
  private var devicesStopped: (() -> Unit)? = null

  fun holdDevices(context: Context, stopped: (() -> Unit)?) {
    main.post {
      devicesStopped = stopped
      if (stopped == null) DeviceVoice.stop()
      DeviceControl.keepWifi(context, stopped != null)
      ModuleBackgroundService.update(context)
    }
  }

  /** The device that looks at a tab now, for the notification to say so. */
  private var viewer: String? = null
  private val unwatched = Runnable {
    viewer = null
    appContext?.let { ModuleBackgroundService.update(it) }
  }

  fun viewer(): String? = viewer

  /** At every question of [name]; it looks no more when they stop. */
  fun watched(context: Context, name: String) {
    appContext = context
    main.removeCallbacks(unwatched)
    main.postDelayed(unwatched, 10_000)
    if (viewer == name) return
    viewer = name
    ModuleBackgroundService.update(context)
  }

  /** The button of the notification. */
  fun stopAll(context: Context) {
    val stopped = devicesStopped
    devicesStopped = null
    DeviceVoice.stop()
    DeviceControl.keepWifi(context, false)
    close(null)
    ModuleBackgroundService.update(context)
    stopped?.invoke()
  }

  /** `http://127.0.0.1:port` of every copy. */
  fun origins(): List<String> = copies.values.map { it.origin }

  fun titles(): List<String> =
    copies.values.map { it.title } +
      listOfNotNull(devicesStopped?.let { tr("Мои устройства", "My devices") })

  fun isEmpty(): Boolean = copies.isEmpty() && devicesStopped == null

  fun open(context: Context, id: String, title: String, url: String, origin: String, token: String) {
    main.post {
      close(id, quietly = true)
      val app = context.applicationContext
      appContext = app
      val webView = AwakeWebView(app)
      val home = Uri.parse(origin)
      webView.setBackgroundColor(Color.TRANSPARENT)
      webView.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
      webView.isFocusable = false
      webView.settings.apply {
        javaScriptEnabled = true
        domStorageEnabled = false
        setGeolocationEnabled(false)
        mediaPlaybackRequiresUserGesture = true
        allowFileAccess = false
        allowContentAccess = false
        javaScriptCanOpenWindowsAutomatically = false
        setSupportMultipleWindows(false)
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
      }
      webView.webChromeClient = object : WebChromeClient() {
        override fun onPermissionRequest(request: PermissionRequest) = request.deny()

        override fun onGeolocationPermissionsShowPrompt(
          origin: String,
          callback: GeolocationPermissions.Callback,
        ) = callback.invoke(origin, false, false)

        // Nobody is there to answer.
        override fun onJsAlert(view: WebView, url: String, message: String, result: JsResult): Boolean {
          result.cancel()
          return true
        }

        override fun onJsConfirm(view: WebView, url: String, message: String, result: JsResult): Boolean {
          result.cancel()
          return true
        }

        override fun onJsPrompt(
          view: WebView,
          url: String,
          message: String,
          defaultValue: String?,
          result: JsPromptResult,
        ): Boolean {
          result.cancel()
          return true
        }

        override fun onShowFileChooser(
          view: WebView,
          filePathCallback: ValueCallback<Array<Uri>>,
          fileChooserParams: FileChooserParams,
        ): Boolean {
          filePathCallback.onReceiveValue(null)
          return true
        }
      }
      webView.webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
          !sameOrigin(home, request.url)
      }
      val cookies = CookieManager.getInstance()
      cookies.setAcceptCookie(true)
      cookies.setAcceptThirdPartyCookies(webView, false)
      cookies.setCookie(url, "$COOKIE=$token; Path=/; HttpOnly; SameSite=Lax")
      cookies.flush()
      copies[id] = Copy(id, title, url, origin, webView)
      attachedTo?.get()?.let { attach(it, webView) }
      ModuleBackgroundService.update(app)
      // The proxy first: the page loads once it is in place.
      val load = { if (copies[id]?.webView === webView) webView.loadUrl(url) }
      changed?.invoke(load) ?: load()
    }
  }

  /** One copy, or every one with `null`. */
  fun close(id: String?, quietly: Boolean = false) {
    if (Looper.myLooper() != Looper.getMainLooper()) {
      main.post { close(id, quietly) }
      return
    }
    val closing = if (id == null) copies.values.toList() else listOfNotNull(copies[id])
    if (closing.isEmpty()) return
    for (copy in closing) {
      copies.remove(copy.id)
      CookieManager.getInstance().setCookie(copy.url, "$COOKIE=; Path=/; Max-Age=0")
      WebStorage.getInstance().deleteOrigin(copy.origin)
      (copy.webView.parent as? ViewGroup)?.removeView(copy.webView)
      copy.webView.stopLoading()
      copy.webView.destroy()
    }
    if (quietly) return
    changed?.invoke {}
    appContext?.let { ModuleBackgroundService.update(it) }
  }

  /**
   * In a window, out of sight, a view runs like one on the screen; out of any
   * window the engine treats it as hidden and slows its timers. So the copies
   * sit behind everything in the activity while there is one.
   */
  fun attachAll(activity: Activity) {
    main.post {
      attachedTo = WeakReference(activity)
      for (copy in copies.values) attach(activity, copy.webView)
    }
  }

  fun detachAll(activity: Activity) {
    main.post {
      if (attachedTo?.get() === activity) attachedTo = null
      for (copy in copies.values) {
        if ((copy.webView.parent as? View)?.context === activity) {
          (copy.webView.parent as? ViewGroup)?.removeView(copy.webView)
        }
      }
    }
  }

  private fun attach(activity: Activity, webView: AwakeWebView) {
    val content = activity.findViewById<ViewGroup>(android.R.id.content) ?: return
    (webView.parent as? ViewGroup)?.removeView(webView)
    webView.alpha = 0f
    content.addView(webView, 0, FrameLayout.LayoutParams(1, 1))
  }

  private fun sameOrigin(expected: Uri, actual: Uri): Boolean =
    expected.scheme == actual.scheme &&
      expected.host == actual.host &&
      expected.port == actual.port
}

/** Never paused for being out of sight: there is nothing to see. */
internal class AwakeWebView(context: Context) : WebView(context) {
  override fun onWindowVisibilityChanged(visibility: Int) {
    super.onWindowVisibilityChanged(View.VISIBLE)
  }
}

/**
 * Keeps the process while a module works in the background. The notification
 * says which, and its button stops them until the client or the person starts
 * them again.
 */
class ModuleBackgroundService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    // Always first: a service started in the foreground has to say so in time.
    val notification = notification(this)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
      startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
    } else {
      startForeground(NOTIFICATION_ID, notification)
    }
    if (intent?.action == ACTION_QUIET) {
      Handler(Looper.getMainLooper()).post { DeviceVoice.quiet() }
    } else if (intent?.action == ACTION_STOP) {
      Handler(Looper.getMainLooper()).post { BackgroundModules.stopAll(this) }
    } else if (BackgroundModules.isEmpty()) {
      finish()
    }
    return START_NOT_STICKY
  }

  private fun finish() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
      stopForeground(STOP_FOREGROUND_REMOVE)
    } else {
      @Suppress("DEPRECATION")
      stopForeground(true)
    }
    stopSelf()
  }

  companion object {
    private const val CHANNEL = "netsanctum_modules"
    private const val NOTIFICATION_ID = 4301
    private const val ACTION_STOP = "dev.netsanctum.desktop.STOP_BACKGROUND_MODULES"
    private const val ACTION_QUIET = "dev.netsanctum.desktop.QUIET_DEVICE_VOICE"

    /** Started, told of a change, or stopped when nothing is left. */
    internal fun update(context: Context) {
      val app = context.applicationContext
      val intent = Intent(app, ModuleBackgroundService::class.java)
      if (BackgroundModules.isEmpty()) {
        app.stopService(intent)
        return
      }
      try {
        ContextCompat.startForegroundService(app, intent)
      } catch (error: Exception) {
        // Android 12 and later refuse it from the background; the copies run
        // anyway while the process lasts.
        android.util.Log.w("Netsanctum", "background modules: ${error.message}")
      }
    }

    private fun notification(context: Context): Notification {
      val manager = context.getSystemService(NotificationManager::class.java)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        manager.createNotificationChannel(
          NotificationChannel(
            CHANNEL,
            tr("Модули в фоне", "Modules in the background"),
            NotificationManager.IMPORTANCE_LOW,
          ).apply { setShowBadge(false) },
        )
      }
      val stop = PendingIntent.getService(
        context,
        0,
        Intent(context, ModuleBackgroundService::class.java).setAction(ACTION_STOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      val open = context.packageManager.getLaunchIntentForPackage(context.packageName)?.let {
        PendingIntent.getActivity(context, 0, it, PendingIntent.FLAG_IMMUTABLE)
      }
      val titles = BackgroundModules.titles().joinToString(", ")
      val quiet = PendingIntent.getService(
        context,
        1,
        Intent(context, ModuleBackgroundService::class.java).setAction(ACTION_QUIET),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
      )
      return NotificationCompat.Builder(context, CHANNEL)
        .setSmallIcon(context.applicationInfo.icon)
        .setContentTitle(
          DeviceVoice.source()?.let { tr("Вас зовут с «$it»", "Someone calls you from “$it”") }
            ?: BackgroundModules.viewer()?.let { tr("Вкладку смотрят с «$it»", "“$it” is looking at a tab") }
            ?: tr("Модули работают в фоне", "Modules are working in the background"),
        )
        .setContentText(titles)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setContentIntent(open)
        .apply { if (DeviceVoice.source() != null) addAction(0, tr("Тихо", "Quiet"), quiet) }
        .addAction(0, tr("Остановить", "Stop"), stop)
        .build()
    }
  }
}
