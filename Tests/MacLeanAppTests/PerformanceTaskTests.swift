@testable import MacLeanApp
import XCTest

final class PerformanceTaskTests: XCTestCase {
    func testDNSFlushAsksForAdministratorUpFront() {
        let task = PerformanceTask.flushDNS
        XCTAssertTrue(task.needsAdmin, "only root may signal mDNSResponder, so a user run always failed")
        guard case .admin(let command) = task.kind else { return XCTFail("DNS flush must run as administrator") }
        XCTAssertTrue(command.hasSuffix(" performance --flush-dns --yes"), command)
        XCTAssertFalse(task.executable.hasPrefix("'"), "the quoted engine path is unquoted for the availability check")
    }

    func testPermissionFailureTurnsRunIntoRunAsAdministrator() {
        let done = Date()
        var run = PerformanceTaskRun(startedAt: done, finishedAt: done, output: "lsregister: Operation not permitted\n", status: 1, admin: false)
        XCTAssertTrue(PerformanceStore.failedForPermission(run))

        run.status = 0
        XCTAssertFalse(PerformanceStore.failedForPermission(run), "a run that succeeded is left alone")

        run.status = 1
        run.output = "lsregister: some other failure"
        XCTAssertFalse(PerformanceStore.failedForPermission(run), "only permission failures offer administrator")

        run.output = "Operation not permitted"
        run.admin = true
        XCTAssertFalse(PerformanceStore.failedForPermission(run), "a run already made as administrator is not offered again")

        XCTAssertFalse(PerformanceStore.failedForPermission(PerformanceTaskRun(startedAt: done, output: "Permission denied", admin: false)),
                       "a run still going is not judged")
    }
}
