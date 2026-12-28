package app.tauri.cloudlessdevice

import android.app.Activity
import android.app.DownloadManager
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.view.WindowManager
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import app.tauri.Logger
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/** `{path}`: an absolute file path, already checked on the Rust side. */
@InvokeArg
class PathArgs {
    lateinit var path: String
}

/** `{text}`: text for the share sheet, already checked on the Rust side. */
@InvokeArg
class TextArgs {
    lateinit var text: String
}

/** `{enabled}` for the privacy screen and keep-awake. */
@InvokeArg
class ToggleArgs {
    var enabled: Boolean = false
}

/** `{text, expirySecs, label}` for a sensitive copy (expiry is iOS only). */
@InvokeArg
class ClipArgs {
    lateinit var text: String
    var expirySecs: Long = 60
    lateinit var label: String
}

/** `{paths}`: restored files in shared storage, filtered and batched in Rust. */
@InvokeArg
class ScanArgs {
    var paths: Array<String> = arrayOf()
}

/** How long one scan batch may take before it answers with what it has. */
private const val SCAN_TIMEOUT_MS = 30_000L

/** `{label}`: only a clip with this label is cleared. */
@InvokeArg
class ClearArgs {
    lateinit var label: String
}

/**
 * Phone features CloudLess needs from Android, kept thin: each command calls
 * the OS and replies `{}` or `{problem: "<code>"}` (see the Rust
 * `ActionProblem`). Path checks and messages live in Rust.
 */
@TauriPlugin
class CloudlessDevicePlugin(private val activity: Activity) : Plugin(activity) {

    /** The FileProvider declared in the app manifest (`${applicationId}.fileprovider`). */
    private fun authority(): String = activity.packageName + ".fileprovider"

    /**
     * A `content://` URI for the file, or null when the file is outside the
     * FileProvider roots (`res/xml/file_paths.xml`), which throws
     * IllegalArgumentException.
     */
    private fun contentUri(path: String): Uri? =
        try {
            FileProvider.getUriForFile(activity, authority(), File(path))
        } catch (ex: IllegalArgumentException) {
            null
        }

