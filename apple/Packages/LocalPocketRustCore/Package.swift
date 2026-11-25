// swift-tools-version: 6.0
// `RustCore`: the `LocalPocketCore` implementation on top of the Rust core (crate `lp-ffi`).
//
// Depends on `LocalPocketCoreFFI`, whose XCFramework and generated Swift file are build products of
// `scripts/build-core.sh` — run it before building this package.
import PackageDescription

let package = Package(
    name: "LocalPocketRustCore",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "LocalPocketRustCore", targets: ["LocalPocketRustCore"]),
    ],
    dependencies: [
        .package(path: "../LocalPocketKit"),
        .package(path: "../LocalPocketCoreFFI"),
    ],
    targets: [
        .target(
            name: "LocalPocketRustCore",
            dependencies: [
                .product(name: "LocalPocketKit", package: "LocalPocketKit"),
                .product(name: "LocalPocketCoreFFI", package: "LocalPocketCoreFFI"),
            ],
            path: "Sources/LocalPocketRustCore"
        ),
        .testTarget(
            name: "LocalPocketRustCoreTests",
            dependencies: [
                "LocalPocketRustCore",
                .product(name: "LocalPocketKit", package: "LocalPocketKit"),
                .product(name: "LocalPocketCoreFFI", package: "LocalPocketCoreFFI"),
            ],
            path: "Tests/LocalPocketRustCoreTests"
        ),
    ],
    swiftLanguageModes: [.v5]
)
