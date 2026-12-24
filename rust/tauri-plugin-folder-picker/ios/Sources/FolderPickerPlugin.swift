import Tauri
import UIKit
import UniformTypeIdentifiers

@available(iOS 14.0, *)
class FolderPickerPlugin: Plugin {

    private static let bookmarkKey = "FolderPickerBookmarks"

    @objc public func pickFolder(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let picker = UIDocumentPickerViewController(
                forOpeningContentTypes: [UTType.folder])
            picker.allowsMultipleSelection = false
            picker.modalPresentationStyle = .fullScreen

            let delegate = FolderPickerDelegate(invoke: invoke, plugin: self)
            // Retain the delegate for the lifetime of the picker
            objc_setAssociatedObject(picker, "delegate", delegate, .OBJC_ASSOCIATION_RETAIN)
            picker.delegate = delegate

            self.manager.viewController?.present(picker, animated: true, completion: nil)
        }
    }

    /// iOS has no app-wide folder permission: every pick carries its own
    /// security-scoped access, so the status is always granted.
    @objc public func folderAccessStatus(_ invoke: Invoke) {
        invoke.resolve(["granted": true])
    }

    /// There is no "All files access" page on iOS; the call is refused so
    /// the caller never waits for a page that will not open.
    @objc public func openFolderAccessSettings(_ invoke: Invoke) {
        invoke.reject("Folder access settings are not available on iOS")
    }

    /// Restores access to every folder picked before, at app start.
    ///
    /// Apple's order for a security-scoped bookmark: resolve it, start
    /// accessing the URL, and only then refresh a stale bookmark (creating a
    /// bookmark needs the access that was just started). A bookmark that no
    /// longer resolves is removed, so it is not retried on every launch.
    ///
    /// Replies `{failed: [paths]}` with every folder whose access could not
    /// be restored, so the Rust side can report it; the backup of such a
    /// folder then fails loudly and the app asks for the folder again.
    @objc public func restoreAccess(_ invoke: Invoke) {
        var bookmarks = UserDefaults.standard.dictionary(forKey: Self.bookmarkKey) ?? [:]
        var failed: [String] = []

        for (key, value) in bookmarks {
            guard let bookmarkData = value as? Data else {
                Logger.error("Folder bookmark has an unexpected type; removing it")
                bookmarks.removeValue(forKey: key)
                failed.append(key)
                continue
            }
            var isStale = false
            let url: URL
            do {
                url = try URL(
                    resolvingBookmarkData: bookmarkData,
                    options: [],
                    relativeTo: nil,
                    bookmarkDataIsStale: &isStale)
            } catch {
                Logger.error("Folder bookmark no longer resolves; removing it: \(error)")
                bookmarks.removeValue(forKey: key)
                failed.append(key)
                continue
            }

            guard url.startAccessingSecurityScopedResource() else {
                Logger.error("Could not start access to a bookmarked folder")
                failed.append(key)
                continue
            }

            if isStale {
                do {
                    let fresh = try Self.makeBookmark(for: url)
                    // The folder may have moved: key it by its current path.
                    bookmarks.removeValue(forKey: key)
                    bookmarks[url.path] = fresh
                } catch {
                    Logger.error("Could not refresh a stale folder bookmark: \(error)")
                    failed.append(key)
                }
            }
        }

        UserDefaults.standard.set(bookmarks, forKey: Self.bookmarkKey)
        invoke.resolve(["failed": failed])
    }

    /// Keeps access to a freshly picked folder and replies with its path.
    ///
    /// The pick is refused with `{problem: "access_not_kept"}` when no
    /// bookmark can be saved: the folder would be readable now but not after
    /// the next launch, and a backup that silently stops is worse than
    /// asking again. A `false` from startAccessing is only logged: folders
    /// inside the app's own container need no scope, and the Rust side
    /// checks the folder can really be read.
    func handleFolderSelected(_ url: URL, invoke: Invoke) {
        let started = url.startAccessingSecurityScopedResource()
        if !started {
            Logger.error("startAccessingSecurityScopedResource returned false for the picked folder")
        }
        do {
            let bookmarkData = try Self.makeBookmark(for: url)
            var bookmarks = UserDefaults.standard.dictionary(forKey: Self.bookmarkKey) ?? [:]
            bookmarks[url.path] = bookmarkData
            UserDefaults.standard.set(bookmarks, forKey: Self.bookmarkKey)
        } catch {
            Logger.error("Could not save a bookmark for the picked folder: \(error)")
            if started {
                url.stopAccessingSecurityScopedResource()
            }
            invoke.resolve(["problem": "access_not_kept"])
            return
        }
        invoke.resolve(["path": url.path])
    }

    func handlePickerCancelled(invoke: Invoke) {
        invoke.resolve(["path": NSNull()])
    }

    /// Bookmark data for `url`; throws when iOS refuses to create one.
    private static func makeBookmark(for url: URL) throws -> Data {
        try url.bookmarkData(
            options: [],
            includingResourceValuesForKeys: nil,
            relativeTo: nil)
    }
}

@available(iOS 14.0, *)
class FolderPickerDelegate: NSObject, UIDocumentPickerDelegate {
    let invoke: Invoke
    let plugin: FolderPickerPlugin

    init(invoke: Invoke, plugin: FolderPickerPlugin) {
        self.invoke = invoke
        self.plugin = plugin
    }

    public func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else {
            plugin.handlePickerCancelled(invoke: invoke)
            return
        }
        plugin.handleFolderSelected(url, invoke: invoke)
    }

    public func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        plugin.handlePickerCancelled(invoke: invoke)
    }
}

@_cdecl("init_plugin_folder_picker")
func initPlugin() -> Plugin {
    if #available(iOS 14.0, *) {
        return FolderPickerPlugin()
    } else {
        fatalError("FolderPickerPlugin requires iOS 14.0 or later")
    }
}
