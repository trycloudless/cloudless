// swift-tools-version:5.3
import PackageDescription

let package = Package(
    name: "tauri-plugin-cloudless-device",
    platforms: [
        .iOS(.v14)
    ],
    products: [
        .library(
            name: "tauri-plugin-cloudless-device",
            type: .static,
            targets: ["tauri-plugin-cloudless-device"])
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api")
    ],
    targets: [
        .target(
            name: "tauri-plugin-cloudless-device",
            dependencies: [
                .byName(name: "Tauri")
            ],
            path: "Sources")
    ]
)
