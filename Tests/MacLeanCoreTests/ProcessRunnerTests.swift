import Foundation
import XCTest

@testable import MacLeanCore

final class ProcessRunnerTests: XCTestCase {
    private final class Count: @unchecked Sendable {
        private let lock = NSLock()
        private var count = 0
        func add() { lock.lock(); count += 1; lock.unlock() }
        var value: Int { lock.lock(); defer { lock.unlock() }; return count }
    }

    /// More tools waited for at once than the task pool has threads. Seeing a
    /// tool end must not need a thread the system hands out: with every pool
    /// thread waiting, that thread may never come, and a tool that ended at
    /// once is reported as having taken too long.
    func testToolsWaitedForFromEveryPoolThreadAtOnceAreAllSeenToEnd() {
        let count = ProcessInfo.processInfo.activeProcessorCount * 3
        for round in 1...4 {
            let late = Count()
            let wrong = Count()
            let all = expectation(description: "every tool returned")
            all.expectedFulfillmentCount = count
            for _ in 0..<count {
                Task.detached(priority: .userInitiated) {
                    let result = ProcessRunner.run("/bin/echo", ["hello"], timeout: 4)
                    if result.timedOut { late.add() }
                    if result.status != 0 || result.stdout != "hello\n" { wrong.add() }
                    all.fulfill()
                }
            }
            wait(for: [all], timeout: 60)
            XCTAssertEqual(late.value, 0, "round \(round): tools not seen to end in time")
            XCTAssertEqual(wrong.value, 0, "round \(round): tools with the wrong answer")
            if late.value + wrong.value > 0 { break }
        }
    }

    func testWhatAToolPrintsAndHowItEndedAreReported() {
        let mixed = ProcessRunner.run("/bin/sh", ["-c", "printf out; printf err >&2; exit 3"])
        XCTAssertEqual(mixed.status, 3)
        XCTAssertEqual(mixed.stdout, "out")
        XCTAssertEqual(mixed.stderr, "err")
        XCTAssertFalse(mixed.timedOut)

        let missing = ProcessRunner.run("/no/such/tool", [])
        XCTAssertEqual(missing.status, -1)
        XCTAssertFalse(missing.stderr.isEmpty)
        XCTAssertFalse(missing.timedOut)

        // Far more than a pipe holds.
        let large = ProcessRunner.run("/bin/sh", ["-c", "head -c 300000 /dev/zero | tr '\\0' a"])
        XCTAssertEqual(large.status, 0)
        XCTAssertEqual(large.stdout.utf8.count, 300_000)

        // The tool sees this process's environment as it is now and starts
        // where this process is.
        setenv("MACLEAN_RUNNER_PROBE", "seen", 1)
        defer { unsetenv("MACLEAN_RUNNER_PROBE") }
        XCTAssertEqual(ProcessRunner.run("/bin/sh", ["-c", "printf %s \"$MACLEAN_RUNNER_PROBE\""]).stdout, "seen")
        XCTAssertEqual(ProcessRunner.run("/bin/pwd", []).stdout, FileManager.default.currentDirectoryPath + "\n")

        // Ended by a signal: the signal's number.
        XCTAssertEqual(ProcessRunner.run("/bin/sh", ["-c", "kill -KILL $$"]).status, SIGKILL)
    }

    func testAToolThatTakesTooLongIsEndedAndSaysSo() {
        var began = Date()
        let slow = ProcessRunner.run("/bin/sleep", ["20"], timeout: 0.3)
        XCTAssertTrue(slow.timedOut)
        XCTAssertEqual(slow.status, SIGTERM, "ended when asked to")
        XCTAssertLessThan(Date().timeIntervalSince(began), 2)

        // One that does not end when asked is not waited for much longer.
        began = Date()
        let stubborn = ProcessRunner.run("/bin/sh", ["-c", "trap '' TERM; sleep 6; exit 0"], timeout: 0.3)
        XCTAssertTrue(stubborn.timedOut)
        XCTAssertEqual(stubborn.status, -1)
        XCTAssertLessThan(Date().timeIntervalSince(began), 4)
    }

    /// Many runs leave no open files and no ended tools uncollected.
    func testRunsLeaveNothingBehind() throws {
        let before = try FileManager.default.contentsOfDirectory(atPath: "/dev/fd").count
        for _ in 0..<60 { XCTAssertEqual(ProcessRunner.run("/usr/bin/true", []).status, 0) }
        for _ in 0..<20 { XCTAssertEqual(ProcessRunner.run("/no/such/tool", []).status, -1) }
        let after = try FileManager.default.contentsOfDirectory(atPath: "/dev/fd").count
        XCTAssertLessThan(after, before + 20, "open files before \(before), after \(after)")

        let output = ProcessRunner.run("/bin/ps", ["-axo", "ppid=,stat="]).stdout
        var zombieChildren = 0
        for line in output.split(separator: "\n") {
            let fields = line.split(separator: " ")
            if fields.count == 2, let parent = Int32(fields[0]), parent == getpid(), fields[1].hasPrefix("Z") {
                zombieChildren += 1
            }
        }
        XCTAssertEqual(zombieChildren, 0, "ended tools not collected")
    }
}
