package dev.netsanctum.desktop

import android.net.Uri
import android.webkit.URLUtil
import android.webkit.WebSettings
import androidx.webkit.UserAgentMetadata
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID
import java.util.concurrent.Executors

/**
 * Files the sites of the web window give. WebView only says that there is one,
 * so it is fetched here with the cookies of the site. `<id>.part` in the
 * module's directory is the contents, `<id>.json` says it is whole; the core
 * takes it from there (`modules/installed/saved.rs`).
 */
internal class WebDownloads {
  private class Item(val id: String, val name: String, val site: String) {
    @Volatile var received = 0L
    @Volatile var total = 0L
    @Volatile var error: String? = null
    @Volatile var stopped = false
    var redirects = 0
  }

  /** Null while the module may not save files. */
  @Volatile var directory: File? = null

  private val items = ArrayList<Item>()

  fun start(
    address: String,
    agent: String,
    disposition: String?,
    type: String?,
    cookies: String?,
    page: String,
  ) {
    val uri = Uri.parse(address)
    val id = UUID.randomUUID().toString().replace("-", "")
    val item = Item(id, URLUtil.guessFileName(address, disposition, type), uri.host.orEmpty())
    val target = directory
    synchronized(items) {
      val arriving = items.count { it.error == null }
      while (items.size >= 2 * MAX_ARRIVING) {
        items.remove(items.find { it.error != null } ?: return)
      }
      items.add(item)
      item.error = when {
        target == null -> tr(
          "Чтобы сохранять файлы, включите «Добавлять пакеты NSP»",
          "To save files, switch on “Add NSP packages”",
        )
        arriving >= MAX_ARRIVING -> tr("Слишком много загрузок сразу", "Too many downloads at once")
        uri.scheme != "https" && uri.scheme != "http" ->
          tr("Такую ссылку здесь не сохранить", "A link of this kind cannot be saved here")
        else -> null
      }
    }
    if (item.error != null || target == null) return
    executor.execute {
      val part = File(target, "$id.part")
      try {
        fetch(address, agent, cookies, page, item, part)
        if (item.stopped) throw IOException("stopped")
        // Written aside and renamed: the core must not see half of it.
        val about = File(target, "$id.about")
        about.writeText(
          JSObject().apply {
            put("name", item.name)
            put("site", item.site)
            put("at", System.currentTimeMillis() / 1000)
          }.toString(),
        )
        if (!about.renameTo(File(target, "$id.json"))) throw IOException("rename")
        synchronized(items) { items.remove(item) }
      } catch (error: Exception) {
        part.delete()
        item.error = tr("Не удалось скачать: ", "Download failed: ") + error.message
      }
    }
  }

  private fun fetch(
    address: String,
    agent: String,
    cookies: String?,
    page: String,
    item: Item,
    part: File,
  ) {
    val connection = URL(address).openConnection() as HttpURLConnection
    try {
      connection.connectTimeout = 30_000
      connection.readTimeout = 60_000
      connection.setRequestProperty("User-Agent", agent)
      connection.setRequestProperty("Accept-Encoding", "identity")
      // Followed redirects would carry the cookies to another site.
      connection.instanceFollowRedirects = cookies.isNullOrEmpty()
      if (!cookies.isNullOrEmpty()) connection.setRequestProperty("Cookie", cookies)
      origin(page)?.let { connection.setRequestProperty("Referer", it) }
      val status = connection.responseCode
      if (status in 300..399 && !cookies.isNullOrEmpty()) {
        val next = URL(URL(address), connection.getHeaderField("Location") ?: throw IOException("HTTP $status"))
        if (next.protocol != "https" && next.protocol != "http") throw IOException("HTTP $status")
        val same = next.protocol == URL(address).protocol && next.authority == URL(address).authority
        if (++item.redirects > 10) throw IOException("HTTP $status")
        fetch(next.toString(), agent, if (same) cookies else null, page, item, part)
        return
      }
      if (status != HttpURLConnection.HTTP_OK) throw IOException("HTTP $status")
      item.total = maxOf(0L, connection.contentLengthLong)
      connection.inputStream.use { input ->
        part.outputStream().use { output ->
          val buffer = ByteArray(256 * 1024)
          while (!item.stopped) {
            val read = input.read(buffer)
            if (read < 0) break
            output.write(buffer, 0, read)
            item.received += read
          }
          output.fd.sync()
        }
      }
      if (!item.stopped && item.total > 0 && item.received != item.total) throw IOException("incomplete")
    } finally {
      connection.disconnect()
    }
  }

  private fun origin(page: String): String? {
    val uri = Uri.parse(page)
    return if (uri.scheme == "https" || uri.scheme == "http") "${uri.scheme}://${uri.encodedAuthority}/" else null
  }

  fun dismiss(id: String) = synchronized(items) {
    items.find { it.id == id }?.let {
      it.stopped = true
      items.remove(it)
    }
    Unit
  }

  fun state(): JSArray = synchronized(items) {
    JSArray().apply {
      for (item in items) {
        put(
          JSObject().apply {
            put("id", item.id)
            put("name", item.name)
            put("site", item.site)
            put("received", item.received)
            put("total", item.total)
            item.error?.let { put("error", it) }
          },
        )
      }
    }
  }

  private companion object {
    const val MAX_ARRIVING = 20
    val executor = Executors.newFixedThreadPool(4)
  }
}

/**
 * WebView names itself an app's part ("; wv", "Version/4.0", the exact device),
 * and many sites answer that with "open in a browser". The engine is Chrome's of
 * the same version, so it says what that Chrome would.
 */
internal object BrowserAgent {
  fun apply(settings: WebSettings) {
    val version = Regex("Chrome/(\\d+)").find(settings.userAgentString)?.groupValues?.get(1) ?: return
    val mobile = settings.userAgentString.contains(" Mobile ")
    settings.userAgentString = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 " +
      "(KHTML, like Gecko) Chrome/$version.0.0.0 ${if (mobile) "Mobile " else ""}Safari/537.36"
    // The same in the headers that newer sites read instead.
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.USER_AGENT_METADATA)) return
    val own = WebSettingsCompat.getUserAgentMetadata(settings)
    val brands = own.brandVersionList.map { brand ->
      if (brand.brand != "Android WebView") brand
      else UserAgentMetadata.BrandVersion.Builder()
        .setBrand("Google Chrome")
        .setMajorVersion(brand.majorVersion)
        .setFullVersion(brand.fullVersion)
        .build()
    }
    WebSettingsCompat.setUserAgentMetadata(
      settings,
      UserAgentMetadata.Builder(own).setBrandVersionList(brands).build(),
    )
  }
}
