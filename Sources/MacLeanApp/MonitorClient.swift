import Darwin
import Foundation
import MacLeanCore
import XPC

/// The app's side of the realtime agent. The agent is the Rust `maclean-monitor`
/// process that launchd starts for the `xyz.nyora.maclean.monitor` Mach service;
/// this client speaks to it with Apple's libxpc directly. Each request is JSON
/// in the message's `"request"` string and each answer is JSON in `"response"`.
@MainActor
final class MonitorClient: ObservableObject {
    @Published private(set) var status: MonitorStatus?
    @Published private(set) var alerts: [MonitorAlert] = []
    @Published private(set) var agentInstalled = false
    @Published var message: String?
    @Published var errorMessage: String?

    private var connection: xpc_connection_t?
    private static let replies = DispatchQueue(label: "com.maclean.monitor-replies", qos: .utility)

    init() {
        agentInstalled = FileManager.default.fileExists(atPath: Self.agentPlistURL.path)
        connect()
    }

    static var agentPlistURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/LaunchAgents/\(MonitorDefaults.launchAgentLabel).plist")
    }

    func connect() {
        if connection != nil { return }
        let connection = xpc_connection_create_mach_service(MonitorDefaults.machServiceName, nil, 0)
        xpc_connection_set_event_handler(connection) { [weak self] event in
            guard xpc_get_type(event) == XPC_TYPE_ERROR else { return }
            Task { @MainActor in
                guard let self, self.connection != nil else { return }
                self.connection = nil
                self.set(\.errorMessage, "The background monitor is not reachable.")
            }
        }
        // Install before resuming: an immediate error must find the connection
        // here, or a dead one would be kept and never replaced.
        self.connection = connection
        xpc_connection_resume(connection)
    }

    // MARK: - Answers

    private struct Answer: Sendable {
        let ok: Bool
        let data: Data?
        let error: String?
    }

    private func request(
        _ body: [String: Any],
        completion: @escaping @Sendable (Answer) -> Void
    ) {
        // The agent may have started after the app did, or been reinstalled;
        // connect again rather than staying silent once a connection failed.
        connect()
        guard let connection else { return }
        guard let encoded = try? JSONSerialization.data(withJSONObject: body),
              let text = String(data: encoded, encoding: .utf8)
        else { return }
        let message = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_string(message, "request", text)
        xpc_connection_send_message_with_reply(connection, message, Self.replies) { reply in
            completion(Self.answer(from: reply))
        }
    }

    nonisolated private static func answer(from reply: xpc_object_t) -> Answer {
        if xpc_get_type(reply) == XPC_TYPE_ERROR {
            return Answer(ok: false, data: nil, error: "The background monitor is not running.")
        }
        guard let pointer = xpc_dictionary_get_string(reply, "response") else {
            return Answer(ok: false, data: nil, error: "The monitor sent no answer.")
        }
        let raw = String(cString: pointer)
        guard let encoded = raw.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: encoded) as? [String: Any]
        else {
            return Answer(ok: false, data: nil, error: "The monitor's answer could not be read.")
        }
        let ok = object["ok"] as? Bool ?? false
        let error = object["error"] as? String
        var payload: Data?
        if let value = object["data"] {
            if JSONSerialization.isValidJSONObject(value) {
                payload = try? JSONSerialization.data(withJSONObject: value)
            } else if let text = value as? String {
                payload = try? JSONEncoder().encode(text)
            }
        }
        return Answer(ok: ok, data: payload, error: error)
    }

    nonisolated private static func makeDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            let text = try container.decode(String.self)
            let formatter = ISO8601DateFormatter()
            if let date = formatter.date(from: text) { return date }
            formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            if let date = formatter.date(from: text) { return date }
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Unrecognised date \(text)")
        }
        return decoder
    }

    nonisolated private static func decode<T: Decodable>(_ type: T.Type, from data: Data?) -> T? {
        guard let data else { return nil }
        return try? makeDecoder().decode(T.self, from: data)
    }

    /// Stores an answer from the agent, announcing it only when it differs
    /// from the last one. The agent is asked every few seconds for as long as
    /// the app runs and nearly always answers what it answered before.
    private func set<Value: Equatable>(_ path: ReferenceWritableKeyPath<MonitorClient, Value>, _ value: Value) {
        if self[keyPath: path] != value { self[keyPath: path] = value }
    }

    // MARK: - Commands

    func refresh() {
        request(["command": "status"]) { [weak self] answer in
            let status = answer.ok ? Self.decode(MonitorStatus.self, from: answer.data) : nil
            Task { @MainActor in
                guard let self else { return }
                if let status {
                    self.set(\.status, status)
                    self.set(\.errorMessage, status.error)
                } else {
                    self.set(\.errorMessage, answer.error ?? "The background monitor is not running.")
                }
            }
        }
        request(["command": "alerts"]) { [weak self] answer in
            guard answer.ok, let alerts = Self.decode([MonitorAlert].self, from: answer.data) else { return }
            Task { @MainActor in self?.set(\.alerts, alerts) }
        }
    }

    func start() {
        request(["command": "start"]) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if answer.ok {
                    self.message = Self.decode(String.self, from: answer.data) ?? "Monitoring started."
                } else {
                    self.errorMessage = answer.error
                }
                self.refresh()
            }
        }
    }

    func stop() {
        request(["command": "stop"]) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if answer.ok {
                    self.message = Self.decode(String.self, from: answer.data) ?? "Monitoring stopped."
                } else {
                    self.errorMessage = answer.error
                }
                self.refresh()
            }
        }
    }

    func clearAlerts() {
        request(["command": "clearAlerts"]) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if answer.ok, let alerts = Self.decode([MonitorAlert].self, from: answer.data) {
                    self.set(\.alerts, alerts)
                }
                self.refresh()
            }
        }
    }

    /// Opt-in Trash watching for the Sentinel. It is independent of the
    /// malware scanner, so it also works while monitoring is stopped.
    func setSentinel(_ enabled: Bool) {
        request(["command": "setSentinel", "sentinel": enabled]) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if !answer.ok {
                    self.errorMessage = answer.error
                }
                self.refresh()
            }
        }
    }

    func scanWatched() {
        guard let paths = status?.watchedPaths, !paths.isEmpty else { return }
        request(["command": "scan", "paths": paths]) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if answer.ok, let alerts = Self.decode([MonitorAlert].self, from: answer.data) {
                    self.set(\.alerts, alerts)
                }
                self.refresh()
            }
        }
    }

    func quarantine(_ alert: MonitorAlert) {
        let title = alert.title
        request(
            ["command": "quarantine", "path": alert.path, "reason": "Realtime alert: \(title)"]
        ) { [weak self] answer in
            Task { @MainActor in
                guard let self else { return }
                if answer.ok {
                    self.message = "Quarantined \(title)."
                    self.refresh()
                } else {
                    self.errorMessage = answer.error ?? "Could not quarantine \(title)."
                }
            }
        }
    }

    // MARK: - Agent lifecycle

    func installAgent() async {
        guard let monitor = locateMonitorBinary() else {
            errorMessage = "Part of MacLean is missing. Please install it again."
            return
        }
        do {
            try writeAgentPlist(monitor: monitor)
            agentInstalled = true
            let uid = getuid()
            let label = MonitorDefaults.launchAgentLabel
            let plist = Self.agentPlistURL.path
            let bootstrap = await Task.detached {
                _ = ProcessRunner.run(
                    "/bin/launchctl",
                    ["bootout", "gui/\(uid)/\(label)"],
                    timeout: 15
                )
                return ProcessRunner.run(
                    "/bin/launchctl",
                    ["bootstrap", "gui/\(uid)", plist],
                    timeout: 15
                )
            }.value
            guard bootstrap.status == 0 else {
                errorMessage = "Real-time protection could not start. Please try again."
                return
            }
            _ = await Task.detached {
                ProcessRunner.run(
                    "/bin/launchctl",
                    ["kickstart", "-k", "gui/\(uid)/\(label)"],
                    timeout: 15
                )
            }.value
            message = "Monitoring agent installed."
            disconnect()
            try? await Task.sleep(for: .milliseconds(300))
            connect()
            refresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func disconnect() {
        let existing = connection
        connection = nil
        if let existing { xpc_connection_cancel(existing) }
    }

    private func locateMonitorBinary() -> String? {
        var candidates: [URL] = []
        if let executable = Bundle.main.executableURL {
            candidates.append(executable.deletingLastPathComponent().appendingPathComponent("maclean-monitor"))
        }
        let working = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        candidates.append(working.appendingPathComponent(".build/release/maclean-monitor"))
        candidates.append(working.appendingPathComponent(".build/debug/maclean-monitor"))
        return candidates.first {
            FileManager.default.isExecutableFile(atPath: $0.path)
        }?.path
    }

    private func writeAgentPlist(monitor: String) throws {
        let logs = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs", isDirectory: true)
        try FileManager.default.createDirectory(at: logs, withIntermediateDirectories: true)

        let plist: [String: Any] = [
            "Label": MonitorDefaults.launchAgentLabel,
            "ProgramArguments": [monitor, "--corpus", MonitorDefaults.corpusURL],
            "MachServices": [MonitorDefaults.machServiceName: true],
            "RunAtLoad": true,
            "KeepAlive": true,
            "StandardOutPath": logs.appendingPathComponent("MacLeanMonitor.out").path,
            "StandardErrorPath": logs.appendingPathComponent("MacLeanMonitor.err").path,
        ]
        let data = try PropertyListSerialization.data(
            fromPropertyList: plist,
            format: .xml,
            options: 0
        )
        try FileManager.default.createDirectory(
            at: Self.agentPlistURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try data.write(to: Self.agentPlistURL, options: [.atomic])
    }
}
