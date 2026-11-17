import Foundation
import XCTest

/// The app runs one engine: the Rust binary, reached through `RustBackend`.
/// From the Swift core it takes the data types those answers decode into, the
/// reader of the engine's map archive and a few small helpers; it does not
/// scan, measure, match rules or remove anything with the Swift copies of the
/// engine, and it does not walk folders itself. These read the app's sources
/// and fail when that stops being true.
final class EngineBoundaryTests: XCTestCase {
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    /// The Swift core's namespaces the app may use: none of them scans,
    /// measures or removes.
    private static let helpers: Set<String> = [
        "ProcessRunner",   // runs a system tool and collects what it prints
        "PlistReader",     // reads values out of a property list
        "PathCanon",       // resolves a path the way the engine names it
        "LensArchive",     // reads and stores the map the engine writes
        "MonitorDefaults", // names and locations shared with the background agent
    ]

    /// The Swift core's classes the app may use: the map's tree as the archive
    /// decodes it, and the counts shown while a map is drawn.
    private static let models: Set<String> = ["LensItem", "LensProgress"]

    private struct Source {
        let path: String
        let lines: [String]
    }

    /// Swift sources below `folder`, without their `//` comments.
    private static func sources(_ folder: String) throws -> [Source] {
        let base = root.appendingPathComponent(folder)
        let walker = try XCTUnwrap(FileManager.default.enumerator(at: base, includingPropertiesForKeys: nil))
        var found: [Source] = []
        for case let url as URL in walker where url.pathExtension == "swift" {
            let text = try String(contentsOf: url, encoding: .utf8)
            let lines = text.components(separatedBy: "\n").map { line -> String in
                guard let comment = line.range(of: "//") else { return line }
                // A URL inside a string is not a comment.
                if comment.lowerBound > line.startIndex, line[line.index(before: comment.lowerBound)] == ":" { return line }
                return String(line[..<comment.lowerBound])
            }
            found.append(Source(path: String(url.path.dropFirst(root.path.count + 1)), lines: lines))
        }
        return found.sorted { $0.path < $1.path }
    }

    private struct Declared {
        /// Enums without cases: they only hold functions.
        var namespaces: Set<String> = []
        var classes: Set<String> = []
    }

    /// The public namespaces and classes the Swift core declares.
    private static func declared() throws -> Declared {
        let pattern = try NSRegularExpression(pattern: #"^public\s+(?:final\s+)?(enum|class|actor)\s+([A-Z]\w*)[^{\n]*\{"#, options: [.anchorsMatchLines])
        var declared = Declared()
        for url in try FileManager.default.contentsOfDirectory(at: root.appendingPathComponent("Sources/MacLeanCore"), includingPropertiesForKeys: nil)
        where url.pathExtension == "swift" {
            let text = try String(contentsOf: url, encoding: .utf8)
            let whole = NSRange(text.startIndex..., in: text)
            for match in pattern.matches(in: text, range: whole) {
                let kind = String(text[try XCTUnwrap(Range(match.range(at: 1), in: text))])
                let name = String(text[try XCTUnwrap(Range(match.range(at: 2), in: text))])
                if kind != "enum" {
                    declared.classes.insert(name)
                    continue
                }
                // What the enum holds directly, leaving out nested bodies.
                var depth = 1
                var top = ""
                var index = try XCTUnwrap(Range(match.range, in: text)).upperBound
                while depth > 0, index < text.endIndex {
                    let character = text[index]
                    if character == "{" { depth += 1 } else if character == "}" { depth -= 1 } else if depth == 1 { top.append(character) }
                    index = text.index(after: index)
                }
                let hasCases = top.components(separatedBy: "\n").contains { line in
                    let trimmed = line.trimmingCharacters(in: .whitespaces)
                    return trimmed.hasPrefix("case ") || trimmed.hasPrefix("indirect case ")
                }
                if !hasCases { declared.namespaces.insert(name) }
            }
        }
        return declared
    }

    /// Where `names` are used as code (`Name.member` or `Name(`) in `sources`.
    private static func uses(of names: Set<String>, in sources: [Source]) throws -> [String] {
        guard !names.isEmpty else { return [] }
        let pattern = try NSRegularExpression(pattern: #"(?<![\w.])("# + names.sorted().joined(separator: "|") + #")(?:\(|\.[A-Za-z_])"#)
        var found: [String] = []
        for source in sources {
            for (number, line) in source.lines.enumerated() {
                for match in pattern.matches(in: line, range: NSRange(line.startIndex..., in: line)) {
                    let name = String(line[try XCTUnwrap(Range(match.range(at: 1), in: line))])
                    found.append("\(source.path):\(number + 1): \(name)")
                }
            }
        }
        return found
    }

    func testTheAppCallsNothingOfTheSwiftEngine() throws {
        let declared = try Self.declared()
        // The reading of the core is itself checked: were it to find nothing,
        // nothing could be found used.
        XCTAssertGreaterThan(declared.namespaces.count, 30)
        for engine in ["PerformanceScanner", "AppCatalog", "FileSizer", "Uninstaller", "QuarantineManager", "UniversalThinner", "Safety"] {
            XCTAssertTrue(declared.namespaces.contains(engine), engine)
        }
        for engine in ["JunkScanner", "Cleaner", "ArtifactCleaner", "ProtectionScanner", "CorpusScanner", "RuleBook"] {
            XCTAssertTrue(declared.classes.contains(engine), engine)
        }
        XCTAssertTrue(Self.helpers.isSubset(of: declared.namespaces), "\(Self.helpers.subtracting(declared.namespaces))")
        XCTAssertTrue(Self.models.isSubset(of: declared.classes), "\(Self.models.subtracting(declared.classes))")

        let app = try Self.sources("Sources/MacLeanApp")
        XCTAssertGreaterThan(app.count, 60)
        let forbidden = declared.namespaces.subtracting(Self.helpers).union(declared.classes.subtracting(Self.models))
        let found = try Self.uses(of: forbidden, in: app)
        XCTAssertEqual(found, [], "the app reaches the engine through RustBackend, not the Swift core")

        // The check sees a use when there is one.
        let planted = [Source(path: "Planted.swift", lines: [
            "let apps = AppCatalog.list(directories: [])",
            "let run = Cleaner(home: home).clean(items)",
            "let text = \"re-validated by ArtifactCleaner (always), via the engine's ArtifactCleaner.\"",
            "let mine = MyAppCatalog.list()",
            "let ok = PlistReader.string(\"Name\", in: info)",
        ])]
        XCTAssertEqual(try Self.uses(of: forbidden, in: planted), ["Planted.swift:1: AppCatalog", "Planted.swift:2: Cleaner"])
    }

    func testTheAppDoesNotWalkFoldersItself() throws {
        let app = try Self.sources("Sources/MacLeanApp")
        var walks: [String] = []
        for source in app {
            for (number, line) in source.lines.enumerated() {
                for call in [".enumerator(", "fts_open", "opendir(", "getattrlistbulk", "subpathsOfDirectory", "nftw("] where line.contains(call) {
                    walks.append("\(source.path):\(number + 1): \(call)")
                }
            }
        }
        // The one walk left reads the resources of a System Settings pane to
        // find where a link into it may point; it measures nothing.
        XCTAssertEqual(walks.map { $0.components(separatedBy: ":").first ?? "" }, ["Sources/MacLeanApp/Foundation/SystemSettings.swift"], "\(walks)")
    }
}
