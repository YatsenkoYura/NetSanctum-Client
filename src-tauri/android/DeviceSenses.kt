package dev.netsanctum.desktop

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.YuvImage
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.Image
import android.media.ImageReader
import android.media.MediaRecorder
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Base64
import android.util.Size
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import app.tauri.plugin.JSObject
import java.io.ByteArrayOutputStream

/**
 * The microphone and the camera for the person's own devices, to find a phone
 * left somewhere. Who may ask is decided in the core, `devices/link.rs`.
 *
 * Android gives the two to an app out of sight only through a service that was
 * started while the app was on the screen. So [DeviceSensesService] starts as
 * soon as some device is allowed one of them and keeps them ready. Capturing
 * starts with a question and goes on until the question says to stop, no more of
 * them come for [Askers.QUIET_MS], the right is taken away, or the service ends.
 * Meanwhile the service notification names who asks.
 *
 * Everything but the capturing itself runs on the main thread.
 */
internal object DeviceSenses {
  const val PERMISSION_REQUEST = 4307

  private val main = Handler(Looper.getMainLooper())
  private var wantsMicrophone = false
  private var wantsCamera = false
  private var stoppedByPerson = false
  /** The activity in front; only then may the service start. */
  private var front: Activity? = null
  /** The person pressed the button for it, so a refusal leads to the settings. */
  private var askedByPerson = false

  private val hearing = Askers { restMicrophone() }
  private val watching = Askers { restCamera() }

  /** Who hears and who sees now, for the notification. */
  fun hearing(): String? = hearing.names()
  fun watching(): String? = watching.names()

  /**
   * Who asks for one of the two. Each is forgotten when no question came from
   * it for a while: a lost connection cannot say to stop. Without any, `rest`.
   */
  private class Askers(private val rest: () -> Unit) {
    private val last = LinkedHashMap<String, Long>()
    private val check = Runnable { forget() }

    fun names(): String? = if (last.isEmpty()) null else last.keys.joinToString(", ")

    fun asked(viewer: String) {
      val first = last.isEmpty()
      val new = last.put(viewer, SystemClock.elapsedRealtime()) == null
      if (first) main.postDelayed(check, CHECK_MS)
      if (new) service?.show()
    }

    fun left(viewer: String) {
      if (last.remove(viewer) == null) return
      if (last.isEmpty()) {
        main.removeCallbacks(check)
        rest()
      }
      service?.show()
    }

    fun clear() {
      main.removeCallbacks(check)
      if (last.isEmpty()) return
      last.clear()
      service?.show()
    }

    private fun forget() {
      val now = SystemClock.elapsedRealtime()
      val gone = last.filterValues { now - it >= QUIET_MS }.keys.toList()
      gone.forEach { last.remove(it) }
      if (last.isEmpty()) {
        rest()
        service?.show()
        return
      }
      if (gone.isNotEmpty()) service?.show()
      main.postDelayed(check, CHECK_MS)
    }

    companion object {
      const val QUIET_MS = 10_000L
      private const val CHECK_MS = 1_000L
    }
  }

  /** What the running service holds. */
  private var service: DeviceSensesService? = null
  var hasMicrophone = false
    private set
  var hasCamera = false
    private set

  private fun granted(context: Context, permission: String) =
    ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED

  fun microphoneAllowed(context: Context) =
    wantsMicrophone && !stoppedByPerson && granted(context, Manifest.permission.RECORD_AUDIO)

  fun cameraAllowed(context: Context) =
    wantsCamera && !stoppedByPerson && granted(context, Manifest.permission.CAMERA)

  /** Some device is allowed this now, or none is. */
  fun want(activity: Activity, microphone: Boolean, camera: Boolean) {
    main.post {
      val more = (microphone && !wantsMicrophone) || (camera && !wantsCamera)
      wantsMicrophone = microphone
      wantsCamera = camera
      if (more) {
        stoppedByPerson = false
        if (front === activity) ask(activity)
      }
      refresh(activity)
    }
  }

  private fun missing(context: Context): Array<String> {
    val wanted = ArrayList<String>()
    if (wantsMicrophone) wanted += Manifest.permission.RECORD_AUDIO
    if (wantsCamera) wanted += Manifest.permission.CAMERA
    return wanted.filterNot { granted(context, it) }.toTypedArray()
  }

  private fun ask(activity: Activity) {
    val missing = missing(activity)
    if (missing.isNotEmpty()) ActivityCompat.requestPermissions(activity, missing, PERMISSION_REQUEST)
  }

  /** The button of the client for when something is not ready. */
  fun enable(activity: Activity) {
    stoppedByPerson = false
    if (missing(activity).isNotEmpty()) {
      askedByPerson = true
      ask(activity)
    }
    refresh(activity)
  }

