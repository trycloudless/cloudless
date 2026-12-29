package app.tauri.folderpicker

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.Settings
import androidx.activity.result.ActivityResult
import app.tauri.Logger
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@TauriPlugin
class FolderPickerPlugin(private val activity: Activity) : Plugin(activity) {

    /**
     * Opens the system folder picker. When "All files access" is off the
     * picker is not opened: the reply is `{problem: "denied"}` and the app
     * shows its own explainer first (picking a folder the app cannot read
     * would only fail later, during the backup).
     */
    @Command
    fun pickFolder(invoke: Invoke) {
        try {
            if (!hasAllFilesAccess()) {
                invoke.resolve(problem("denied"))
                return
            }
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
            startActivityForResult(invoke, intent, "folderPickerResult")
        } catch (ex: Exception) {
            val message = ex.message ?: "Failed to open folder picker"
            Logger.error(message)
            invoke.reject(message)
        }
    }

    /**
     * Sends back what the picker returned, without turning it into a path:
     * `{tree: {authority, documentId, primaryRoot, downloadsRoot}}`. The Rust
     * side maps it to a folder path and checks it, so a `content://` string
     * is never used as a path. A cancelled pick replies `{}`.
     */
    @ActivityCallback
    fun folderPickerResult(invoke: Invoke, result: ActivityResult) {
        try {
            val treeUri = result.data?.data
            if (result.resultCode != Activity.RESULT_OK || treeUri == null) {
                invoke.resolve(JSObject())
                return
            }
            val documentId = try {
                DocumentsContract.getTreeDocumentId(treeUri)
            } catch (ex: IllegalArgumentException) {
                Logger.error("Picked folder is not a document tree")
                invoke.resolve(problem("not_a_filesystem_path"))
                return
            }
            val tree = JSObject()
            tree.put("authority", treeUri.authority ?: "")
            tree.put("documentId", documentId)
            tree.put("primaryRoot", Environment.getExternalStorageDirectory().absolutePath)
            tree.put(
                "downloadsRoot",
                Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS).absolutePath
            )
            val ret = JSObject()
            ret.put("tree", tree)
            invoke.resolve(ret)
        } catch (ex: Exception) {
            val message = ex.message ?: "Failed to process folder selection"
            Logger.error(message)
            invoke.reject(message)
        }
    }

    /** A pick reply carrying only a problem code (see the Rust `PickProblem`). */
    private fun problem(code: String): JSObject {
        val ret = JSObject()
        ret.put("problem", code)
        return ret
    }

    /**
     * Reports whether picked folders can be read: "All files access"
     * (MANAGE_EXTERNAL_STORAGE) on Android 11+. Below Android 11 that
     * permission does not exist, so the answer is granted, as before.
     */
    @Command
    fun folderAccessStatus(invoke: Invoke) {
        val ret = JSObject()
        ret.put("granted", hasAllFilesAccess())
        invoke.resolve(ret)
    }

    /**
     * Opens the system "All files access" page for this app, so the user can
     * turn it on after reading the in-app explainer. Falls back to the list
     * of all apps when a device has no per-app page. The UI checks the status
     * again when the app becomes visible; this call does not wait for it.
     */
    @Command
    fun openFolderAccessSettings(invoke: Invoke) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            invoke.reject("All files access does not exist before Android 11")
            return
        }
        try {
            val appPage = Intent(
                Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                Uri.parse("package:" + activity.packageName)
            )
            try {
                activity.startActivity(appPage)
            } catch (ex: ActivityNotFoundException) {
                activity.startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
            }
            invoke.resolve()
        } catch (ex: Exception) {
            val message = ex.message ?: "Failed to open the All files access settings"
            Logger.error(message)
            invoke.reject(message)
        }
    }

    /** True when the app may read shared storage paths. */
    private fun hasAllFilesAccess(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()

    /**
     * Reports where this phone's shared storage lives, for the "Photos &
     * videos" preset: `{primaryRoot, downloadsRoot, removableRoots: [..]}`.
     * Removable roots are mounted SD cards and USB drives, as absolute paths
     * (`/storage/<volume id>`). It only reports roots; the Rust side decides
     * which media folders exist and measures them, so those rules are unit
     * tested on the host.
     */
    @Command
    fun mediaRoots(invoke: Invoke) {
        try {
            val ret = JSObject()
            ret.put("primaryRoot", Environment.getExternalStorageDirectory().absolutePath)
            ret.put(
                "downloadsRoot",
                Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS).absolutePath
            )
            ret.put("removableRoots", JSArray(removableRoots()))
            invoke.resolve(ret)
        } catch (ex: Exception) {
            val message = ex.message ?: "Failed to list the storage roots"
            Logger.error(message)
            invoke.reject(message)
        }
    }

    /**
     * Absolute paths of mounted removable volumes. Android 11+ reports the
     * mount directory; older versions only the volume id, which Android
     * mounts at `/storage/<volume id>` (the same rule the picker mapping uses).
     */
    private fun removableRoots(): List<String> {
        val manager = activity.getSystemService(StorageManager::class.java) ?: return emptyList()
        return manager.storageVolumes
            .filter { it.isRemovable && it.state == Environment.MEDIA_MOUNTED }
            .mapNotNull { volume ->
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    volume.directory?.absolutePath
                } else {
                    volume.uuid?.let { "/storage/$it" }
                }
            }
    }

    @Command
    fun restoreAccess(invoke: Invoke) {
        // No-op on Android — permissions are managed at the OS level
        invoke.resolve(JSObject())
    }
}
