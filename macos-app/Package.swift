// swift-tools-version: 5.10
import PackageDescription

let package = Package(
    name: "RunlineApp",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "RunlineApp", targets: ["RunlineApp"])
    ],
    targets: [
        .target(
            name: "runline_coreFFI",
            path: "Sources/runline_coreFFI",
            publicHeadersPath: "include"
        ),
        .executableTarget(
            name: "RunlineApp",
            dependencies: ["runline_coreFFI"],
            path: "Sources/RunlineApp",
            linkerSettings: [
                .unsafeFlags(["-LLib", "-lrunline_core"]),
                .linkedLibrary("z"),
                .linkedLibrary("iconv"),
                .linkedFramework("AppKit"),
                .linkedFramework("SwiftUI"),
                .linkedFramework("IOKit"),
                .linkedFramework("Carbon"),
                .linkedFramework("UserNotifications"),
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("SystemConfiguration")
            ]
        )
    ]
)
