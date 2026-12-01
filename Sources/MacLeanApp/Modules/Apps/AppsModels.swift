import AppKit
import Foundation
import MacLeanCore

struct AppsApp: Identifiable, Hashable, Sendable {
    var name: String
    var path: String
    var bundleID: String?
    var version: String?
    var bytes: Int64
    var lastUsed: Date?
    var added: Date?
    var modified: Date?
    var isAppStore: Bool
    var inUserFolder: Bool
    var executable: String?

    var id: String { path }

    var vendor: String { AppsScan.vendor(of: bundleID) }

    var appInfo: AppInfo {
        AppInfo(name: name, path: path, bundleID: bundleID, version: version, bytes: bytes)
    }

    var sourceTitle: String { isAppStore ? "App Store" : "Other source" }

    var daysSinceUse: Int? {
        guard let lastUsed else { return nil }
        return max(0, Int(Date().timeIntervalSince(lastUsed) / 86_400))
    }
}

struct AppsPart: Identifiable, Hashable, Sendable {
    var name: String
    var path: String
    var bytes: Int64
    var files: Int
    var id: String { path }
}

struct AppsBundleInfo: Sendable {
    var build: String?
    var minimumOS: String?
    var category: String?
    var copyright: String?
    var executablePath: String?
    var executableBytes: Int64 = 0
    var architectures: [String] = []
    var hasReceipt = false
    var signatureLines: [(String, String)] = []
    var authorities: [String] = []
    var teamID: String?
    var signingIdentifier: String?
    var hardenedRuntime = false
    var signed = false
    var signatureError: String?
    var gatekeeper: String = ""
    var gatekeeperAccepted = false
    var sandboxed = false
    var entitlementKeys: [String] = []
    var parts: [AppsPart] = []
    var localizations: [String] = []
    var plugins: [AppsPart] = []
    var loginHelpers: [String] = []
    var created: Date?
    var modified: Date?
    var files = 0
}

struct AppsLeftoverClean: Sendable {
    let date: Date
    let title: String
    let apps: [String]
    let removed: [Artifact]
    let summary: RemovalSummary
}

struct AppsExtension: Identifiable, Hashable, Sendable {
    var path: String
    var name: String
    var kind: String
    var isSystem: Bool
    var bytes: Int64
    var files: Int
    var bundleID: String?
    var version: String?
    var modified: Date?
    var id: String { path }
    var scopeTitle: String { isSystem ? "All users" : "This user" }
}

struct AppsRunning: Identifiable, Hashable {
    var pid: Int32
    var name: String
    var bundleID: String?
    var path: String?
    var isActive: Bool
    var isHidden: Bool
    var isRegular: Bool
    var launched: Date?
    var arch: String
    var memory: Int64
    var cpu: Double
    var id: Int32 { pid }
}

/// What a running app is using now.
struct AppsFigures: Equatable {
    var memory: Int64 = 0
    /// Per cent of one core since the reading before.
    var cpu: Double = 0
}

/// What the running apps add up to: the ones with a Dock icon, apart from the count of the rest.
struct AppsRunningTotals: Equatable {
    var regular = 0
    var background = 0
    var memory: Int64 = 0
    var cpu = 0.0
    var intel = 0
    /// What the largest of them uses: the full length of a memory bar.
    var peakMemory: Int64 = 0

    init() {}

    init(_ apps: [AppsRunning]) {
        for app in apps {
            if app.arch == "x86_64" { intel += 1 }
            guard app.isRegular else {
                background += 1
                continue
            }
            regular += 1
            memory += app.memory
            cpu += app.cpu
            peakMemory = max(peakMemory, app.memory)
        }
    }
}

/// What the kernel says a process of this user's is using.
enum AppsProbe {
    /// Resident memory, and the processor time used so far in the kernel's
    /// own ticks. Nil for a process that has gone or belongs to someone else.
    static func usage(_ pid: Int32) -> (resident: Int64, cpu: UInt64)? {
        var task = proc_taskinfo()
        let size = Int32(MemoryLayout<proc_taskinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTASKINFO, 0, &task, size) == size else { return nil }
        return (Int64(task.pti_resident_size), task.pti_total_user &+ task.pti_total_system)
    }

    /// Per cent of one core used between two readings. The processor time
    /// and the clock (`mach_absolute_time`) are in the same ticks, so they
    /// are compared as they are.
    static func percent(cpu: UInt64, since before: UInt64, at now: UInt64, from then: UInt64) -> Double {
        guard now > then, cpu >= before else { return 0 }
        return Double(cpu - before) / Double(now - then) * 100
    }
}

struct AppsUninstallOutcome {
    var appName: String
    var appPath: String
    var title: String
    var date = Date()
    var summary: RemovalSummary
    var removedPaths: [String]
    var adminEligible: [String]
    var adminOutput: String?
    /// Whether removals were deleting (Settings → General) when this ran.
    var permanent = RemovalPreference.permanent
}

struct AppsLaunchMatch: Identifiable, Hashable, Sendable {
    var item: StartupItem
    var appPath: String?
    var appName: String?
    var id: String { item.path }
}

final class AppsBox<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var storage: Value

    init(_ value: Value) { storage = value }

    func mutate(_ body: (inout Value) -> Void) {
        lock.lock()
        body(&storage)
        lock.unlock()
    }

    var value: Value {
        lock.lock()
        defer { lock.unlock() }
        return storage
    }
}
