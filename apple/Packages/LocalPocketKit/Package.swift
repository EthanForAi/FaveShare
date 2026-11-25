// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "LocalPocketKit",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "LocalPocketKit", targets: ["LocalPocketKit"]),
    ],
    targets: [
        .target(name: "LocalPocketKit", path: "Sources/LocalPocketKit"),
        .testTarget(name: "LocalPocketKitTests", dependencies: ["LocalPocketKit"], path: "Tests/LocalPocketKitTests"),
    ],
    swiftLanguageModes: [.v5]
)
