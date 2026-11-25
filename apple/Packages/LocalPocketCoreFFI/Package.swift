// swift-tools-version: 6.0
// Swift bindings for the Rust core (crate `lp-ffi`).
//
// `LocalPocketCoreFFI.xcframework` and `Sources/LocalPocketCoreFFI/LocalPocketCoreFFI.swift` are
// build products of `scripts/build-core.sh` (not checked in). Run it before building this package.
import PackageDescription

let package = Package(
    name: "LocalPocketCoreFFI",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "LocalPocketCoreFFI", targets: ["LocalPocketCoreFFI"]),
    ],
    targets: [
        // Static library + C header/modulemap (clang module `LocalPocketCoreRust`).
        .binaryTarget(name: "LocalPocketCoreRust", path: "LocalPocketCoreFFI.xcframework"),
        // Generated UniFFI Swift bindings plus small hand-written helpers.
        .target(
            name: "LocalPocketCoreFFI",
            dependencies: ["LocalPocketCoreRust"],
            path: "Sources/LocalPocketCoreFFI"
        ),
        .testTarget(
            name: "LocalPocketCoreFFITests",
            dependencies: ["LocalPocketCoreFFI"],
            path: "Tests/LocalPocketCoreFFITests"
        ),
    ],
    swiftLanguageModes: [.v5]
)
