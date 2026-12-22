package app.tauri.cloudlessdevice

import android.app.Activity
import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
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
