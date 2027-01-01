// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "sysntfy",
    platforms: [.macOS(.v14), .iOS(.v17)],
    // What the Xcode project of the iPhone app in `ios/` can use.
    products: [
        .library(name: "SysntfyCore", targets: ["SysntfyCore"]),
        .library(name: "SysntfyViews", targets: ["SysntfyViews"]),
    ],
    targets: [
        .target(name: "SysntfyCore"),
        .target(name: "SysntfyViews", dependencies: ["SysntfyCore"]),
        .executableTarget(name: "sysntfy", dependencies: ["SysntfyCore", "SysntfyViews"]),
        .testTarget(name: "SysntfyCoreTests", dependencies: ["SysntfyCore", "SysntfyViews"]),
    ]
)
