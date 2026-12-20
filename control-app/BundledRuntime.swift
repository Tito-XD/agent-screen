import Foundation

/// Keep a stable path for launchd and hooks even when the .app moves or is replaced.
struct BundledRuntime {
    let root: URL
    let bundle: Bundle
    let packaged: Bool
    var executable: URL { root.appendingPathComponent("agent-screen") }
    var token: URL { root.appendingPathComponent("runtime/android/bridge-token") }
    private var pairingRecord: URL { root.appendingPathComponent("runtime/android/usb-paired") }
    var wirelessPaired: Bool {
        FileManager.default.isReadableFile(atPath: root.appendingPathComponent("runtime/android/wireless-token").path)
    }
    var paired: Bool {
        FileManager.default.isReadableFile(atPath: token.path)
            && FileManager.default.fileExists(atPath: pairingRecord.path)
    }
    func markPaired() throws {
        try Data().write(to: pairingRecord, options: .atomic)
    }
    var apk: URL {
        let base = packaged ? bundle.resourceURL! : root
        return base.appendingPathComponent("android/dist/agent-screen.apk")
    }

    init(bundle: Bundle = .main, home: URL = FileManager.default.homeDirectoryForCurrentUser,
         allowOverride: Bool = true) {
        self.bundle = bundle
        if allowOverride, let override = bundle.object(forInfoDictionaryKey: "AgentScreenRoot") as? String {
            root = URL(fileURLWithPath: override, isDirectory: true)
            packaged = false
        } else {
            root = home.appendingPathComponent("Library/Application Support/Agent Screen", isDirectory: true)
            packaged = true
        }
    }

    /// Only replace shipped files. Device state, user assets and service plists are never imported.
    func prepare() throws {
        guard packaged else { return }
        guard let resources = bundle.resourceURL, let binary = bundle.url(forAuxiliaryExecutable: "agent-screen")
        else { throw CocoaError(.fileReadNoSuchFile) }
        let fm = FileManager.default
        for name in ["runtime", "previews"] {
            try fm.createDirectory(at: root.appendingPathComponent(name), withIntermediateDirectories: true,
                                   attributes: [.posixPermissions: 0o700])
        }
        for name in ["fonts", "icons", "licenses", "visuals"] {
            let source = resources.appendingPathComponent(name)
            let destination = root.appendingPathComponent(name)
            try fm.createDirectory(at: destination, withIntermediateDirectories: true)
            for file in try fm.contentsOfDirectory(at: source, includingPropertiesForKeys: nil,
                                                   options: .skipsHiddenFiles) {
                let target = destination.appendingPathComponent(file.lastPathComponent)
                if !fm.contentsEqual(atPath: file.path, andPath: target.path) {
                    try Data(contentsOf: file).write(to: target, options: .atomic)
                }
            }
        }
        guard !fm.contentsEqual(atPath: binary.path, andPath: executable.path)
                || !fm.isExecutableFile(atPath: executable.path) else { return }
        // Use a fresh inode for the signed executable. Running workers can finish on the old inode.
        let temporary = root.appendingPathComponent(".agent-screen-\(UUID().uuidString)")
        try fm.copyItem(at: binary, to: temporary)
        defer { try? fm.removeItem(at: temporary) }
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: temporary.path)
        guard rename(temporary.path, executable.path) == 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
    }
}
