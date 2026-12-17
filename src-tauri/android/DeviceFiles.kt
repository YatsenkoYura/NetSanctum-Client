package dev.netsanctum.desktop

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.File
import java.io.IOException
import java.util.UUID

/**
 * Files that cross the app's sandbox on Android.
 *
 * Nothing here needs a storage permission: files come in through the system
 * picker (Storage Access Framework) or an "open with" intent, both of which
 * grant access to that one document, and exports go to the shared Downloads
 * collection through MediaStore, which an app may write to without asking on
 * Android 10+. Older Android falls back to the system "save as" picker.
 *
 * The Rust side only ever sees plain paths inside the app's own storage: an
 * incoming document is copied into the cache first, and an export is written
 * to app storage first and then published from there.
 */
internal object DeviceFiles {
  /** The folder exports land in, under the shared Downloads. */
  const val EXPORT_FOLDER = "NetSanctum"
  private const val INCOMING_DIR = "nsp-incoming"
  private const val MAX_NAME_LENGTH = 120

  /** The document an "open with" / "share to" intent hands the app, if any. */
  fun documentFromIntent(intent: Intent?): Uri? {
    if (intent == null) return null
    val uri = when (intent.action) {
      Intent.ACTION_VIEW -> intent.data
      Intent.ACTION_SEND -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
      } else {
        @Suppress("DEPRECATION")
        intent.getParcelableExtra(Intent.EXTRA_STREAM)
      }
      else -> null
    } ?: return null
    // content:// is what every file manager and messenger hands out; file://
    // would bypass the grant model and is refused on modern Android anyway.
    return uri.takeIf { it.scheme == "content" }
  }

  fun displayName(context: Context, uri: Uri): String? = try {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
      ?.use { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0) else null
      }
  } catch (_: Exception) {
    null
  } ?: uri.lastPathSegment?.substringAfterLast('/')

  /**
   * A file name that is safe to create on any file system and still ends in
   * `.nsp`. Path separators, control characters and reserved characters go.
   */
  fun safeNspName(raw: String?, fallback: String = "package"): String {
    var base = (raw ?: "")
      .replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]+"), " ")
      .trim()
      .trimStart('.')
    if (base.lowercase().endsWith(".nsp")) base = base.dropLast(4).trim()
    if (base.isEmpty()) base = fallback
    return base.take(MAX_NAME_LENGTH) + ".nsp"
  }

  /**
   * Copy a picked or shared document into the app cache, keeping its name so
   * the library can show it. Each copy gets its own directory, so two files
   * with the same name never collide.
   */
  @Throws(IOException::class)
  fun copyIntoCache(context: Context, uri: Uri): File {
    val name = safeNspName(displayName(context, uri))
    val directory = File(File(context.cacheDir, INCOMING_DIR), UUID.randomUUID().toString())
    if (!directory.mkdirs() && !directory.isDirectory) {
      throw IOException("cannot create ${directory.path}")
    }
    val target = File(directory, name)
    try {
      val input = context.contentResolver.openInputStream(uri)
        ?: throw IOException("the document cannot be read")
      input.use { source ->
        target.outputStream().use { sink -> source.copyTo(sink, 256 * 1024) }
      }
    } catch (error: Exception) {
      directory.deleteRecursively()
      throw if (error is IOException) error else IOException(error.message, error)
    }
    return target
  }

  /** Only files the app itself owns may be published out of it. */
  fun isAppOwned(context: Context, file: File): Boolean {
    val canonical = try {
      file.canonicalFile
    } catch (_: IOException) {
      return false
    }
    val roots = listOfNotNull(
      context.applicationInfo.dataDir?.let(::File),
      context.cacheDir,
      context.filesDir,
    ).mapNotNull { root -> try { root.canonicalFile } catch (_: IOException) { null } }
    return canonical.isFile && roots.any { root ->
      canonical.path.startsWith(root.path + File.separator)
    }
  }

  val canPublishToDownloads: Boolean
    get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

  /**
   * Publish [source] as Download/NetSanctum/[fileName] (Android 10+). Returns
   * the path the user will see in a file manager; MediaStore adds " (1)" and
   * so on when the name is already taken.
   */
  @Throws(IOException::class)
  fun publishToDownloads(
    context: Context,
    source: File,
    fileName: String,
    folders: List<String> = emptyList(),
    mimeType: String = "application/octet-stream",
  ): String {
    check(canPublishToDownloads)
    val resolver = context.contentResolver
    val relativePath = (listOf(Environment.DIRECTORY_DOWNLOADS, EXPORT_FOLDER) + folders)
      .joinToString("/", postfix = "/")
    val values = ContentValues().apply {
      put(MediaStore.MediaColumns.DISPLAY_NAME, fileName)
      // octet-stream keeps the .nsp extension: a specific MIME type would make
      // MediaStore swap it for the type's own.
      put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
      put(MediaStore.MediaColumns.RELATIVE_PATH, relativePath)
      put(MediaStore.MediaColumns.IS_PENDING, 1)
    }
    val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    val item = resolver.insert(collection, values)
      ?: throw IOException("Downloads refused the new file")
    try {
      val output = resolver.openOutputStream(item, "w")
        ?: throw IOException("cannot write to Downloads")
      output.use { sink -> source.inputStream().use { it.copyTo(sink, 256 * 1024) } }
      resolver.update(
        item,
        ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) },
        null,
        null,
      )
    } catch (error: Exception) {
      resolver.delete(item, null, null)
      throw if (error is IOException) error else IOException(error.message, error)
    }
    val finalName = displayName(context, item) ?: fileName
    return "$relativePath$finalName"
  }

  /** One path component of a received file, safe on any file system. */
  private fun safeComponent(raw: String): String {
    val cleaned = raw.replace(Regex("[\\/:*?\"<>|\\p{Cntrl}]+"), "_").trim().trimStart('.')
    return cleaned.ifEmpty { "file" }.take(MAX_NAME_LENGTH)
  }

  /**
   * Publish a file received over the LAN as Download/NetSanctum/[relativePath],
   * keeping its folders. Android 9 and older have no shared Downloads to
   * write to without a permission, so it goes to the app's own Download
   * folder, which file managers show under Android/data.
   */
  @Throws(IOException::class)
  fun publishReceived(context: Context, source: File, relativePath: String): String {
    val parts = relativePath.split('/').filter { it.isNotEmpty() }.map(::safeComponent)
    if (parts.isEmpty()) throw IOException("empty file name")
    val name = parts.last()
    val folders = parts.dropLast(1)
    if (canPublishToDownloads) {
      val extension = name.substringAfterLast('.', "").lowercase()
      val mimeType = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
        ?: "application/octet-stream"
      return publishToDownloads(context, source, name, folders, mimeType)
    }
    val root = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
      ?: throw IOException("no external storage")
    val folder = File(File(root, EXPORT_FOLDER), folders.joinToString(File.separator))
    if (!folder.mkdirs() && !folder.isDirectory) throw IOException("cannot create ${folder.path}")
    var target = File(folder, name)
    var n = 2
    while (target.exists()) {
      val dot = name.lastIndexOf('.')
      target = if (dot > 0) File(folder, "${name.substring(0, dot)} ($n)${name.substring(dot)}") else File(folder, "$name ($n)")
      n++
    }
    source.copyTo(target)
    return target.absolutePath
  }

  /** Copy a picked document into the cache under its own name, whatever it is. */
  @Throws(IOException::class)
  fun copyAnyIntoCache(context: Context, uri: Uri): File {
    val name = safeComponent(displayName(context, uri) ?: "file")
    val directory = File(File(context.cacheDir, INCOMING_DIR), UUID.randomUUID().toString())
    if (!directory.mkdirs() && !directory.isDirectory) {
      throw IOException("cannot create ${directory.path}")
    }
    val target = File(directory, name)
    try {
      val input = context.contentResolver.openInputStream(uri)
        ?: throw IOException("the document cannot be read")
      input.use { source -> target.outputStream().use { sink -> source.copyTo(sink, 256 * 1024) } }
    } catch (error: Exception) {
      directory.deleteRecursively()
      throw if (error is IOException) error else IOException(error.message, error)
    }
    return target
  }

  /** Write [source] into a document the user picked with "save as". */
  @Throws(IOException::class)
  fun copyToDocument(context: Context, source: File, target: Uri) {
    val output = context.contentResolver.openOutputStream(target, "wt")
      ?: throw IOException("cannot write to the chosen file")
    output.use { sink -> source.inputStream().use { it.copyTo(sink, 256 * 1024) } }
  }
}
