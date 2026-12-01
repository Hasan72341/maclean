import Darwin
import Foundation

public struct UniversalThinResult: Codable, Sendable {
    public var planned: [String] = []
    public var thinned: [String] = []
    public var failed: [DeepCleanFailure] = []
    /// Apps that cannot run re-signed, left alone on purpose.
    public var skipped: [DeepCleanFailure] = []
    public var backups: [String] = []

    public init() {}
}

public enum UniversalThinner {
    public static func thin(
        report: ProtectedStoreReport,
        architecture: String,
        apply: Bool,
        resign: Bool = true,
        backupRoot: URL = MonitorDefaults.supportDirectory
            .appendingPathComponent("UniversalBackups", isDirectory: true),
        fileManager: FileManager = .default
    ) -> UniversalThinResult {
        var result = UniversalThinResult()
        for item in report.universalBinaries {
            guard item.archs.count > 1, item.archs.contains(architecture) else {
                continue
            }
            let path = PathCanon.resolve(item.path)
            guard let contentRange = path.range(of: "/Contents/") else {
                result.failed.append(DeepCleanFailure(
                    path: item.path,
                    reason: "not inside an app bundle"
                ))
                continue
            }
            let appPath = String(path[..<contentRange.lowerBound])
            let binary = URL(fileURLWithPath: path)
            guard !isSymbolicLink(path, fileManager: fileManager),
                  let attributes = try? fileManager.attributesOfItem(atPath: path),
                  let mode = attributes[.posixPermissions] as? NSNumber else {
                result.failed.append(DeepCleanFailure(
                    path: item.path,
                    reason: "not a regular writable binary"
                ))
                continue
            }

            result.planned.append(path)
            guard apply else { continue }

            let container = backupRoot.appendingPathComponent(
                UUID().uuidString,
                isDirectory: true
            )
            let backup = container.appendingPathComponent(binary.lastPathComponent)
            let thin = container.appendingPathComponent("thin-\(binary.lastPathComponent)")
            var replaced = false
            do {
                try fileManager.createDirectory(
                    at: container,
                    withIntermediateDirectories: true
                )
                try? fileManager.setAttributes(
                    [.posixPermissions: 0o700],
                    ofItemAtPath: container.path
                )
                try fileManager.copyItem(at: binary, to: backup)
                result.backups.append(backup.path)

                let lipo = ProcessRunner.run(
                    "/usr/bin/lipo",
                    ["-thin", architecture, path, "-output", thin.path],
                    timeout: 60
                )
                guard lipo.status == 0 else {
                    throw ThinnerError("lipo failed: \(lipo.stderr)")
                }
                try replaceBinary(from: thin, to: binary, mode: mode, fileManager: fileManager)
                replaced = true

                if resign {
                    let codesign = ProcessRunner.run(
                        "/usr/bin/codesign",
                        ["--force", "--deep", "--sign", "-", appPath],
                        timeout: 120
                    )
                    guard codesign.status == 0 else {
                        throw ThinnerError("codesign failed: \(codesign.stderr)")
                    }
                }
                result.thinned.append(path)
                try? fileManager.removeItem(at: thin)
            } catch {
                var reason = error.localizedDescription
                if replaced {
                    do {
                        try replaceBinary(from: backup, to: binary, mode: mode, fileManager: fileManager)
                    } catch {
                        reason += "; could not restore the original: \(error.localizedDescription). Backup kept at \(backup.path)"
                    }
                }
                result.failed.append(DeepCleanFailure(
                    path: path,
                    reason: reason
                ))
            }
        }
        return result
    }

    private static func replaceBinary(from source: URL, to binary: URL, mode: NSNumber, fileManager: FileManager) throws {
        let staged = binary.deletingLastPathComponent().appendingPathComponent(".maclean-\(UUID().uuidString)")
        defer { try? fileManager.removeItem(at: staged) }
        try fileManager.copyItem(at: source, to: staged)
        try fileManager.setAttributes([.posixPermissions: mode], ofItemAtPath: staged.path)
        guard Darwin.rename(staged.path, binary.path) == 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
    }

    private static func isSymbolicLink(
        _ path: String,
        fileManager: FileManager
    ) -> Bool {
        guard let attributes = try? fileManager.attributesOfItem(atPath: path) else {
            return true
        }
        return attributes[.type] as? FileAttributeType == .typeSymbolicLink
    }
}

private struct ThinnerError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}
