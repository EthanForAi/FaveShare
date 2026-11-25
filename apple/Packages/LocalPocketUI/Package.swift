// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "LocalPocketUI",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [.library(name: "LocalPocketUI", targets: ["LocalPocketUI"])],
    dependencies: [.package(path: "../LocalPocketKit")],
    targets: [.target(name: "LocalPocketUI", dependencies: ["LocalPocketKit"], path: "Sources/LocalPocketUI")],
    swiftLanguageModes: [.v5]
)
