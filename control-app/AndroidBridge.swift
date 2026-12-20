import Foundation

/// USB and Wi-Fi share one collector and approval broker. Only the owning App
/// has the control pipes. A successful spawn alone doesn't prove port ownership.
final class AndroidBridge {
    struct Event: Decodable {
        let event: String
        let state: String?
        let address: String?
        let paired: Bool?
        let reason: String?
        let id: String?
        let code: String?
    }

    private let runtime: BundledRuntime
    private var process: Process?
    private var commands: FileHandle?
    private var pending: [(Bool) -> Void] = []
    var isRunning: Bool { process?.isRunning == true }
    var wirelessChanged: ((Event) -> Void)?
    var disconnected: (() -> Void)?

    init(runtime: BundledRuntime) { self.runtime = runtime }

    func start(ready: @escaping (Bool) -> Void) {
        if process != nil {
            if pending.isEmpty { ready(isRunning) }
            else { pending.append(ready) }
            return
        }
        let child = Process(), input = Pipe(), output = Pipe()
        child.executableURL = runtime.executable
        child.arguments = ["android-bridge", "--root", runtime.root.path, "--managed"]
        child.standardInput = input
        child.standardOutput = output
        child.standardError = FileHandle.nullDevice
        do { try child.run() }
        catch { ready(false); return }
        process = child
        pending.append(ready)
        commands = input.fileHandleForWriting
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)

        DispatchQueue.global(qos: .utility).async { [weak self] in
            let reader = output.fileHandleForReading
            var buffer = Data()
            // Data may contain partial or multiple lines. Never log this stream.
            read: while true {
                let bytes = reader.availableData
                if bytes.isEmpty { break }
                buffer.append(bytes)
                while let end = buffer.firstIndex(of: 10) {
                    let line = buffer[..<end]
                    guard line.count <= 4096,
                          let event = try? JSONDecoder().decode(Event.self, from: line) else { break read }
                    buffer.removeSubrange(...end)
                    DispatchQueue.main.async { [weak self] in
                        guard let self = self, self.process === child else { return }
                        if !self.pending.isEmpty {
                            guard event.event == "listening", child.isRunning else { self.stop(); return }
                            self.resolve(true)
                        } else if event.event == "wireless" {
                            self.wirelessChanged?(event)
                        }
                    }
                }
                if buffer.count > 4096 { break }
            }
            DispatchQueue.main.async { [weak self] in
                if self?.process === child { self?.stop() }
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in
            guard let self = self, self.process === child, !self.pending.isEmpty else { return }
            self.stop()
        }
    }

    private func resolve(_ listening: Bool) {
        let callbacks = pending
        pending.removeAll()
        for callback in callbacks { callback(listening) }
    }

    func send(_ command: String, address: String? = nil, id: String? = nil) {
        var value = ["command": command]
        value["address"] = address
        value["id"] = id
        start { [weak self] ready in
            guard let self = self else { return }
            guard ready, let pipe = self.commands else { self.disconnected?(); return }
            do {
                var line = try JSONEncoder().encode(value)
                line.append(10)
                try pipe.write(contentsOf: line)
            } catch { self.stop() }
        }
    }

    func stop() {
        let notify = process != nil && pending.isEmpty
        try? commands?.close()
        commands = nil
        if isRunning { process?.terminate() }
        process = nil
        resolve(false)
        if notify { disconnected?() }
    }
}
