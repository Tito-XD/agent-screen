import Foundation

/// Exercise first launch and upgrades without opening a window or reading the user's installation.
@main
struct CheckBundle {
    static func main() throws {
        let files = FileManager.default
        let home = files.temporaryDirectory.appendingPathComponent("agent-screen-check-\(UUID().uuidString)")
        defer { try? files.removeItem(at: home) }
        guard CommandLine.arguments.count == 2,
              let bundle = Bundle(path: CommandLine.arguments[1]) else { fatalError("Pass an absolute .app path") }
        let runtime = BundledRuntime(bundle: bundle, home: home)
        precondition(runtime.packaged && runtime.root.path.hasPrefix(home.path + "/"))
        precondition(files.isReadableFile(atPath: runtime.apk.path))
        precondition(bundle.url(forResource: "AgentScreen", withExtension: "icns") != nil)
        try runtime.prepare()
        let binary = bundle.url(forAuxiliaryExecutable: "agent-screen")!
        func checkRuntime() {
            precondition(files.isExecutableFile(atPath: runtime.executable.path))
            precondition(files.contentsEqual(atPath: binary.path, andPath: runtime.executable.path))
            for path in ["fonts/MiSans-Regular.ttf", "icons/codex.png", "visuals/dot-matrix.json"] {
                precondition(files.fileExists(atPath: runtime.root.appendingPathComponent(path).path))
            }
        }
        checkRuntime()
        precondition(!files.fileExists(atPath: runtime.token.path))
        let sentinel = Data("fixture".utf8)
        try files.createDirectory(at: runtime.token.deletingLastPathComponent(), withIntermediateDirectories: true)
        try sentinel.write(to: runtime.token)
        precondition(!runtime.paired)
        try runtime.markPaired()
        let settings = runtime.root.appendingPathComponent("runtime/settings.json")
        try sentinel.write(to: settings)
        try sentinel.write(to: runtime.executable, options: .atomic)
        try runtime.prepare()
        checkRuntime()
        let previous = try files.attributesOfItem(atPath: runtime.executable.path)
        try runtime.prepare()
        let current = try files.attributesOfItem(atPath: runtime.executable.path)
        precondition(previous[.systemFileNumber] as? UInt64 == current[.systemFileNumber] as? UInt64)
        precondition(files.contents(atPath: settings.path) == sentinel)
        precondition(runtime.paired && files.contents(atPath: runtime.token.path) == sentinel)
        print("PASS: bundled host, icon, APK, first launch, upgrade, unchanged relaunch, private state retained")
    }
}
