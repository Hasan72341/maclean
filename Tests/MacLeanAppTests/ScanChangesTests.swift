import XCTest
@testable import MacLeanApp
@testable import MacLeanCore

final class ScanChangesTests: XCTestCase {
    private func size(_ megabytes: Int64, _ category: JunkCategory = .dev, partial: Bool = false) -> RuleSize {
        RuleSize(title: "Rule", category: category, bytes: megabytes * 1_000_000, partial: partial)
    }

    private func scan(
        _ minutes: Double, _ sizes: [String: RuleSize]?, left: [String: RuleSize]? = nil,
        categories: [JunkCategory] = JunkCategory.allCases, minBytes: Int64 = 0
    ) -> CleanupScanRecord {
        CleanupScanRecord(
            date: Date(timeIntervalSince1970: minutes * 60), duration: 1, items: 1, files: 1, bytes: 1, recommendedBytes: 1,
            scope: sizes == nil ? nil : ScanScope(categories: categories, minBytes: minBytes, largeBytes: 1), sizes: sizes, left: left
        )
    }

    func testGrowthComesFirstThenWhatWent() throws {
        let old = scan(1, ["a": size(100), "b": size(50), "gone": size(900), "same": size(7)])
        let new = scan(2, ["a": size(130), "b": size(250), "new": size(40), "same": size(7)])
        let changes = try XCTUnwrap(ScanChanges(from: old, to: new))
        XCTAssertEqual(changes.rows.map(\.ruleID), ["b", "new", "a", "gone"])
        XCTAssertEqual(changes.grown, 270_000_000)
        XCTAssertEqual(changes.gone, 900_000_000)
        XCTAssertEqual(changes.rows.last?.now, 0)
    }

    /// A category that was switched off in one scan did not grow or shrink.
    func testOnlyWhatBothScansLookedForIsCompared() throws {
        let old = scan(1, ["a": size(100)], categories: [.dev])
        let new = scan(2, ["a": size(100), "ai": size(5_000, .ai)], categories: [.dev, .ai])
        XCTAssertEqual(try XCTUnwrap(ScanChanges(from: old, to: new)).rows, [])
        XCTAssertNil(ScanChanges(from: scan(1, [:], minBytes: 9), to: new), "other limits find other things")
        XCTAssertNil(ScanChanges(from: scan(1, nil), to: new), "a scan from an older version")
    }

    func testAHalfMeasuredRuleIsLeftOut() throws {
        let changes = ScanChanges(from: scan(1, ["a": size(10, partial: true)]), to: scan(2, ["a": size(900)]))
        XCTAssertEqual(try XCTUnwrap(changes).rows, [])
    }

    /// After a cleanup the next scan is held against what the cleanup left.
    func testWhatCameBackIsMeasuredFromTheCleanup() throws {
        let old = scan(1, ["a": size(900)], left: [:])
        let changes = try XCTUnwrap(ScanChanges(from: old, to: scan(2, ["a": size(300)])))
        XCTAssertEqual(changes.grown, 300_000_000)
        XCTAssertEqual(changes.gone, 0)
    }

    func testScansWithTheSameResultAreOneChoice() {
        let log = [scan(5, ["a": size(20)]), scan(4, ["a": size(20)]), scan(3, ["a": size(10)]), scan(2, ["a": size(10)]), scan(1, nil)]
        let baselines = ScanChanges.baselines(in: log)
        XCTAssertEqual(baselines.map(\.id), [log[1].id, log[3].id])
        XCTAssertEqual(ScanChanges.usual(baselines, newest: log[0])?.id, log[3].id, "the last one that differs")
    }

    func testALogFromAnOlderVersionStillOpens() throws {
        let json = #"[{"id":"\#(UUID().uuidString)","date":"2026-12-01T10:00:00Z","duration":3,"items":2,"files":4,"bytes":9,"recommendedBytes":5}]"#
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let log = try decoder.decode([CleanupScanRecord].self, from: Data(json.utf8))
        XCTAssertEqual(log.first?.found, 9)
        XCTAssertNil(log.first?.sizes)
    }
}