  fun permissionResult(activity: Activity) {
    // Refused for good, Android asks no more: the settings are what is left.
    if (askedByPerson && missing(activity).isNotEmpty()) openSettings(activity)
    askedByPerson = false
    refresh(activity)
  }

  private fun openSettings(activity: Activity) = activity.startActivity(
    Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null)),
  )

  fun resumed(activity: Activity) {
    front = activity
    refresh(activity)
  }

  fun paused(activity: Activity) {
    if (front === activity) front = null
  }

  fun needsPerson(context: Context): Boolean =
    (wantsMicrophone && !hasMicrophone) || (wantsCamera && !hasCamera)

  private fun refresh(context: Context) {
    val app = context.applicationContext
    val microphone = microphoneAllowed(app)
    val camera = cameraAllowed(app)
    val intent = Intent(app, DeviceSensesService::class.java)
    if (!microphone && !camera) {
      app.stopService(intent)
      return
    }
    if (service != null && microphone == hasMicrophone && camera == hasCamera) return
    if (front == null) return
    try {
      app.startService(intent)
    } catch (error: IllegalStateException) {
      // Left the screen a moment ago: at the next return.
      android.util.Log.w("Netsanctum", "device senses: ${error.message}")
    }
  }

  fun held(by: DeviceSensesService, microphone: Boolean, camera: Boolean) {
    service = by
    hasMicrophone = microphone
    hasCamera = camera
    if (!microphone) restMicrophone()
    if (!camera) restCamera()
  }

  fun released(by: DeviceSensesService) {
    if (service !== by) return
    service = null
    hasMicrophone = false
    hasCamera = false
    restMicrophone()
    restCamera()
  }

  /** The button of the notification: until the client starts again, or its own button. */
  fun stopByPerson(context: Context) {
    stoppedByPerson = true
    refresh(context)
  }

  fun state(context: Context): JSObject = JSObject().apply {
    put("microphone", hasMicrophone)
    put("camera", hasCamera)
    put("speaker", true)
  }

  private fun check(held: Boolean) {
    if (!held) {
      throw IllegalStateException("Микрофон и камера там не наготове: откройте на том устройстве клиент")
    }
  }

  fun listen(context: Context, viewer: String, after: Long?, stop: Boolean): JSObject {
    if (stop) {
      hearing.left(viewer)
      return JSObject()
    }
    try {
      check(hasMicrophone)
      Microphone.start()
      hearing.asked(viewer)
    } catch (error: Exception) {
      restMicrophone()
      throw error
    }
    return Microphone.since(after)
  }

  private fun restMicrophone() {
    hearing.clear()
    Microphone.stop()
  }

  fun look(context: Context, viewer: String, front: Boolean, after: Long, stop: Boolean): JSObject {
    if (stop) {
      watching.left(viewer)
      return JSObject()
    }
    try {
      check(hasCamera)
      Eye.start(context.applicationContext, front)
      watching.asked(viewer)
      return Eye.since(after)
    } catch (error: Exception) {
      restCamera()
      throw error
    }
  }

  private fun restCamera() {
    watching.clear()
    Eye.stop()
  }
}

/** The last seconds of sound, 16-bit mono. */
private object Microphone {
  private const val RATE = 16_000
  private const val KEPT = RATE * 2 * 4

  private val kept = ByteArray(KEPT)
  /** Bytes ever recorded: a place in the sound, the same for all who listen. */
  private var total = 0L
  private var record: AudioRecord? = null

  // Checked by the caller, and a refusal is told to whoever asks.
  @SuppressLint("MissingPermission")
  fun start() {
    if (record != null) return
    val least = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
    val started = AudioRecord(
      MediaRecorder.AudioSource.MIC,
      RATE,
      AudioFormat.CHANNEL_IN_MONO,
      AudioFormat.ENCODING_PCM_16BIT,
      maxOf(least, RATE),
    )
    try {
      check(started.state == AudioRecord.STATE_INITIALIZED)
      started.startRecording()
      check(started.recordingState == AudioRecord.RECORDSTATE_RECORDING)
    } catch (_: IllegalStateException) {
      started.release()
      throw IllegalStateException("Микрофон на том устройстве занят")
    }
    record = started
    Thread({ run(started) }, "netsanctum-listen").start()
  }

