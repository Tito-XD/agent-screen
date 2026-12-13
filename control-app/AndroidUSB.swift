import Foundation
import Darwin

enum AndroidUSB {
    private struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static func findADB(root: URL) -> URL? {
        let environment = ProcessInfo.processInfo.environment
        let home = FileManager.default.homeDirectoryForCurrentUser
        var candidates = [
            root.appendingPathComponent("platform-tools/adb"),
            URL(fileURLWithPath: "/opt/homebrew/bin/adb"),
            URL(fileURLWithPath: "/usr/local/bin/adb"),
        ]
        for key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
            if let path = environment[key], !path.isEmpty {
                candidates.append(URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
                    .appendingPathComponent("platform-tools/adb"))
            }
        }
        candidates.append(home.appendingPathComponent("Library/Android/sdk/platform-tools/adb"))
        if let path = environment["ADB"], !path.isEmpty {
            candidates.append(URL(fileURLWithPath: (path as NSString).expandingTildeInPath))
        }
        candidates.append(root.appendingPathComponent("android/.local/platform-tools/adb"))
        return candidates.first { url in
            let resolved = url.resolvingSymlinksInPath()
            return !resolved.path.lowercased().contains("genymotion")
                && FileManager.default.isExecutableFile(atPath: resolved.path)
                && (try? resolved.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true
        }
    }

    static func connect(adb: URL, apk: URL, tokenFile: URL) throws {
        try connect(adb: adb, apk: apk, tokenFile: tokenFile, verifyBridge: { token, timeout in
            try waitForBridge(token: token, port: 18404, timeout: timeout)
        })
    }

