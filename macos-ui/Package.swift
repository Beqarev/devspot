// swift-tools-version: 6.0
import Foundation
import PackageDescription

let packageDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path

let package = Package(
    name: "DevSpotApp",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .executable(name: "DevSpotApp", targets: ["DevSpotApp"]),
    ],
    targets: [
        .target(
            name: "DevSpotCoreFFI",
            path: "Generated/FFI",
            publicHeadersPath: "include"
        ),
        .target(
            name: "DevSpotCore",
            dependencies: ["DevSpotCoreFFI"],
            path: "Generated/Swift",
            swiftSettings: [
                .swiftLanguageMode(.v5),
            ]
        ),
        .executableTarget(
            name: "DevSpotApp",
            dependencies: ["DevSpotCore"],
            path: "Sources/DevSpotApp",
            linkerSettings: [
                .unsafeFlags(["-L\(packageDir)/Generated/lib", "-ldevspot_core"]),
                .linkedFramework("AppKit"),
                .linkedFramework("Carbon"),
            ]
        ),
    ]
)