  private fun run(source: AudioRecord) {
    val piece = ByteArray(RATE / 5)
    while (record === source) {
      val read = source.read(piece, 0, piece.size)
      if (read <= 0) break
      synchronized(kept) {
        // A read that came back after `stop` must not put sound back into the
        // buffer that `stop` has just cleared.
        if (record === source) {
          for (index in 0 until read) kept[((total + index) % KEPT).toInt()] = piece[index]
          total += read
        }
      }
    }
    // Here, not in `stop`: it must not go while it is being read.
    source.release()
    Handler(Looper.getMainLooper()).post { if (record === source) record = null }
  }

  fun stop() {
    val source = record ?: return
    record = null
    try {
      source.stop()
    } catch (_: IllegalStateException) {
      // It has ended by itself.
    }
    synchronized(kept) { kept.fill(0) }
  }

  /** The first question gets no sound, only the place to go on from. */
  fun since(after: Long?): JSObject = synchronized(kept) {
    val from = if (after == null || after > total || after < 0) total else maxOf(after, total - KEPT)
    // Whole samples.
    val start = from + from % 2
    val length = (total - start).coerceAtLeast(0).toInt()
    val sound = ByteArray(length) { kept[((start + it) % KEPT).toInt()] }
    JSObject().apply {
      put("rate", RATE)
      put("next", total)
      put("sound", Base64.encodeToString(sound, Base64.NO_WRAP))
    }
  }
}

/** The last picture of the camera. Kept in memory alone. */
private object Eye {
  private const val EVERY_MS = 250L
  private const val QUALITY = 70
  private const val BUSY = "Камера на том устройстве занята"
  private const val MAX_PIXELS = 1280 * 960

  private class Shot(val number: Long, val jpeg: ByteArray)

  private class Open(val front: Boolean, val turn: Int, val reader: ImageReader, val thread: HandlerThread) {
    @Volatile var closed = false
    @Volatile var camera: CameraDevice? = null
    @Volatile var shot: Shot? = null
    @Volatile var error: String? = null
    var last = 0L

    /** On its own thread, after whatever runs there now. */
    fun close() {
      closed = true
      Handler(thread.looper).post {
        // One that is still opening is closed when it has opened.
        if (camera == null && error == null) return@post
        camera?.close()
        finish()
      }
    }

    fun finish() {
      reader.close()
      thread.quitSafely()
    }
  }

  private var open: Open? = null
  @Volatile private var number = 0L

  @SuppressLint("MissingPermission")
  fun start(context: Context, front: Boolean) {
    if (open?.front == front) return
    stop()
    val manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    val wanted = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
    val all = manager.cameraIdList.map { it to manager.getCameraCharacteristics(it) }
    val (id, about) = all.firstOrNull { it.second.get(CameraCharacteristics.LENS_FACING) == wanted }
      ?: all.firstOrNull()
      ?: throw IllegalStateException("Там нет камеры")
    val sizes = about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
      ?.getOutputSizes(ImageFormat.YUV_420_888).orEmpty()
    val size = sizes.filter { it.width * it.height <= MAX_PIXELS }.maxByOrNull { it.width * it.height }
      ?: Size(640, 480)
    val thread = HandlerThread("netsanctum-look").apply { start() }
    val handler = Handler(thread.looper)
    val reader = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
    val started = Open(front, about.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0, reader, thread)
    reader.setOnImageAvailableListener({ take(started) }, handler)
    open = started
    val watcher = object : CameraDevice.StateCallback() {
      override fun onOpened(camera: CameraDevice) {
        started.camera = camera
        if (started.closed) {
          camera.close()
          started.finish()
        } else {
          begin(started, camera, handler)
        }
      }

      override fun onDisconnected(camera: CameraDevice) = lost(started, camera)
      override fun onError(camera: CameraDevice, error: Int) = lost(started, camera)
    }
    try {
      manager.openCamera(id, watcher, handler)
    } catch (_: Exception) {
      started.error = BUSY
    }
  }

  private fun lost(open: Open, camera: CameraDevice) {
    camera.close()
    open.error = BUSY
    if (open.closed) open.finish()
  }