    private static func connect(adb: URL, apk: URL, tokenFile: URL,
                                verifyBridge: (String, TimeInterval) throws -> Void) throws {
        guard FileManager.default.isExecutableFile(atPath: adb.path) else {
            throw Failure(message: "找不到可执行的 ADB，请安装 Android Platform Tools。")
        }
        guard (try? apk.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true,
              FileManager.default.isReadableFile(atPath: apk.path) else {
            throw Failure(message: "找不到 Android 安装包，请重新安装 Agent Screen。")
        }
        let readyDeadline = ProcessInfo.processInfo.systemUptime + 3
        let token = try waitForToken(tokenFile, deadline: readyDeadline)
        try verifyBridge(token, max(0, readyDeadline - ProcessInfo.processInfo.systemUptime))
        let listing = try run(adb, ["devices", "-l"], operation: "读取 USB 设备", timeout: 8)
        let serial = try singleUSBDevice(listing)
        let target = ["-s", serial]
        _ = try run(adb, target + ["install", "-r", apk.path], operation: "安装 Android 应用", timeout: 60)
        _ = try run(adb, target + ["reverse", "tcp:18404", "tcp:18404"], operation: "建立 USB 连接", timeout: 8)
        let package = "cafe.tito.agentscreen"
        _ = try run(adb, target + ["shell", "run-as", package, "mkdir", "-p", "files"],
                    operation: "准备配对", timeout: 8)
        let pairing = try JSONSerialization.data(withJSONObject: [
            "endpoint": "http://127.0.0.1:18404", "token": token,
        ])
        // Credentials travel only over stdin into app-private storage. They
        // never appear in process arguments, logs, or shared device storage.
        _ = try run(adb, target + ["shell", "run-as", package, "sh", "-c",
            "'umask 077; cat > files/pairing.tmp && mv files/pairing.tmp files/pairing.json'"],
                    input: pairing, operation: "写入配对信息", timeout: 8)
        let launched = try run(adb, target + ["shell", "am", "start", "-n", package + "/.MainActivity"],
                               operation: "启动 Android 应用", timeout: 8)
        if launched.contains("Error:") || launched.contains("Exception") {
            throw Failure(message: "无法启动掌机上的 Agent Screen，请检查安装状态。")
        }
    }

    private static func readToken(_ url: URL) throws -> String {
        do {
            guard (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else {
                throw Failure(message: "无法读取配对码，请重新启动 Android 连接。")
            }
            let file = try FileHandle(forReadingFrom: url)
            defer { try? file.close() }
            let data = try file.read(upToCount: 513) ?? Data()
            guard data.count <= 512, let text = String(data: data, encoding: .utf8) else {
                throw Failure(message: "配对码无效，请重新启动 Android 连接。")
            }
            let token = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard token.range(of: "^[a-fA-F0-9]{32,128}$", options: .regularExpression) != nil else {
                throw Failure(message: "配对码无效，请重新启动 Android 连接。")
            }
            return token
        } catch let failure as Failure {
            throw failure
        } catch {
            throw Failure(message: "无法读取配对码，请重新启动 Android 连接。")
        }
    }

    private static func waitForToken(_ url: URL, deadline: TimeInterval) throws -> String {
        var lastError: Error = Failure(message: "无法读取配对码，请重新启动 Android 连接。")
        repeat {
            do { return try readToken(url) }
            catch { lastError = error }
            let remaining = deadline - ProcessInfo.processInfo.systemUptime
            if remaining <= 0 { break }
            Thread.sleep(forTimeInterval: min(0.05, remaining))
        } while ProcessInfo.processInfo.systemUptime < deadline
        throw lastError
    }

    private static func singleUSBDevice(_ output: String) throws -> String {
        let devices = output.split(whereSeparator: \.isNewline).compactMap { line -> (String, String)? in
            let fields = line.split(whereSeparator: \.isWhitespace).map(String.init)
            guard fields.count >= 2, fields.contains(where: { $0.hasPrefix("usb:") }) else { return nil }
            return (fields[0], fields[1])
        }
        guard !devices.isEmpty else {
            throw Failure(message: "未发现 USB 掌机，请连接数据线并开启 USB 调试。")
        }
        guard devices.count == 1 else {
            throw Failure(message: "检测到多台 USB 设备，请只保留要连接的掌机。")
        }
        let (serial, state) = devices[0]
        guard state == "device" else {
            if state == "unauthorized" {
                throw Failure(message: "请在掌机上允许这台电脑进行 USB 调试，再重新连接。")
            }
            if state == "authorizing" {
                throw Failure(message: "掌机正在进行 USB 调试授权，请在掌机上确认后重试。")
            }
            if state == "offline" {
                throw Failure(message: "USB 掌机已离线，请重新插拔数据线。")
            }
            throw Failure(message: "USB 掌机尚未就绪，请检查 USB 调试授权。")
        }
        return serial
    }

    private final class NoRedirect: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }

    private final class ProbeResult {
        private let lock = NSLock()
        private var accepted = false
        func set(_ value: Bool) { lock.lock(); accepted = value; lock.unlock() }
        func get() -> Bool { lock.lock(); defer { lock.unlock() }; return accepted }
    }

    private static func waitForBridge(token: String, port: Int, timeout: TimeInterval) throws {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.connectionProxyDictionary = [
            "HTTPEnable": 0, "HTTPSEnable": 0, "SOCKSEnable": 0,
            "ProxyAutoConfigEnable": 0, "ProxyAutoDiscoveryEnable": 0,
        ]
        configuration.httpCookieStorage = nil
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 0.7
        configuration.timeoutIntervalForResource = 0.7
        let session = URLSession(configuration: configuration, delegate: NoRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let deadline = ProcessInfo.processInfo.systemUptime + min(3, max(0, timeout))
        while ProcessInfo.processInfo.systemUptime < deadline {
            var request = URLRequest(url: URL(string: "http://127.0.0.1:\(port)/v1/status")!)
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
            request.cachePolicy = .reloadIgnoringLocalCacheData
            let done = DispatchSemaphore(value: 0)
            let result = ProbeResult()
            let task = session.dataTask(with: request) { _, response, error in
                result.set(error == nil && (response as? HTTPURLResponse)?.statusCode == 200)
                done.signal()
            }
            task.resume()
            let remaining = max(0, deadline - ProcessInfo.processInfo.systemUptime)
            if done.wait(timeout: .now() + min(0.8, remaining)) == .timedOut { task.cancel() }
            if result.get() { return }
            let pause = min(0.05, max(0, deadline - ProcessInfo.processInfo.systemUptime))
            if pause > 0 { Thread.sleep(forTimeInterval: pause) }
        }
        throw Failure(message: "电脑上的 Android 桥尚未就绪，请重新连接。")
    }

    private static func drain(_ handle: FileHandle, into data: inout Data) throws {
        var buffer = [UInt8](repeating: 0, count: 4096)
        // Bound each pass so a noisy child cannot prevent its timeout check.
        for _ in 0..<16 {
            let count = buffer.withUnsafeMutableBytes { bytes in
                Darwin.read(handle.fileDescriptor, bytes.baseAddress, bytes.count)
            }
            if count == 0 { return }
            if count < 0 {
                if errno == EAGAIN || errno == EWOULDBLOCK { return }
                if errno == EINTR { continue }
                throw Failure(message: "无法读取 ADB 结果，请重试。")
            }
            guard data.count + count <= 65536 else {
                throw Failure(message: "ADB 返回内容过长，请检查 Android Platform Tools。")
            }
            data.append(contentsOf: buffer.prefix(count))
        }
    }

    private static func stop(_ process: Process) {
        guard process.isRunning else { return }
        process.terminate()
        let deadline = ProcessInfo.processInfo.systemUptime + 0.25
        while process.isRunning && ProcessInfo.processInfo.systemUptime < deadline {
            Thread.sleep(forTimeInterval: 0.01)
        }
        if process.isRunning { _ = Darwin.kill(process.processIdentifier, SIGKILL) }
    }

    private static func run(_ executable: URL, _ arguments: [String], input: Data? = nil,
                            operation: String, timeout: TimeInterval) throws -> String {
        let process = Process()
        let stdout = Pipe()
        let stderr = Pipe()
        let stdin = Pipe()
        process.executableURL = executable
        process.arguments = arguments
        process.standardOutput = stdout
        process.standardError = stderr
        process.standardInput = input == nil ? FileHandle.nullDevice : stdin
        for pipe in [stdout, stderr] {
            let descriptor = pipe.fileHandleForReading.fileDescriptor
            let flags = fcntl(descriptor, F_GETFL)
            guard flags >= 0, fcntl(descriptor, F_SETFL, flags | O_NONBLOCK) >= 0 else {
                throw Failure(message: "无法准备 ADB 连接，请重试。")
            }
        }
        guard fcntl(stdin.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) >= 0 else {
            throw Failure(message: "无法准备配对信息，请重试。")
        }
        defer {
            stop(process)
            for handle in [stdout.fileHandleForReading, stdout.fileHandleForWriting,
                           stderr.fileHandleForReading, stderr.fileHandleForWriting,
                           stdin.fileHandleForReading, stdin.fileHandleForWriting] {
                try? handle.close()
            }
        }
        do { try process.run() }
        catch { throw Failure(message: "无法启动 ADB，请检查 Android Platform Tools。") }
        if let input = input {
            // The sole input is a bounded pairing JSON, smaller than a pipe buffer.
            guard input.count <= 4096 else { throw Failure(message: "配对信息无效。") }
            do { try stdin.fileHandleForWriting.write(contentsOf: input) }
            catch { throw Failure(message: "无法写入配对信息，请重新连接掌机。") }
        }
        try? stdin.fileHandleForWriting.close()
        var output = Data()
        var errors = Data()
        let deadline = ProcessInfo.processInfo.systemUptime + timeout
        while process.isRunning {
            try drain(stdout.fileHandleForReading, into: &output)
            try drain(stderr.fileHandleForReading, into: &errors)
            guard ProcessInfo.processInfo.systemUptime < deadline else {
                throw Failure(message: "\(operation)超时，请检查 USB 连接后重试。")
            }
            Thread.sleep(forTimeInterval: 0.01)
        }
        try drain(stdout.fileHandleForReading, into: &output)
        try drain(stderr.fileHandleForReading, into: &errors)
        guard process.terminationReason == .exit, process.terminationStatus == 0 else {
            throw Failure(message: "\(operation)失败，请检查 USB 连接和调试授权。")
        }
        // stderr is intentionally never exposed: adb may include private paths,
        // device identifiers, or remote output in an error message.
        return String(decoding: output + errors, as: UTF8.self)
    }
}
