const COMMANDS: &[&str] = &[
    "pick_folder",
    "restore_access",
    "folder_access_status",
    "open_folder_access_settings",
    "media_roots",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .ios_path("ios")
        .try_build()
        .unwrap();
}