  private fun begin(open: Open, camera: CameraDevice, handler: Handler) {
    try {
      val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
        addTarget(open.reader.surface)
        set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
      }.build()
      @Suppress("DEPRECATION")
      camera.createCaptureSession(listOf(open.reader.surface), object : CameraCaptureSession.StateCallback() {
        override fun onConfigured(session: CameraCaptureSession) {
          if (open.closed) return
          try {
            session.setRepeatingRequest(request, null, handler)
          } catch (_: Exception) {
            lost(open, camera)
          }
        }

        override fun onConfigureFailed(session: CameraCaptureSession) = lost(open, camera)
      }, handler)
    } catch (_: Exception) {
      lost(open, camera)
    }
  }

  private fun take(open: Open) {
    if (open.closed) return
    val image = open.reader.acquireLatestImage() ?: return
    image.use {
      val now = SystemClock.elapsedRealtime()
      if (now - open.last < EVERY_MS) return
      open.last = now
      val jpeg = ByteArrayOutputStream()
      YuvImage(nv21(it), ImageFormat.NV21, it.width, it.height, null)
        .compressToJpeg(Rect(0, 0, it.width, it.height), QUALITY, jpeg)
      open.shot = Shot(++number, jpeg.toByteArray())
    }
  }

  /** The planes of a camera come with gaps that differ between devices. */
  private fun nv21(image: Image): ByteArray {
    val (width, height) = image.width to image.height
    val out = ByteArray(width * height * 3 / 2)
    val row = ByteArray(image.planes.maxOf { it.rowStride })
    fun copy(plane: Image.Plane, columns: Int, rows: Int, offset: Int, step: Int) {
      val buffer = plane.buffer
      for (y in 0 until rows) {
        buffer.position(y * plane.rowStride)
        // The last row may end without its gap.
        val length = minOf(buffer.remaining(), (columns - 1) * plane.pixelStride + 1)
        buffer.get(row, 0, length)
        var to = offset + y * columns * step
        for (x in 0 until columns) {
          out[to] = row[x * plane.pixelStride]
          to += step
        }
      }
    }
    copy(image.planes[0], width, height, 0, 1)
    copy(image.planes[2], width / 2, height / 2, width * height, 2)
    copy(image.planes[1], width / 2, height / 2, width * height + 1, 2)
    return out
  }

  fun stop() {
    open?.let {
      it.shot = null
      it.close()
    }
    open = null
  }

  fun since(after: Long): JSObject {
    val open = open ?: return JSObject()
    open.error?.let { throw IllegalStateException(it) }
    val shot = open.shot
    return JSObject().apply {
      put("next", shot?.number ?: after)
      if (shot != null && shot.number != after) {
        put("turn", open.turn)
        put("picture", Base64.encodeToString(shot.jpeg, Base64.NO_WRAP))
      }
    }
  }
}

/** Holds the microphone and the camera ready, see [DeviceSenses]. */
class DeviceSensesService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == ACTION_STOP) {
      DeviceSenses.stopByPerson(this)
      return START_NOT_STICKY
    }
    val microphone = DeviceSenses.microphoneAllowed(this)
    val camera = DeviceSenses.cameraAllowed(this)
    if (!microphone && !camera) {
      stopSelf()
      return START_NOT_STICKY
    }
    try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        var types = 0
        if (microphone) types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        if (camera) types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
        startForeground(NOTIFICATION_ID, notification(), types)
      } else {
        startForeground(NOTIFICATION_ID, notification())
      }
      DeviceSenses.held(this, microphone, camera)
    } catch (error: RuntimeException) {
      // No longer on the screen: at the next return.
      android.util.Log.w("Netsanctum", "device senses: ${error.message}")
      stopSelf()
    }
    return START_NOT_STICKY
  }

  override fun onDestroy() {
    DeviceSenses.released(this)
    super.onDestroy()
  }

  /** Again, when who hears or sees has changed. */
  internal fun show() =
    getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification())

  private fun notification(): Notification {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      getSystemService(NotificationManager::class.java).createNotificationChannel(
        NotificationChannel(
          CHANNEL,
          tr("Микрофон и камера для своих устройств", "Microphone and camera for your devices"),
          NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
          setShowBadge(false)
          setSound(null, null)
        },
      )
    }
    val stop = PendingIntent.getService(
      this,
      0,
      Intent(this, DeviceSensesService::class.java).setAction(ACTION_STOP),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
      PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE)
    }
    val now = listOfNotNull(
      DeviceSenses.hearing()?.let { tr("Микрофон слушают с «$it»", "“$it” is listening to the microphone") },
      DeviceSenses.watching()?.let { tr("Через камеру смотрят с «$it»", "“$it” is looking through the camera") },
    ).joinToString(". ").ifEmpty { null }
    return NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(applicationInfo.icon)
      .setContentTitle(now ?: tr("Микрофон и камера наготове", "Microphone and camera are ready"))
      .setContentText(
        tr("Включить их могут только устройства, которым вы разрешили", "Only the devices you allowed can switch them on"),
      )
      .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
      .setOngoing(true)
      .setSilent(true)
      .setContentIntent(open)
      .addAction(0, tr("Остановить", "Stop"), stop)
      .build()
  }

  companion object {
    internal const val CHANNEL = "netsanctum_senses"
    private const val NOTIFICATION_ID = 4308
    private const val ACTION_STOP = "dev.netsanctum.desktop.STOP_DEVICE_SENSES"
  }
}
