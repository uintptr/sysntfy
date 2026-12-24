// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "sysntfy",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "SysntfyCore"),
        .executableTarget(name: "sysntfy", dependencies: ["SysntfyCore"]),
        .testTarget(name: "SysntfyCoreTests", dependencies: ["SysntfyCore"]),
    ]
)