    /** The MIME type from the file extension, or a generic binary type. */
    private fun mimeType(path: String): String {
        val ext = MimeTypeMap.getFileExtensionFromUrl(Uri.fromFile(File(path)).toString())
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext.lowercase())
            ?: "application/octet-stream"
    }

    /** Opens the file in the app the user picks, with a read grant on the URI. */
    @Command
    fun openFile(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        val uri = contentUri(args.path)
        if (uri == null) {
            invoke.resolve(problem("not_shareable"))
            return
        }
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, mimeType(args.path))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        start(invoke, intent)
    }

    /** Opens the share chooser for the file, with a read grant on the URI. */
    @Command
    fun shareFile(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        val uri = contentUri(args.path)
        if (uri == null) {
            invoke.resolve(problem("not_shareable"))
            return
        }
        val send = Intent(Intent.ACTION_SEND)
            .setType(mimeType(args.path))
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        start(invoke, Intent.createChooser(send, null))
    }

    /** Opens the share chooser for plain text. Nothing is written to disk. */
    @Command
    fun shareText(invoke: Invoke) {
        val args = invoke.parseArgs(TextArgs::class.java)
        val send = Intent(Intent.ACTION_SEND)
            .setType("text/plain")
            .putExtra(Intent.EXTRA_TEXT, args.text)
        start(invoke, Intent.createChooser(send, null))
    }

    /**
     * Opens the system Downloads screen ("Show in Downloads"). Android has no
     * standard intent to open one folder, so the path is not used here; the
     * restore folder sits under Downloads.
     */
    @Command
    fun showFolder(invoke: Invoke) {
        start(invoke, Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
    }

    /**
     * The active network, read once: `{type: "wifi" | "cellular" | "other" | "none"}`.
     * No callback is registered, so nothing keeps running afterwards.
     */
    @Command
    fun networkType(invoke: Invoke) {
        val kind = try {
            val cm = activity.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            val caps = cm.activeNetwork?.let { cm.getNetworkCapabilities(it) }
            when {
                caps == null -> "none"
                caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
                caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
                else -> "other"
            }
        } catch (ex: Exception) {
            Logger.error(ex.message ?: "Failed to read the network type")
            "other"
        }
        val ret = JSObject()
        ret.put("type", kind)
        invoke.resolve(ret)
    }

    /**
     * `{model, osVersion}`: `Build.MODEL` and "Android <release>". Nothing
     * that identifies this phone (no serial, IMEI or advertising id).
     */
    @Command
    fun deviceInfo(invoke: Invoke) {
        val ret = JSObject()
        ret.put("model", Build.MODEL ?: "")
        ret.put("osVersion", "Android " + (Build.VERSION.RELEASE ?: ""))
        invoke.resolve(ret)
    }

    /**
     * Turns FLAG_SECURE on or off for the app window while the recovery key
     * is visible: no screenshots or screen recording, blank in recents.
     */
    @Command
    fun setPrivacyScreen(invoke: Invoke) {
        val args = invoke.parseArgs(ToggleArgs::class.java)
        activity.runOnUiThread {
            if (args.enabled) {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            } else {
                activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
            invoke.resolve(JSObject())
        }
    }

    /**
     * Keeps the screen on while a backup runs (FLAG_KEEP_SCREEN_ON on the app
     * window; no wake lock, so it ends when the app leaves the screen).
     */
    @Command
    fun setKeepAwake(invoke: Invoke) {
        val args = invoke.parseArgs(ToggleArgs::class.java)
        activity.runOnUiThread {
            if (args.enabled) {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
            invoke.resolve(JSObject())
        }
    }

    /**
     * Copies text with the app's label, marked sensitive on Android 13+ so
     * the system hides its preview. Older versions ignore the flag; the Rust
     * side clears the clip after the delay on every version.
     */
    @Command
    fun copySensitive(invoke: Invoke) {
        val args = invoke.parseArgs(ClipArgs::class.java)
        activity.runOnUiThread {
            try {
                val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = ClipData.newPlainText(args.label, args.text)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    val extras = PersistableBundle()
                    extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
                    clip.description.extras = extras
                }
                cm.setPrimaryClip(clip)
                invoke.resolve(JSObject())
            } catch (ex: Exception) {
                val message = ex.message ?: "Failed to copy"
                Logger.error(message)
                invoke.reject(message)
            }
        }
    }

    /**
     * Clears the clipboard only if it still holds the app's labelled clip,
     * so something the user copied since is kept. Replies `{cleared}`.
     */
    @Command
    fun clearSensitiveClipboard(invoke: Invoke) {
        val args = invoke.parseArgs(ClearArgs::class.java)
        activity.runOnUiThread {
            var cleared = false
            try {
                val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                if (cm.primaryClipDescription?.label?.toString() == args.label) {
                    cm.clearPrimaryClip()
                    cleared = true
                }
            } catch (ex: Exception) {
                Logger.error(ex.message ?: "Failed to clear the clipboard")
            }
            val ret = JSObject()
            ret.put("cleared", cleared)
            invoke.resolve(ret)
        }
    }

    /**
     * Hands restored files to the system media scanner so Gallery and Google
     * Photos list them. Uses MediaScannerConnection.scanFile: the files were
     * written by path (not through MediaStore), and the old
     * ACTION_MEDIA_SCANNER_SCAN_FILE broadcast is deprecated since Android 10.
     * Replies `{scanned, failed}` once every path has answered, or after
     * [SCAN_TIMEOUT_MS] with the rest counted as failed. Best effort: never
     * rejects. Logs counts only, never file names.
     */
    @Command
    fun scanMediaFiles(invoke: Invoke) {
        val paths = try {
            invoke.parseArgs(ScanArgs::class.java).paths
        } catch (ex: Exception) {
            Logger.debug("scanMediaFiles: bad arguments")
            arrayOf()
        }
        val total = paths.size
        val scanned = AtomicInteger(0)
        val failed = AtomicInteger(0)
        val answered = AtomicBoolean(false)
        val handler = Handler(Looper.getMainLooper())
        // Answers once: when the last path is done, or at the timeout.
        val reply = {
            if (answered.compareAndSet(false, true)) {
                val done = scanned.get()
                val notDone = total - done
                Logger.debug("scanMediaFiles: $done of $total scanned")
                val ret = JSObject()
                ret.put("scanned", done)
                ret.put("failed", notDone)
                invoke.resolve(ret)
            }
        }
        if (total == 0) {
            reply()
            return
        }
        val timeout = Runnable { reply() }
        handler.postDelayed(timeout, SCAN_TIMEOUT_MS)
        try {
            MediaScannerConnection.scanFile(activity.applicationContext, paths, null) { _, uri ->
                if (uri != null) scanned.incrementAndGet() else failed.incrementAndGet()
                if (scanned.get() + failed.get() >= total) {
                    handler.removeCallbacks(timeout)
                    reply()
                }
            }
        } catch (ex: Exception) {
            Logger.debug("scanMediaFiles: scanner not available")
            handler.removeCallbacks(timeout)
            reply()
        }
    }

    /** Starts an activity and replies; no handler is `no_app`. */
    private fun start(invoke: Invoke, intent: Intent) {
        try {
            activity.startActivity(intent)
            invoke.resolve(JSObject())
        } catch (ex: ActivityNotFoundException) {
            invoke.resolve(problem("no_app"))
        } catch (ex: Exception) {
            Logger.error(ex.message ?: "Failed to start activity")
            invoke.resolve(problem("failed"))
        }
    }

    /** A reply carrying only a problem code. */
    private fun problem(code: String): JSObject {
        val ret = JSObject()
        ret.put("problem", code)
        return ret
    }
}
