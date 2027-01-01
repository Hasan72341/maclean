import MacLeanCore
import XCTest
@testable import MacLeanApp

final class ProjectPurgeListTests: XCTestCase {
    private func item(_ path: String, _ bytes: Int64, in root: String, group: String = "Gradle build output") -> Artifact {
        Artifact(path: path, bytes: bytes, files: 1, group: group, detail: "", risk: .safe, autoselect: true, allowedRoot: root, isDirectory: true, modified: nil)
    }

    private var items: [Artifact] {
        [
            item("/nowhere/a/build", 10, in: "/nowhere/a"),
            item("/nowhere/a/target", 30, in: "/nowhere/a", group: "Rust build output"),
            item("/nowhere/b/build", 100, in: "/nowhere/b"),
        ]
    }

    @MainActor
    func testEveryFolderHasOneRowUnderItsProject() {
        let rows = ProjectPurgeList.rows(ProjectPurgeList.group(items, by: .size), opened: ["/nowhere/a", "/nowhere/b"])
        XCTAssertEqual(rows.map(\.id), [
            "project /nowhere/b", "/nowhere/b/build",
            "project /nowhere/a", "/nowhere/a/target", "/nowhere/a/build",
        ])
        XCTAssertEqual(rows.map(\.last), [false, true, false, false, true], "the last row closes the card")
    }

    @MainActor
    func testAFoldedProjectIsOneRowThatClosesItsCard() {
        let rows = ProjectPurgeList.rows(ProjectPurgeList.group(items, by: .name), opened: ["/nowhere/b"])
        XCTAssertEqual(rows.map(\.id), ["project /nowhere/a", "project /nowhere/b", "/nowhere/b/build"])
        XCTAssertEqual(rows.map(\.last), [true, false, true])
    }

    @MainActor
    func testEveryProjectStartsFolded() {
        let rows = ProjectPurgeList.rows(ProjectPurgeList.group(items, by: .size), opened: [])
        XCTAssertEqual(rows.map(\.id), ["project /nowhere/b", "project /nowhere/a"])
        XCTAssertEqual(rows.map(\.last), [true, true])
    }

    @MainActor
    func testTheFilterLooksAtPathsAndKinds() {
        XCTAssertEqual(ProjectPurgeList.filter(items, query: "rust", kind: "All kinds").map(\.path), ["/nowhere/a/target"])
        XCTAssertEqual(ProjectPurgeList.filter(items, query: "/B/", kind: "Gradle build output").map(\.path), ["/nowhere/b/build"])
        XCTAssertEqual(ProjectPurgeList.filter(items, query: "", kind: "Rust build output").count, 1)
    }
}
