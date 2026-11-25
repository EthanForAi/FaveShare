// swift-tools-version: 6.0
import PackageDescription

/// Apple platform services shared by the iPhone app (and later the Mac app):
/// Bonjour advertise/browse, network path policy, the sync coordinator and the Share Extension inbox.
///
/// `LocalPocketInbox` has no dependencies so the Share Extension can link it without pulling in the core.
let package = Package(
    name: "LocalPocketPlatform",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "LocalPocketPlatform", targets: ["LocalPocketPlatform"]),
        .library(name: "LocalPocketInbox", targets: ["LocalPocketInbox"]),
    ],
    dependencies: [.package(path: "../LocalPocketKit")],
    targets: [
        .target(name: "LocalPocketInbox", path: "Sources/LocalPocketInbox"),
        .target(name: "LocalPocketPlatform",
                dependencies: ["LocalPocketInbox", .product(name: "LocalPocketKit", package: "LocalPocketKit")],
                path: "Sources/LocalPocketPlatform"),
        .testTarget(name: "LocalPocketPlatformTests",
                    dependencies: ["LocalPocketPlatform", "LocalPocketInbox", .product(name: "LocalPocketKit", package: "LocalPocketKit")],
                    path: "Tests/LocalPocketPlatformTests"),
    ],
    swiftLanguageModes: [.v5]
)
