import Darwin
import Foundation
import MacLeanCore

/// Every administrator command goes through one AuthorisationRef held by the
/// Rust `maclean-admin` library. macOS asks for the password on the first
/// action and reuses the grant for every later one, so the sheet appears once
/// per app run. The library is loaded at runtime rather than linked, so the
/// Swift build doesn't depend on the Rust build step.
enum AdminRunner {
    /// errAuthorizationCanceled from Security.framework.
    static let cancelledStatus: Int32 = -60005

    private final class Library: @unchecked Sendable {
        typealias Run = @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?, Int32) -> Int32
        typealias Forget = @convention(c) () -> Void

        let handle: UnsafeMutableRawPointer
        let run: Run
        let forget: Forget

        init?(url: URL) {
            guard let handle = dlopen(url.path, RTLD_NOW) else { return nil }
            guard let run = dlsym(handle, "maclean_admin_run"),
                  let forget = dlsym(handle, "maclean_admin_forget") else {
                dlclose(handle)
                return nil
            }
            self.handle = handle
            self.run = unsafeBitCast(run, to: Run.self)
            self.forget = unsafeBitCast(forget, to: Forget.self)
        }

        deinit { dlclose(handle) }
    }

    private static let library: Library? = {
        for url in candidates() where FileManager.default.fileExists(atPath: url.path) {
            if let library = Library(url: url) { return library }
        }
        return nil
    }()

    static func run(_ command: String, timeout: TimeInterval) -> ProcessResult {
        guard let library else {
            return ProcessResult(
                status: -5,
                stdout: "",
                stderr: "The administrator helper is missing from the app.",
                timedOut: false
            )
        }
        let token = UUID().uuidString
        let stdoutURL = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-admin-\(token).out")
        let stderrURL = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-admin-\(token).err")
        let wrapped = "{ \(command)\n} 2>\(shellQuote(stderrURL.path)); printf '\\n__MACLEAN_EXIT__%s\\n' \"$?\""
        let seconds = Int32(min(max(timeout, 1), 86_400))
        let code: Int32 = wrapped.withCString { commandPointer in
            stdoutURL.path.withCString { outputPointer in
                library.run(commandPointer, outputPointer, seconds)
            }
        }
        let stdout = (try? String(contentsOf: stdoutURL, encoding: .utf8)) ?? ""
        let stderr = (try? String(contentsOf: stderrURL, encoding: .utf8)) ?? ""
        try? FileManager.default.removeItem(at: stdoutURL)
        try? FileManager.default.removeItem(at: stderrURL)

        guard code == 0 else {
            let message: String
            switch code {
            case -4: message = "The administrator command timed out."
            case -3: message = "The administrator command's output could not be written."
            case -2: message = "The administrator command could not be started."
            case -5: message = "The administrator helper is missing from the app."
            case -60005: message = "Administrator authorisation was cancelled."
            case -60006: message = "Administrator authorisation was denied."
            default: message = "Administrator authorisation failed (status \(code))."
            }
            return ProcessResult(status: code, stdout: stdout, stderr: stderr.isEmpty ? message : stderr, timedOut: code == -4)
        }

        var body = stdout
        var status: Int32 = 0
        if let range = stdout.range(of: "__MACLEAN_EXIT__", options: .backwards) {
            body = String(stdout[..<range.lowerBound])
            let tail = stdout[range.upperBound...]
            status = Int32(tail.prefix { $0.isNumber }) ?? 0
        }
        if body.hasSuffix("\n") { body.removeLast() }
        return ProcessResult(status: status, stdout: body, stderr: stderr, timedOut: false)
    }

    /// Runs an executable as root with stdin from `stdin`. Used for the engine's
    /// rescue pass so it does not start its own password prompt.
    static func run(binary: String, arguments: [String], stdin: Data, timeout: TimeInterval) -> ProcessResult {
        let inputURL = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-admin-\(UUID().uuidString).in")
        try? stdin.write(to: inputURL)
        defer { try? FileManager.default.removeItem(at: inputURL) }
        let command = ([binary] + arguments).map(shellQuote).joined(separator: " ") + " < " + shellQuote(inputURL.path)
        return run(command, timeout: timeout)
    }

    /// Forgets the grant; the next administrator action asks again.
    static func forget() { library?.forget() }

    private static func candidates() -> [URL] {
        var urls: [URL] = []
        if let override = ProcessInfo.processInfo.environment["MACLEAN_ADMIN_LIB"] {
            urls.append(URL(fileURLWithPath: override))
        }
        if let resources = Bundle.main.resourceURL {
            urls.append(resources.appendingPathComponent("bin/libmaclean_admin.dylib"))
            urls.append(resources.appendingPathComponent("libmaclean_admin.dylib"))
        }
        urls.append(Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/bin/libmaclean_admin.dylib"))
        return urls
    }

    private static func shellQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
