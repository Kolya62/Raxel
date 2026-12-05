// SPDX-License-Identifier: GPL-3.0-or-later

package app.raxel

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.Settings
import android.view.WindowManager
import android.webkit.MimeTypeMap
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.google.androidgamesdk.GameActivity
import java.io.File

/**
 * Hosts the Rust/egui UI. All public methods below are platform services
 * that the Rust side calls through JNI on the activity instance.
 */
class MainActivity : GameActivity() {

    companion object {
        /** An activity instance already ran in this process (see onCreate). */
        @Volatile private var hosted = false
    }

    @Volatile private var insets = IntArray(4) // top, bottom, left, right (px)

    /** Implemented in Rust: queues a Back press and wakes the UI. */
    private external fun nativeOnBack()

    /** Implemented in Rust: asks the UI for a new frame. */
    private external fun nativeRepaint()

    /** Implemented in Rust: an OAuth redirect URL arrived. */
    private external fun nativeOAuthRedirect(url: String)

    /** Implemented in Rust: another app asked to play a video (URL or content URI). */
    private external fun nativeExternalVideo(uri: String, title: String)

    /** HTTP headers / start position / MIME type of videos opened by other apps, by URI. */
    private val externalHeaders = HashMap<String, Map<String, String>>()
    private val externalStart = HashMap<String, Long>()
    private val externalMime = HashMap<String, String>()

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleViewIntent(intent)
    }

    private fun handleViewIntent(intent: Intent?) {
        val data = intent?.data ?: return
        if (intent.action != Intent.ACTION_VIEW) return
        if (data.scheme == "app.raxel" || data.scheme?.startsWith("com.googleusercontent.apps.") == true) {
            nativeOAuthRedirect(data.toString())
            return
        }
        if (isVideoIntent(intent, data)) {
            val uri = data.toString()
            // MX Player / VLC style extras used by anixart and other apps.
            val title = intent.getStringExtra("title")
                ?: intent.getStringExtra(Intent.EXTRA_TITLE)
                ?: intent.getStringExtra("android.intent.extra.TITLE")
                ?: ""
            val headers = HashMap<String, String>()
            intent.getStringArrayExtra("headers")?.let { arr ->
                for (i in 0 until arr.size - 1 step 2) headers[arr[i]] = arr[i + 1]
            }
            @Suppress("DEPRECATION")
            (intent.getBundleExtra(android.provider.Browser.EXTRA_HEADERS))?.let { b ->
                for (k in b.keySet()) b.getString(k)?.let { headers[k] = it }
            }
            externalHeaders[uri] = headers
            val pos = intent.getIntExtra("position", -1).toLong().takeIf { it > 0 }
                ?: intent.getLongExtra("position", -1L).takeIf { it > 0 }
                ?: intent.getLongExtra("from_start", -1L).takeIf { it > 0 }
            if (pos != null) externalStart[uri] = pos else externalStart.remove(uri)
            intent.type?.let { externalMime[uri] = it }
            // Consume the intent so a configuration change does not replay it.
            setIntent(Intent(Intent.ACTION_MAIN))
            nativeExternalVideo(uri, title)
        }
    }

    private fun isVideoIntent(intent: Intent, data: Uri): Boolean {
        val type = intent.type ?: contentResolver.getType(data) ?: ""
        if (type.startsWith("video/")) return true
        if (type == "application/x-mpegurl" || type == "application/vnd.apple.mpegurl" ||
            type == "application/x-mpegURL" || type == "application/dash+xml") return true
        val path = (data.lastPathSegment ?: "").lowercase()
        return listOf(".mp4", ".mkv", ".webm", ".m3u8", ".mpd", ".avi", ".mov", ".ts", ".3gp", ".flv")
            .any { path.endsWith(it) }
    }

    /** Opens a web page (OAuth login) in the browser. */
    fun openUrl(url: String) = runOnUiThread {
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: ActivityNotFoundException) {
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // GameActivity.onCreate() waits for the previous android_main thread to exit,
        // but winit never leaves its loop, so a second activity in this process would
        // deadlock the main thread (ANR). Re-launch in a fresh process instead; this
        // must happen before super.onCreate().
        if (hosted) {
            startActivity(Intent(intent).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            android.os.Process.killProcess(android.os.Process.myPid())
            return
        }
        hosted = true
        super.onCreate(savedInstanceState)
        handleViewIntent(intent)
        requestHighestRefreshRate()
        // Back (key or predictive gesture) is handled by the Rust UI.
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() = nativeOnBack()
        })
        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { v, wi ->
            val bars = wi.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            val ime = wi.getInsets(WindowInsetsCompat.Type.ime())
            insets = intArrayOf(bars.top, maxOf(bars.bottom, ime.bottom), bars.left, bars.right)
            ViewCompat.onApplyWindowInsets(v, wi)
        }
    }

    override fun onDestroy() {
        // The native glue waits for android_main, which winit never ends on destroy:
        // super.onDestroy() would block the main thread (ANR). Start over instead.
        if (!isChangingConfigurations) android.os.Process.killProcess(android.os.Process.myPid())
        super.onDestroy()
    }

    override fun onResume() {
        super.onResume()
        requestHighestRefreshRate()
    }

    /**
     * Asks for the display mode with the highest refresh rate at the current
     * resolution (60/90/120/144 Hz panels). Without this, many ROMs keep
     * third-party apps at 60 Hz.
     */
    private fun requestHighestRefreshRate() {
        @Suppress("DEPRECATION")
        val display = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display else windowManager.defaultDisplay
        display ?: return
        val cur = display.mode
        val best = display.supportedModes
            .filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }
            .maxByOrNull { it.refreshRate } ?: return
        val lp = window.attributes
        if (lp.preferredDisplayModeId != best.modeId) {
            lp.preferredDisplayModeId = best.modeId
            lp.preferredRefreshRate = best.refreshRate
            window.attributes = lp
        }
    }

    override fun surfaceChanged(holder: android.view.SurfaceHolder, format: Int, width: Int, height: Int) {
        super.surfaceChanged(holder, format, width, height)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // Vote for the panel's maximum rate; the system still lowers it when idle.
            val rate = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: 60f
            try {
                holder.surface.setFrameRate(rate, android.view.Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
            } catch (_: Exception) {
            }
        }
    }

    /** Current display refresh rate in Hz. */
    fun refreshRate(): Float {
        @Suppress("DEPRECATION")
        val display = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display else windowManager.defaultDisplay
        return display?.refreshRate ?: 60f
    }

    // ---- Permissions -------------------------------------------------------

    fun hasAllFilesAccess(): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Environment.isExternalStorageManager()
        } else {
            checkSelfPermission(android.Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
                android.content.pm.PackageManager.PERMISSION_GRANTED
        }

    fun requestAllFilesAccess() = runOnUiThread {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                startActivity(
                    Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:$packageName"))
                )
            } catch (_: ActivityNotFoundException) {
                startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
            }
        } else {
            requestPermissions(
                arrayOf(
                    android.Manifest.permission.READ_EXTERNAL_STORAGE,
                    android.Manifest.permission.WRITE_EXTERNAL_STORAGE,
                ),
                1,
            )
        }
    }

    // ---- Window ------------------------------------------------------------

    /** System bar / cutout / keyboard insets in physical pixels: top, bottom, left, right. */
    fun systemInsets(): IntArray = insets

    fun setKeepScreenOn(on: Boolean) = runOnUiThread {
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    fun setSensorRotation(on: Boolean) = runOnUiThread {
        requestedOrientation = if (on) android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR
        else android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    }

    fun setFullscreen(on: Boolean) = runOnUiThread {
        val c = androidx.core.view.WindowCompat.getInsetsController(window, window.decorView)
        if (on) {
            c.systemBarsBehavior = androidx.core.view.WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            c.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            c.show(WindowInsetsCompat.Type.systemBars())
        }
    }

    fun setLightStatusBar(light: Boolean) = runOnUiThread {
        val c = androidx.core.view.WindowCompat.getInsetsController(window, window.decorView)
        c.isAppearanceLightStatusBars = light
        c.isAppearanceLightNavigationBars = light
    }

    fun language(): String = java.util.Locale.getDefault().toLanguageTag()

    fun toast(text: String) = runOnUiThread { Toast.makeText(this, text, Toast.LENGTH_SHORT).show() }

    // ---- Storage volumes ---------------------------------------------------

    /**
     * One line per mounted volume: `path \t label \t removable(0/1) \t primary(0/1) \t usb(0/1)`.
     */
    fun storageVolumes(): String {
        val sm = getSystemService(StorageManager::class.java)
        val sb = StringBuilder()
        for (v in sm.storageVolumes) {
            if (v.state != Environment.MEDIA_MOUNTED && v.state != Environment.MEDIA_MOUNTED_READ_ONLY) continue
            val dir: File = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                v.directory ?: continue
            } else {
                volumePathLegacy(v) ?: continue
            }
            val desc = v.getDescription(this) ?: dir.name
            val usb = v.isRemovable && (desc.contains("USB", ignoreCase = true) ||
                (v.uuid != null && !desc.contains("SD", ignoreCase = true) && dir.path.contains("usb", ignoreCase = true)))
            sb.append(dir.absolutePath).append('\t')
                .append(desc.replace('\t', ' ')).append('\t')
                .append(if (v.isRemovable) 1 else 0).append('\t')
                .append(if (v.isPrimary) 1 else 0).append('\t')
                .append(if (usb) 1 else 0).append('\n')
        }
        return sb.toString()
    }

    private fun volumePathLegacy(v: android.os.storage.StorageVolume): File? = try {
        val f = v.javaClass.getMethod("getPathFile")
        f.invoke(v) as? File
    } catch (_: Exception) {
        null
    }

    // ---- Intents -----------------------------------------------------------

    fun mimeType(ext: String): String =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext.lowercase()) ?: "application/octet-stream"

    private fun uriFor(path: String): Uri =
        FileProvider.getUriForFile(this, "$packageName.files", File(path))

    /** Opens a file in another app. Returns false when nothing can handle it. */
    fun openFile(path: String, mime: String, chooser: Boolean): Boolean {
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uriFor(path), mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        return try {
            runOnUiThread { startActivity(if (chooser) Intent.createChooser(intent, null) else intent) }
            true
        } catch (_: ActivityNotFoundException) {
            false
        }
    }

    /** Shares files; `paths` is newline-separated. */
    fun shareFiles(paths: String, mime: String) {
        val uris = ArrayList(paths.split('\n').filter { it.isNotEmpty() }.map { uriFor(it) })
        if (uris.isEmpty()) return
        val intent = if (uris.size == 1) {
            Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0])
        } else {
            Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
        }
        intent.type = mime
        intent.clipData = ClipData.newRawUri(null, uris[0]).also { cd ->
            uris.drop(1).forEach { cd.addItem(ClipData.Item(it)) }
        }
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runOnUiThread { startActivity(Intent.createChooser(intent, null)) }
    }

    /** Installs an .apk, or a split package (.xapk / .apks / .apkm), with OBB files if present. */
    fun installApk(path: String) {
        val lower = path.lowercase()
        if (lower.endsWith(".apk")) {
            val intent = Intent(Intent.ACTION_VIEW)
                .setDataAndType(uriFor(path), "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            runOnUiThread { startActivity(intent) }
            return
        }
        if (lower.endsWith(".aab")) {
            Thread { installBundle(path) }.start()
            return
        }
        Thread { installSplits(path) }.start()
    }

    private fun ru() = java.util.Locale.getDefault().language == "ru"

    private fun installFailed(why: String) =
        toast((if (ru()) "Не удалось установить: " else "Install failed: ") + why)

    /** Writes every `.apk` inside the zip into one PackageInstaller session; copies Android/obb/. */
    private fun installSplits(path: String) {
        try {
            if (!packageManager.canRequestPackageInstalls()) {
                runOnUiThread {
                    startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
                }
                return
            }
            toast(if (ru()) "Подготовка установки…" else "Preparing install…")
            java.util.zip.ZipFile(path).use { zip ->
                val entries = zip.entries().asSequence().filter { !it.isDirectory }.toList()
                val apks = entries.filter { it.name.lowercase().endsWith(".apk") }
                if (apks.isEmpty()) {
                    installFailed(if (ru()) "в архиве нет APK" else "no APK inside")
                    return
                }
                // OBB expansion files (XAPK): Android/obb/<pkg>/...
                val root = Environment.getExternalStorageDirectory()
                for (e in entries) {
                    val n = e.name.trimStart('/')
                    if (!n.startsWith("Android/obb/", ignoreCase = true) || n.contains("..")) continue
                    try {
                        val out = File(root, n)
                        out.parentFile?.mkdirs()
                        zip.getInputStream(e).use { inp -> out.outputStream().use { inp.copyTo(it) } }
                    } catch (ex: Exception) {
                        android.util.Log.w("raxel", "obb $n: $ex")
                    }
                }
                val pi = packageManager.packageInstaller
                val params = android.content.pm.PackageInstaller.SessionParams(
                    android.content.pm.PackageInstaller.SessionParams.MODE_FULL_INSTALL
                )
                params.setSize(apks.sumOf { maxOf(0L, it.size) })
                val id = pi.createSession(params)
                pi.openSession(id).use { session ->
                    for ((i, e) in apks.withIndex()) {
                        val name = "${i}_" + e.name.substringAfterLast('/')
                        zip.getInputStream(e).use { inp ->
                            session.openWrite(name, 0, if (e.size > 0) e.size else -1).use { out ->
                                inp.copyTo(out)
                                session.fsync(out)
                            }
                        }
                    }
                    session.commit(installStatusSender(id))
                }
            }
        } catch (e: Exception) {
            android.util.Log.w("raxel", "installSplits: $e")
            installFailed(e.message ?: e.toString())
        }
    }

    /**
     * An .aab is a publishing format: its resources are compiled to protobuf and must be
     * converted (bundletool + aapt2) and signed before Android can install it. Some sites ship
     * "aab" files that are really zips of APKs; those are installed like .apks.
     */
    private fun installBundle(path: String) {
        val hasApks = try {
            java.util.zip.ZipFile(path).use { z -> z.entries().asSequence().any { it.name.lowercase().endsWith(".apk") } }
        } catch (_: Exception) {
            false
        }
        if (hasApks) {
            installSplits(path)
            return
        }
        installFailed(
            if (ru()) "это Android App Bundle для Google Play; его нужно сначала собрать в APK (bundletool)"
            else "this is an Android App Bundle for Google Play; build APKs from it first (bundletool)"
        )
    }

    private val installAction = "app.raxel.INSTALL_STATUS"
    private var installReceiverRegistered = false
    private val installReceiver = object : android.content.BroadcastReceiver() {
        override fun onReceive(ctx: android.content.Context, intent: Intent) {
            val status = intent.getIntExtra(android.content.pm.PackageInstaller.EXTRA_STATUS, -999)
            when (status) {
                android.content.pm.PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    @Suppress("DEPRECATION")
                    val confirm = if (Build.VERSION.SDK_INT >= 33) {
                        intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                    } else {
                        intent.getParcelableExtra(Intent.EXTRA_INTENT)
                    }
                    confirm?.let {
                        it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        try { startActivity(it) } catch (_: Exception) {}
                    }
                }
                android.content.pm.PackageInstaller.STATUS_SUCCESS ->
                    toast(if (ru()) "Приложение установлено" else "App installed")
                else -> {
                    val msg = intent.getStringExtra(android.content.pm.PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "$status"
                    if (status != android.content.pm.PackageInstaller.STATUS_FAILURE_ABORTED) installFailed(msg)
                }
            }
        }
    }

    private fun installStatusSender(sessionId: Int): android.content.IntentSender {
        synchronized(this) {
            if (!installReceiverRegistered) {
                androidx.core.content.ContextCompat.registerReceiver(
                    applicationContext, installReceiver, android.content.IntentFilter(installAction),
                    androidx.core.content.ContextCompat.RECEIVER_NOT_EXPORTED,
                )
                installReceiverRegistered = true
            }
        }
        val i = Intent(installAction).setPackage(packageName)
        val flags = android.app.PendingIntent.FLAG_UPDATE_CURRENT or
            (if (Build.VERSION.SDK_INT >= 31) android.app.PendingIntent.FLAG_MUTABLE else 0)
        return android.app.PendingIntent.getBroadcast(this, sessionId, i, flags).intentSender
    }

    /** Asks the media scanner to pick up created / changed files (newline-separated). */
    fun scanFiles(paths: String) {
        val list = paths.split('\n').filter { it.isNotEmpty() }.toTypedArray()
        if (list.isNotEmpty()) android.media.MediaScannerConnection.scanFile(this, list, null, null)
    }

    // ---- Installed apps ---------------------------------------------------

    /**
     * One line per app: `pkg \t label \t version \t system(0/1) \t installTime(ms) \t apkBytes \t apk paths (;)`.
     */
    fun listApps(): String {
        val pm = packageManager
        val sb = StringBuilder()
        @Suppress("DEPRECATION")
        val pkgs = pm.getInstalledPackages(0)
        for (pkgInfo in pkgs) {
            val ai = pkgInfo.applicationInfo ?: continue
            // Skip packages that are only present for another user / profile.
            if ((ai.flags and android.content.pm.ApplicationInfo.FLAG_INSTALLED) == 0) continue
            val paths = listOf(ai.sourceDir) + (ai.splitSourceDirs?.toList() ?: emptyList())
            val bytes = paths.sumOf { File(it).length() }
            // Preinstalled apps stay system apps after an update from the store (FLAG_UPDATED_SYSTEM_APP).
            val system = (ai.flags and (android.content.pm.ApplicationInfo.FLAG_SYSTEM or
                android.content.pm.ApplicationInfo.FLAG_UPDATED_SYSTEM_APP)) != 0
            val label = pm.getApplicationLabel(ai).toString().replace('\t', ' ').replace('\n', ' ')
            sb.append(ai.packageName).append('\t')
                .append(label).append('\t')
                .append(pkgInfo.versionName ?: "").append('\t')
                .append(if (system) 1 else 0).append('\t')
                .append(pkgInfo.firstInstallTime).append('\t')
                .append(bytes).append('\t')
                .append(paths.joinToString(";")).append('\n')
        }
        return sb.toString()
    }

    /** App icon as `[width, height, rgba...]` packed into an int array (ARGB per pixel). */
    fun appIcon(pkg: String, size: Int): IntArray? = try {
        val d = packageManager.getApplicationIcon(pkg)
        val bmp = android.graphics.Bitmap.createBitmap(size, size, android.graphics.Bitmap.Config.ARGB_8888)
        val c = android.graphics.Canvas(bmp)
        d.setBounds(0, 0, size, size)
        d.draw(c)
        val px = IntArray(size * size)
        bmp.getPixels(px, 0, size, 0, 0, size, size)
        bmp.recycle()
        px
    } catch (_: Exception) {
        null
    }

    fun launchApp(pkg: String): Boolean {
        val i = packageManager.getLaunchIntentForPackage(pkg) ?: return false
        runOnUiThread { startActivity(i) }
        return true
    }

    fun uninstallApp(pkg: String) = runOnUiThread {
        startActivity(Intent(Intent.ACTION_DELETE, Uri.parse("package:$pkg")))
    }

    fun openAppSettings(pkg: String) = runOnUiThread {
        startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$pkg")))
    }

    // ---- Video ----------------------------------------------------------------
    //
    // ExoPlayer decodes into a SurfaceTexture bound to an OES texture that Rust
    // created in its GL context; Rust draws it and owns the player UI.

    private var exo: androidx.media3.exoplayer.ExoPlayer? = null
    private var videoTexture: android.graphics.SurfaceTexture? = null
    private var videoSurface: android.view.Surface? = null
    @Volatile private var frameAvailable = false
    @Volatile private var videoW = 0
    @Volatile private var videoH = 0
    @Volatile private var videoPos = 0L
    @Volatile private var videoDur = 0L
    @Volatile private var videoFlags = 0
    private val mainHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private val videoPoll = object : Runnable {
        override fun run() {
            val p = exo ?: return
            videoPos = p.currentPosition
            videoDur = if (p.duration > 0) p.duration else 0
            videoFlags = (if (p.isPlaying) 1 else 0) or
                (if (p.playbackState == androidx.media3.common.Player.STATE_ENDED) 2 else 0) or
                (if (p.playbackState == androidx.media3.common.Player.STATE_BUFFERING) 4 else 0) or
                (if (p.playerError != null) 8 else 0)
            mainHandler.postDelayed(this, 200)
        }
    }

    /** Must be called on the GL thread with the target context current. */
    fun videoOpen(path: String, texId: Int) {
        videoClose()
        val st = android.graphics.SurfaceTexture(texId)
        st.setOnFrameAvailableListener({
            frameAvailable = true
            nativeRepaint()
        }, mainHandler)
        videoTexture = st
        val surface = android.view.Surface(st)
        videoSurface = surface
        frameAvailable = false
        videoW = 0; videoH = 0; videoPos = 0; videoDur = 0; videoFlags = 0
        mainHandler.post {
            val p = androidx.media3.exoplayer.ExoPlayer.Builder(this)
                .setMediaSourceFactory(
                    androidx.media3.exoplayer.source.DefaultMediaSourceFactory(
                        androidx.media3.datasource.DefaultDataSource.Factory(
                            this,
                            androidx.media3.datasource.DefaultHttpDataSource.Factory().setAllowCrossProtocolRedirects(true),
                        )
                    )
                )
                .build()
            p.setVideoSurface(surface)
            p.addListener(object : androidx.media3.common.Player.Listener {
                override fun onVideoSizeChanged(size: androidx.media3.common.VideoSize) {
                    val ratio = if (size.pixelWidthHeightRatio > 0f) size.pixelWidthHeightRatio else 1f
                    videoW = (size.width * ratio).toInt()
                    videoH = size.height
                    nativeRepaint()
                }
            })
            val external = path.contains("://")
            val uri = if (external) Uri.parse(path) else Uri.fromFile(File(path))
            val item = androidx.media3.common.MediaItem.Builder().setUri(uri)
            when (externalMime[path]?.lowercase()) {
                "application/x-mpegurl", "application/vnd.apple.mpegurl" ->
                    item.setMimeType(androidx.media3.common.MimeTypes.APPLICATION_M3U8)
                "application/dash+xml" -> item.setMimeType(androidx.media3.common.MimeTypes.APPLICATION_MPD)
            }
            val headers = externalHeaders[path]
            if (external && !headers.isNullOrEmpty()) {
                val http = androidx.media3.datasource.DefaultHttpDataSource.Factory()
                    .setAllowCrossProtocolRedirects(true)
                    .setDefaultRequestProperties(headers)
                headers.entries.firstOrNull { it.key.equals("User-Agent", true) }?.let { http.setUserAgent(it.value) }
                val ds = androidx.media3.datasource.DefaultDataSource.Factory(this, http)
                p.setMediaSource(
                    androidx.media3.exoplayer.source.DefaultMediaSourceFactory(ds).createMediaSource(item.build())
                )
            } else {
                p.setMediaItem(item.build())
            }
            externalStart[path]?.let { p.seekTo(it) }
            p.prepare()
            p.playWhenReady = true
            exo = p
            mainHandler.post(videoPoll)
        }
    }

    /**
     * GL thread: latches the newest frame. Returns the 4x4 texture transform followed by
     * width, height, position (s), duration (s), flags (1 playing, 2 ended, 4 buffering, 8 error).
     */
    fun videoUpdate(): FloatArray {
        val out = FloatArray(21)
        val st = videoTexture
        if (st != null) {
            if (frameAvailable) {
                frameAvailable = false
                try { st.updateTexImage() } catch (_: Exception) {}
            }
            val m = FloatArray(16)
            st.getTransformMatrix(m)
            m.copyInto(out)
        }
        out[16] = videoW.toFloat()
        out[17] = videoH.toFloat()
        out[18] = videoPos / 1000f
        out[19] = videoDur / 1000f
        out[20] = videoFlags.toFloat()
        return out
    }

    // Block bodies: `= mainHandler.post {}` would return Boolean, and the
    // Rust side looks these up with a void signature.
    fun videoPlay() {
        mainHandler.post {
            exo?.let { if (it.playbackState == androidx.media3.common.Player.STATE_ENDED) it.seekTo(0); it.play() }
        }
    }

    fun videoPause() {
        mainHandler.post { exo?.pause() }
    }

    fun videoSeek(ms: Long) {
        mainHandler.post { exo?.seekTo(ms); videoPos = ms }
    }

    fun videoClose() {
        val p = exo
        exo = null
        mainHandler.removeCallbacks(videoPoll)
        val surface = videoSurface
        val st = videoTexture
        videoSurface = null
        videoTexture = null
        mainHandler.post {
            p?.release()
            surface?.release()
            st?.release()
        }
    }

    /** Changes music volume by `steps`; returns the new level in 0..1. */
    fun adjustVolume(steps: Int): Float {
        val am = getSystemService(android.media.AudioManager::class.java)
        val s = android.media.AudioManager.STREAM_MUSIC
        val max = am.getStreamMaxVolume(s)
        val v = (am.getStreamVolume(s) + steps).coerceIn(0, max)
        am.setStreamVolume(s, v, 0)
        return v.toFloat() / max
    }

    /** Window brightness 0..1, or a negative value for the system default. */
    fun setBrightness(level: Float) = runOnUiThread {
        val lp = window.attributes
        lp.screenBrightness = level
        window.attributes = lp
    }

    // ---- Media thumbnails ------------------------------------------------------

    /** Video frame or embedded album art scaled to fit `size`: [w, h, argb...], or null. */
    /** mode: 0 = embedded audio art, 1 = video frame, 2 = image (subsampled decode). */
    fun mediaThumb(path: String, size: Int, mode: Int): IntArray? {
        val video = mode == 1
        val bmp: android.graphics.Bitmap? = try {
            if (mode == 2) {
                decodeImageThumb(path, size)
            } else if (mode == 3) {
                apkIcon(path, size)
            } else if (mode == 4) {
                pdfFirstPage(path, size)
            } else if (video && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                android.media.ThumbnailUtils.createVideoThumbnail(File(path), android.util.Size(size, size), null)
            } else {
                val r = android.media.MediaMetadataRetriever()
                try {
                    r.setDataSource(path)
                    if (video) {
                        r.getFrameAtTime(1_000_000)
                    } else {
                        r.embeddedPicture?.let { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size) }
                    }
                } finally {
                    r.release()
                }
            }
        } catch (_: Exception) {
            null
        }
        bmp ?: return null
        val scale = minOf(1f, size.toFloat() / maxOf(bmp.width, bmp.height))
        val w = maxOf(1, (bmp.width * scale).toInt())
        val h = maxOf(1, (bmp.height * scale).toInt())
        val s = if (scale < 1f) android.graphics.Bitmap.createScaledBitmap(bmp, w, h, true) else bmp
        val out = IntArray(2 + w * h)
        out[0] = w
        out[1] = h
        s.getPixels(out, 2, w, 0, 0, w, h)
        if (s !== bmp) s.recycle()
        bmp.recycle()
        return out
    }

    /** Icon of an APK, or of a split package (.xapk / .apks / .apkm: zip with icon.png or base.apk). */
    private fun apkIcon(path: String, size: Int): android.graphics.Bitmap? {
        val lower = path.lowercase()
        if (lower.endsWith(".apk")) return apkFileIcon(path, size)
        if (lower.endsWith(".aab")) return null
        java.util.zip.ZipFile(path).use { zip ->
            zip.getEntry("icon.png")?.let { e ->
                zip.getInputStream(e).use { android.graphics.BitmapFactory.decodeStream(it) }?.let { return it }
            }
            val apks = zip.entries().asSequence().filter { !it.isDirectory && it.name.lowercase().endsWith(".apk") }.toList()
            val base = apks.firstOrNull { it.name.substringAfterLast('/') == "base.apk" }
                ?: apks.firstOrNull { !it.name.contains("config.") && !it.name.contains("split_") }
                ?: apks.firstOrNull()
                ?: return null
            val tmp = File.createTempFile("icon", ".apk", cacheDir)
            try {
                zip.getInputStream(base).use { inp -> tmp.outputStream().use { inp.copyTo(it) } }
                return apkFileIcon(tmp.absolutePath, size)
            } finally {
                tmp.delete()
            }
        }
    }

    private fun apkFileIcon(path: String, size: Int): android.graphics.Bitmap? {
        val pm = packageManager
        @Suppress("DEPRECATION")
        val info = pm.getPackageArchiveInfo(path, 0) ?: return null
        val ai = info.applicationInfo ?: return null
        ai.sourceDir = path
        ai.publicSourceDir = path
        val d = ai.loadIcon(pm) ?: return null
        val bmp = android.graphics.Bitmap.createBitmap(size, size, android.graphics.Bitmap.Config.ARGB_8888)
        d.setBounds(0, 0, size, size)
        d.draw(android.graphics.Canvas(bmp))
        return bmp
    }

    private val pdfThumbLock = Any()

    /** First page of a PDF on white, `size` px on the long side. */
    private fun pdfFirstPage(path: String, size: Int): android.graphics.Bitmap? = synchronized(pdfThumbLock) {
        android.os.ParcelFileDescriptor.open(File(path), android.os.ParcelFileDescriptor.MODE_READ_ONLY).use { fd ->
            android.graphics.pdf.PdfRenderer(fd).use { r ->
                if (r.pageCount < 1) return null
                r.openPage(0).use { page ->
                    val scale = size.toFloat() / maxOf(page.width, page.height)
                    val w = maxOf(1, (page.width * scale).toInt())
                    val h = maxOf(1, (page.height * scale).toInt())
                    val bmp = android.graphics.Bitmap.createBitmap(w, h, android.graphics.Bitmap.Config.ARGB_8888)
                    bmp.eraseColor(android.graphics.Color.WHITE)
                    page.render(bmp, null, null, android.graphics.pdf.PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    bmp
                }
            }
        }
    }

    private fun decodeImageThumb(path: String, size: Int): android.graphics.Bitmap? {
        val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeFile(path, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (minOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= size) sample *= 2
        val opts = android.graphics.BitmapFactory.Options().apply { inSampleSize = sample }
        val bmp = android.graphics.BitmapFactory.decodeFile(path, opts) ?: return null
        val rotation = try {
            when (android.media.ExifInterface(path).getAttributeInt(
                android.media.ExifInterface.TAG_ORIENTATION, android.media.ExifInterface.ORIENTATION_NORMAL)) {
                android.media.ExifInterface.ORIENTATION_ROTATE_90 -> 90f
                android.media.ExifInterface.ORIENTATION_ROTATE_180 -> 180f
                android.media.ExifInterface.ORIENTATION_ROTATE_270 -> 270f
                else -> 0f
            }
        } catch (_: Exception) { 0f }
        if (rotation == 0f) return bmp
        val m = android.graphics.Matrix().apply { postRotate(rotation) }
        val rotated = android.graphics.Bitmap.createBitmap(bmp, 0, 0, bmp.width, bmp.height, m, true)
        if (rotated !== bmp) bmp.recycle()
        return rotated
    }

    // ---- PDF ------------------------------------------------------------------
    //
    // PdfRenderer allows one open page at a time and is not thread-safe; Rust
    // calls these from a single worker thread.

    private var pdf: android.graphics.pdf.PdfRenderer? = null
    private var pdfFd: android.os.ParcelFileDescriptor? = null

    /** Opens a PDF; returns the page count, or -1 (unreadable) / -2 (password-protected). */
    fun pdfOpen(path: String): Int {
        pdfClose()
        return try {
            val fd = android.os.ParcelFileDescriptor.open(File(path), android.os.ParcelFileDescriptor.MODE_READ_ONLY)
            pdfFd = fd
            val r = android.graphics.pdf.PdfRenderer(fd)
            pdf = r
            r.pageCount
        } catch (_: SecurityException) {
            -2
        } catch (_: Exception) {
            -1
        }
    }

    /** Page sizes in points as [w0, h0, w1, h1, ...]. */
    fun pdfPageSizes(): IntArray {
        val r = pdf ?: return IntArray(0)
        val out = IntArray(r.pageCount * 2)
        for (i in 0 until r.pageCount) {
            r.openPage(i).use { out[i * 2] = it.width; out[i * 2 + 1] = it.height }
        }
        return out
    }

    /** Renders page `index` at `width` pixels: returns [w, h, argb...]. */
    fun pdfRender(index: Int, width: Int): IntArray? {
        val r = pdf ?: return null
        return try {
            r.openPage(index).use { page ->
                val w = width.coerceIn(1, 4096)
                val h = (w.toLong() * page.height / page.width).toInt().coerceIn(1, 8192)
                val bmp = android.graphics.Bitmap.createBitmap(w, h, android.graphics.Bitmap.Config.ARGB_8888)
                bmp.eraseColor(android.graphics.Color.WHITE)
                page.render(bmp, null, null, android.graphics.pdf.PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                val out = IntArray(2 + w * h)
                out[0] = w
                out[1] = h
                bmp.getPixels(out, 2, w, 0, 0, w, h)
                bmp.recycle()
                out
            }
        } catch (e: Exception) {
            android.util.Log.w("raxel", "pdfRender: $e")
            pdfError = e.toString()
            null
        }
    }

    /** Last PDF rendering error, for diagnostics. */
    @Volatile var pdfError: String = ""
    fun pdfLastError(): String = pdfError

    fun pdfClose() {
        try { pdf?.close() } catch (_: Exception) {}
        try { pdfFd?.close() } catch (_: Exception) {}
        pdf = null
        pdfFd = null
    }

    // ---- Background work ------------------------------------------------------

    /** Keeps the process alive with an ongoing notification (needs POST_NOTIFICATIONS on 13+). */
    fun startKeepAlive(title: String, text: String, wifi: Boolean) = runOnUiThread {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 2)
        }
        val i = Intent(this, KeepAliveService::class.java)
            .putExtra("title", title).putExtra("text", text).putExtra("wifi", wifi)
        startForegroundService(i)
    }

    /** Music mode of the keep-alive service: media notification + MediaSession. */
    fun startMediaSession(title: String, artist: String, playing: Boolean, positionMs: Long, durationMs: Long) = runOnUiThread {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 2)
        }
        val i = Intent(this, KeepAliveService::class.java)
            .putExtra("media", true).putExtra("title", title).putExtra("text", artist)
            .putExtra("playing", playing).putExtra("position", positionMs).putExtra("duration", durationMs)
        startForegroundService(i)
    }

    fun stopKeepAlive() = runOnUiThread { stopService(Intent(this, KeepAliveService::class.java)) }

    // ---- ADB shell (Wireless debugging) ----------------------------------------

    fun adbConnected(): Boolean = AdbShell.isConnected()
    fun adbConnect(): Boolean = AdbShell.connect(this)
    fun adbDisconnect() = AdbShell.disconnect()
    fun adbStartPairing() = AdbShell.startPairing(this)
    fun adbPairingState(): Int = AdbShell.pairingState
    fun adbLastError(): String = AdbShell.lastError
    fun adbRun(script: String): String = AdbShell.run(this, script)
    fun adbOpen(script: String): Int = AdbShell.openStream(this, script)
    fun adbRead(handle: Int, max: Int): ByteArray? = AdbShell.read(handle, max)
    fun adbWrite(handle: Int, data: ByteArray): Boolean = AdbShell.write(handle, data)
    fun adbClose(handle: Int) = AdbShell.close(handle)

    /** Hands the "back" press to the system (e.g. leave the app from the home screen). */
    fun systemBack() = runOnUiThread { moveTaskToBack(true) }
}
