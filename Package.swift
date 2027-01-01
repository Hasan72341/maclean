// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "maclean",
    platforms: [.macOS(.v13)],
    products: [
        .executable(name: "maclean", targets: ["maclean"]),
        .executable(name: "MacLeanApp", targets: ["MacLeanApp"]),
        .executable(name: "MacLeanFinder", targets: ["MacLeanFinder"]),
        .library(name: "MacLeanCore", targets: ["MacLeanCore"]),
    ],
    targets: [
        .target(
            name: "MacLeanCore",
            resources: [.copy("Resources")],
            linkerSettings: [.linkedLibrary("sqlite3")]
        ),
        .executableTarget(name: "maclean", dependencies: ["MacLeanCore"]),
        .executableTarget(name: "MacLeanApp", dependencies: ["MacLeanCore"], resources: [.copy("Resources")]),
        // An app extension: Finder starts it through NSExtensionMain, not main.
        .executableTarget(
            name: "MacLeanFinder",
            linkerSettings: [
                .linkedFramework("FinderSync"),
                .unsafeFlags(["-Xlinker", "-e", "-Xlinker", "_NSExtensionMain"]),
            ]
        ),
        .executableTarget(name: "maclean-monitor", dependencies: ["MacLeanCore"]),
        .testTarget(name: "MacLeanCoreTests", dependencies: ["MacLeanCore"]),
        .testTarget(
            name: "MacLeanAppTests",
            dependencies: ["MacLeanApp", "MacLeanCore"],
            resources: [.copy("Fixtures")]
        ),
    ]
)
