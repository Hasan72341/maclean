import Foundation
import MacLeanCore

/// Touch ID for administrator actions.
///
/// macOS only offers biometrics to `sudo` through `pam_tid.so`, so enabling
/// this writes `/etc/pam.d/sudo_local` with the same engine command the CLI
/// uses. The administrator bridge then runs commands through `sudo -A`: when
/// the fingerprint (or the sudo timestamp) authorises, no password sheet
/// appears; when Touch ID is off, the shared password grant is used instead.
enum TouchIDAdmin {
    static let supported: Bool = {
        let bio = ProcessRunner.run("/usr/bin/bioutil", ["-r"], timeout: 5)
        if bio.status == 0, bio.stdout.contains("Touch ID") {
            return true
        }
        let arch = ProcessRunner.run("/usr/bin/uname", ["-m"], timeout: 5)
        return arch.status == 0
            && arch.stdout.trimmingCharacters(in: .whitespacesAndNewlines) == "arm64"
    }()

    static var enabled: Bool {
        guard let content = try? String(
            contentsOfFile: "/etc/pam.d/sudo_local",
            encoding: .utf8
        ) else { return false }
        return content.split(separator: "\n").contains { line in
            guard let range = line.range(of: "pam_tid.so") else { return false }
            return !line[..<range.lowerBound].contains("#")
        }
    }

    static func set(_ enable: Bool) async -> ProcessResult {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let result: ProcessResult
                do {
                    let binary = try RustBackend.binaryPath()
                    result = AdminRunner.run(
                        binary: binary.path,
                        arguments: ["touchid", enable ? "enable" : "disable", "--yes"],
                        stdin: Data(),
                        timeout: 120
                    )
                } catch {
                    result = ProcessResult(
                        status: -1,
                        stdout: "",
                        stderr: error.localizedDescription,
                        timedOut: false
                    )
                }
                continuation.resume(returning: result)
            }
        }
    }
}
