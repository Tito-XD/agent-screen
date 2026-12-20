import Foundation

/// Self-hosted pipe fixture. No real network or installed Agent Screen data.
@main
struct CheckAndroid {
    static func main() throws {
        if CommandLine.arguments.dropFirst().first == "android-bridge" {
            try fixture()
            return
        }
        for ip in ["10.1.2.3", "172.16.0.1", "172.31.255.254", "192.168.0.1", "169.254.4.5"] {
            precondition(AndroidLAN.accepts(name: "en11", ip: ip))
        }
        for ip in ["8.8.8.8", "127.0.0.1", "0.0.0.0", "172.15.0.1", "172.32.0.1", "::1", "10.0"] {
            precondition(!AndroidLAN.accepts(name: "en0", ip: ip))
        }
        for name in ["lo0", "utun2", "awdl0", "bridge0", "en"] {
            precondition(!AndroidLAN.accepts(name: name, ip: "192.168.0.1"))
        }
        let files = FileManager.default
        let home = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: home) }
        let runtime = BundledRuntime(home: home, allowOverride: false)
        try files.createDirectory(at: runtime.root, withIntermediateDirectories: true)
        try files.createSymbolicLink(at: runtime.executable, withDestinationURL: Bundle.main.executableURL!)
        let bridge = AndroidBridge(runtime: runtime)
        var started = false, confirmed = false, finished = false
        bridge.wirelessChanged = { event in
            precondition(started)
            switch event.state {
            case "pairing": precondition(event.address == "192.168.0.1:18405")
            case "confirm":
                precondition(!confirmed && event.code == "000123" && event.id == "fixture")
                confirmed = true
                bridge.send("wireless-approve", id: event.id)
            case "ready":
                precondition(confirmed && event.paired == true)
                bridge.send("wireless-stop")
            case "off":
                precondition(event.paired == false)
                finished = true
            default: fatalError("Unexpected event")
            }
        }
        bridge.start { ready in precondition(ready); started = true }
        bridge.send("wireless-pair", address: "192.168.0.1:18405")
        let deadline = Date().addingTimeInterval(8)
        while !finished && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        }
        precondition(finished && confirmed)
        bridge.stop()
        print("PASS: Private interfaces, single bridge, paired event stream, explicit approval, stop")
    }

    private static func fixture() throws {
        precondition(CommandLine.arguments.last == "--managed")
        func expect(_ expected: [String: String]) throws {
            let line = readLine() ?? ""
            let value = try JSONDecoder().decode([String: String].self, from: Data(line.utf8))
            precondition(value == expected)
        }
        func emit(_ value: String) { FileHandle.standardOutput.write(Data(value.utf8)) }
        emit("{\"event\":\"list")
        Thread.sleep(forTimeInterval: 0.03)
        emit("ening\"}\n")
        try expect(["command": "wireless-pair", "address": "192.168.0.1:18405"])
        emit("""
        {"event":"wireless","state":"pairing","address":"192.168.0.1:18405","paired":false}
        {"event":"wireless","state":"confirm","id":"fixture","code":"000123","paired":false}

        """)
        try expect(["command": "wireless-approve", "id": "fixture"])
        emit(#"{"event":"wireless","state":"ready","paired":true}"# + "\n")
        try expect(["command": "wireless-stop"])
        emit(#"{"event":"wireless","state":"off","paired":false}"# + "\n")
    }
}
