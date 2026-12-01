import XCTest

@testable import MacLeanApp

final class TranslationsTests: XCTestCase {
    func testReportDecodesTheEngineOutput() throws {
        let json = """
        {"languages":["en"],"bytes":20766720,"adminBytes":1400000,"apps":[
          {"path":"/Applications/TeX/TeXShop.app","name":"TeXShop","bundleId":"TeXShop",
           "kept":["Base.lproj","en.lproj"],
           "removable":[{"path":"/Applications/TeX/TeXShop.app/Contents/Resources/fr.lproj","language":"fr","bytes":1900000}],
           "bytes":20766720,"status":"ready","reason":null},
          {"path":"/Applications/TeX/BibDesk.app","name":"BibDesk","bundleId":"edu.ucsd.cs.mmccrack.bibdesk",
           "kept":["en.lproj"],"removable":[],"bytes":1400000,"status":"needsAdmin","reason":"Owned by another user"},
          {"path":"/Applications/WhatsApp.app","name":"WhatsApp","bundleId":"net.whatsapp.WhatsApp",
           "kept":["en.lproj"],"removable":[],"bytes":53300000,"status":"appStore","reason":"Mac App Store app"}
        ]}
        """
        let report = try JSONDecoder().decode(TranslationReport.self, from: Data(json.utf8))
        XCTAssertEqual(report.apps.map(\.canRemove), [true, true, false])
        XCTAssertTrue(report.apps[1].needsAdmin)
        XCTAssertEqual(report.apps[0].removable.first?.language, "fr")
    }

    func testPartialResultKeepsTheMovesForUndo() throws {
        let json = """
        {"planned":[],"removed":["/A.app/Contents/Resources/fr.lproj"],"resigned":["/A.app"],
         "moves":[{"from":"/A.app/Contents/Resources/fr.lproj","to":"/Users/u/.Trash/A translations/fr.lproj"}],
         "bytes":4096,"failed":[{"path":"/B.app","reason":"Quit B first."}]}
        """
        var combined = TranslationResult()
        combined.merge(try JSONDecoder().decode(TranslationResult.self, from: Data(json.utf8)))
        XCTAssertEqual(combined.moves.count, 1)
        XCTAssertEqual(combined.failed.first?.reason, "Quit B first.")
        XCTAssertEqual(combined.bytes, 4096)
    }

    func testCommandsNameEachAppAndAlwaysConfirm() {
        let args = RustBackend.translationArguments(apps: ["/Applications/A b.app", "/Applications/C.app"])
        XCTAssertEqual(args, ["system", "--translations", "--app", "/Applications/A b.app", "--app", "/Applications/C.app", "--apply", "--yes", "--json"])
        let restore = RustBackend.restoreArguments(movesFile: URL(fileURLWithPath: "/tmp/m.json"))
        XCTAssertEqual(restore, ["system", "--translations", "--restore", "--moves-file", "/tmp/m.json", "--apply", "--yes", "--json"])
    }
}
