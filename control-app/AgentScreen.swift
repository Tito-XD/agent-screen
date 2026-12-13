import Cocoa
import QuartzCore

private struct DisplaySettings: Codable {
    var font_size = 76
    var brightness = 191
    var show_title = true
    var animation = true
    var color_mode = "agent"
    var custom_color = "#FFFFFF"
    var work_theme = "classic"
    var dot_pattern = "agent_status"
    var idle_theme = "clock"
    var android_theme = "auto"
    var android_orientation = "auto"
    var android_brightness = 0
    var android_night_dim = true
    var android_layout = "single"
    var android_fps = 30

    func changes(from baseline: DisplaySettings) -> [String: Any] {
        // Compare the encoded fields so adding a control cannot accidentally
        // restore an unrelated setting changed on another display.
        guard let encoded = try? JSONEncoder().encode(self),
              let original = try? JSONEncoder().encode(baseline),
              let values = try? JSONSerialization.jsonObject(with: encoded) as? [String: Any],
              let before = try? JSONSerialization.jsonObject(with: original) as? [String: Any] else { return [:] }
        return values.filter { key, value in
            guard let current = value as? NSObject, let previous = before[key] as? NSObject else { return true }
            return !current.isEqual(previous)
        }
    }
}

private struct PetOption: Equatable {
    let id: String
    let name: String
    let previewPath: String?

    init?(_ value: [String: Any]) {
        guard let id = value["id"] as? String, !id.isEmpty,
              let name = value["name"] as? String, !name.isEmpty else { return nil }
        self.id = id
        self.name = name
        previewPath = value["preview_path"] as? String
    }
}

private struct SessionRow: Equatable {
    let id: String
    let source: String
    let state: String
    let title: String
    let project: String
    let elapsedSeconds: Int?

    init(_ value: [String: Any]) {
        id = value["id"] as? String ?? ""
        source = value["source"] as? String ?? ""
        state = value["state"] as? String ?? "unknown"
        title = value["title"] as? String ?? ""
        project = value["project"] as? String ?? ""
        elapsedSeconds = (value["elapsed_seconds"] as? NSNumber).map { max(0, $0.intValue) }
    }
}

private struct AgentRow: Equatable {
    let id: String
    let name: String
    let received: Bool
    let count: Int
    let status: String?
    let active: Bool
    let state: String
    let activeCount: Int
    let title: String
    let project: String
    let iconPath: String?
    let capability: String?
    let sessions: [SessionRow]

    init(_ value: [String: Any]) {
        id = value["id"] as? String ?? ""
        name = value["name"] as? String ?? "—"
        received = value["received"] as? Bool ?? false
        count = max(0, value["session_count"] as? Int ?? 0)
        status = value["status"] as? String
        activeCount = max(0, value["active_session_count"] as? Int ?? 0)
        active = value["active"] as? Bool ?? (activeCount > 0)
        state = value["state"] as? String ?? "unknown"
        title = value["title"] as? String ?? ""
        project = value["project"] as? String ?? ""
        iconPath = value["icon_path"] as? String
        capability = value["capability"] as? String
        sessions = (value["sessions"] as? [[String: Any]] ?? []).map(SessionRow.init)
    }
}

private struct GrokIntegration: Equatable {
    let enabled: Bool
    let connected: Bool
    let status: String
    let error: String?

    init(_ value: [String: Any] = [:]) {
        enabled = value["enabled"] as? Bool ?? false
        connected = value["connected"] as? Bool ?? false
        status = value["status"] as? String ?? "disabled"
        error = value["error"] as? String
    }

    var disconnectedLabel: String {
        if !enabled { return "未连接" }
        if let error = error, !error.isEmpty { return "连接异常" }
        switch status {
        case "error", "failed": return "连接异常"
        case "login_required", "not_logged_in", "no_credentials": return "请先登录 Grok Bot"
        case "permission_required", "permission_denied": return "等待登录授权"
        default: return "等待连接"
        }
    }
}

private struct DisplayService: Equatable {
    let id: String
    let name: String
    let configured: Bool
    let running: Bool
    let loaded: Bool
    let managed: Bool
    let autostart: Bool
    let acknowledged: Bool
    let status: String
    let error: String?
    let ip: String?
    let previewPath: String?

    init(_ value: [String: Any]) {
        id = value["id"] as? String ?? ""
        name = value["name"] as? String ?? id
        configured = value["configured"] as? Bool ?? false
        running = value["running"] as? Bool ?? false
        loaded = value["loaded"] as? Bool ?? false
        managed = value["managed"] as? Bool ?? loaded
        autostart = value["autostart"] as? Bool ?? false
        acknowledged = value["acknowledged"] as? Bool ?? false
        status = value["status"] as? String ?? "stopped"
        error = value["error"] as? String
        ip = value["ip"] as? String
        previewPath = value["preview"] as? String
    }

    var active: Bool { running || loaded }
    var statusText: String {
        if !configured { return "未配置" }
        if !active { return status == "error" ? "启动失败" : "已停止" }
        if status == "error" { return "需要检查" }
        if !running { return "正在恢复" }
        return acknowledged ? "已同步" : "等待设备"
    }
    var statusColor: NSColor {
        if status == "error" { return .systemRed }
        if !configured || !active { return .secondaryLabelColor }
        return acknowledged ? .systemGreen : .systemOrange
    }
}

private final class DisplayControls {
    let id: String
    let title: NSTextField
    let status = NSTextField(labelWithString: "正在读取…")
    let address = NSTextField(labelWithString: "")
    let error = NSTextField(wrappingLabelWithString: "")
    let start = NSButton(title: "启动", target: nil, action: nil)
    let stop = NSButton(title: "停止", target: nil, action: nil)
    let autostart = NSButton(checkboxWithTitle: "登录时启动", target: nil, action: nil)

    init(id: String, name: String) {
        self.id = id
        title = NSTextField(labelWithString: name)
    }
}

private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}

private enum BackendError: LocalizedError {
    case message(String)
    var errorDescription: String? {
        switch self { case .message(let message): return message }
    }
}

private final class Backend {
    // Offline UI snapshots must never fall back to installed device previews.
    let runtime = CommandLine.arguments.contains("--snapshot-state")
        ? BundledRuntime(home: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        : BundledRuntime()
    var script: URL { runtime.executable }
    private var bridge: Process?
    private var startingBridge = false
    var servingAndroid: Bool { bridge?.isRunning == true }
    var previewURL: URL {
        let root = script.deletingLastPathComponent()
        let animated = root.appendingPathComponent("runtime/rust-preview.gif")
        return FileManager.default.fileExists(atPath: animated.path)
            ? animated : root.appendingPathComponent("previews/current.png")
    }
    func startAndroid(ready: @escaping (Bool) -> Void) {
        guard !servingAndroid else { ready(true); return }
        let process = Process()
        let events = Pipe()
        process.executableURL = script
        process.arguments = ["android-bridge", "--root", runtime.root.path]
        process.standardOutput = events
        process.standardError = FileHandle.nullDevice
        do { try process.run() }
        catch { ready(false); return }
        bridge = process
        startingBridge = true
        // Confirm that our child owns the port before sending any pairing material.
        DispatchQueue.global(qos: .utility).async {
            let input = events.fileHandleForReading
            var line = Data()
            while line.count < 1024 && !line.contains(10) {
                let bytes = input.availableData
                if bytes.isEmpty { break }
                line.append(bytes)
            }
            let event = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any]
            let listening = event?["event"] as? String == "listening"
            DispatchQueue.main.async {
                guard self.bridge === process, self.startingBridge else { return }
                self.startingBridge = false
                if !listening { self.stopAndroid() }
                ready(listening && process.isRunning)
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) {
            guard self.bridge === process, self.startingBridge else { return }
            self.stopAndroid()
            ready(false)
        }
    }

    func stopAndroid() {
        startingBridge = false
        if servingAndroid { bridge?.terminate() }
        bridge = nil
    }

    func request(_ action: String, settings: DisplaySettings? = nil, payload: [String: Any]? = nil,
                 completion: @escaping (Result<[String: Any], Error>) -> Void) {
        let script = self.script
        DispatchQueue.global(qos: .utility).async {
            do {
                guard FileManager.default.fileExists(atPath: script.path) else {
                    throw BackendError.message("找不到后台程序，请重新安装 Agent Screen")
                }
                let process = Process()
                let output = Pipe(), errors = Pipe(), input = Pipe()
                process.executableURL = script
                process.arguments = [action]
                var environment = ProcessInfo.processInfo.environment
                environment["AGENT_SCREEN_ROOT"] = script.deletingLastPathComponent().path
                process.environment = environment
                process.currentDirectoryURL = script.deletingLastPathComponent()
                process.standardOutput = output
                process.standardError = errors
                process.standardInput = input
                try process.run()
                if let settings = settings {
                    try input.fileHandleForWriting.write(contentsOf: JSONEncoder().encode(settings))
                } else if let payload = payload {
                    try input.fileHandleForWriting.write(contentsOf: JSONSerialization.data(withJSONObject: payload))
                }
                try input.fileHandleForWriting.close()
                let timeout: TimeInterval = action == "status" || action.hasPrefix("weather-") ? 20 : 180
                DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + timeout) {
                    if process.isRunning { process.terminate() }
                }
                let data = output.fileHandleForReading.readDataToEndOfFile()
                let diagnostic = errors.fileHandleForReading.readDataToEndOfFile()
                process.waitUntilExit()
                let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
                if process.terminationStatus != 0 {
                    let detail = json?["error"] as? String
                        ?? String(data: diagnostic, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    throw BackendError.message(detail?.isEmpty == false ? detail! : "操作未完成，请重试")
                }
                guard let result = json else { throw BackendError.message("状态响应无效") }
                if action != "status", result["ok"] as? Bool == false {
                    throw BackendError.message(result["error"] as? String ?? "操作未完成")
                }
                DispatchQueue.main.async { completion(.success(result)) }
            } catch {
                let safeError = action == "wifi"
                    ? BackendError.message("配置未完成。请确认 Mac 已连接设备热点，然后重试。") : error
                DispatchQueue.main.async { completion(.failure(safeError)) }
            }
        }
    }
}

private final class Controller: NSObject, NSApplicationDelegate, NSWindowDelegate, NSTextFieldDelegate, NSComboBoxDelegate {
    private let defaultContentSize = NSSize(width: 700, height: 640)
    private let minimumContentSize = NSSize(width: 660, height: 600)
    private var repairingWindowSize = false
    private let backend = Backend()
    private var window: NSWindow!
    private var timer: Timer?
    private var statusPending = false
    private var actionPending = false
    private var hasStatus = false
    private var hasSettings = false
    private var running = false
    private var deviceReachable = false
    private var deviceBrightness: Int?
    private var dirty = false
    private var editRevision = 0
    private var settingsWriteRevision = 0
    private var settingsBaseline = DisplaySettings()
    private var updatingControls = false
    private var operationError: String?
    private var rows: [AgentRow] = []
    private var previewData: Data?
    private var otherAgentsExpanded = false
    private var settingsExpanded = false
    private var iconCache: [String: NSImage] = [:]
    private let systemWiFi = SystemWiFi()
    private var wifiNetworks: [SystemWiFi.Network] = []
    private var wifiScanPending = false
    private var wifiSetupPending = false
    private var grokIntegration = GrokIntegration()
    private var grokRowButtons: [NSButton] = []
    private var weatherLoaded = false
    private var weatherActionPending = false
    private var weatherSearchPending = false
    private var weatherSearchRevision = 0
    private var weatherConfigRevision = 0
    private var weatherCities: [[String: Any]] = []
    private var weatherState: [String: Any] = [:]
    private var devices: [DisplayService] = []
    private var hasDeviceStatus = false
    private var deviceRevision = 0
    private var petOptions: [PetOption] = []
    private var selectedPetID = ""
    private var pendingPetID: String?
    private var petRevision = 0
    private let displayControls = [DisplayControls(id: "smalltv", name: "小方屏"),
                                   DisplayControls(id: "times-gate", name: "Times Gate")]
    private let timesGatePreview = NSImageView()
    private let timesGatePlaceholder = NSTextField(labelWithString: "暂无画面")
    private var timesGatePreviewData: Data?

    private let deviceLabel = NSTextField(labelWithString: "正在读取设备状态…")
    private let currentLabel = NSTextField(labelWithString: "—")
    private let currentProjectLabel = NSTextField(wrappingLabelWithString: "")
    private let errorLabel = NSTextField(wrappingLabelWithString: "")
    private let fontSlider = NSSlider(value: 76, minValue: 60, maxValue: 82, target: nil, action: nil)
    private let brightnessSlider = NSSlider(value: 191, minValue: 1, maxValue: 255, target: nil, action: nil)
    private let fontValue = NSTextField(labelWithString: "—")
    private let brightnessValue = NSTextField(labelWithString: "—")
    private let titleToggle = NSButton(checkboxWithTitle: "显示标题", target: nil, action: nil)
    private let animationToggle = NSButton(checkboxWithTitle: "点阵动画", target: nil, action: nil)
    private let colorMode = NSPopUpButton(frame: .zero, pullsDown: false)
    private let colorWell = NSColorWell(frame: .zero)
    private let dotPattern = NSPopUpButton(frame: .zero, pullsDown: false)
    private let idleTheme = NSPopUpButton(frame: .zero, pullsDown: false)
    private let petPicker = NSPopUpButton(frame: .zero, pullsDown: false)
    private let dotPatternValues = ["agent_status", "thinking"]
    private let idleThemeValues = ["clock", "system", "sky", "pet"]
    private let androidTheme = NSPopUpButton(frame: .zero, pullsDown: false)
    private let usbConnect = NSButton(title: "安装并连接", target: nil, action: nil)
    private let usbMessage = NSTextField(wrappingLabelWithString: "")
    private let androidOrientation = NSPopUpButton(frame: .zero, pullsDown: false)
    private let androidBrightness = NSSlider(value: 0, minValue: 0, maxValue: 100, target: nil, action: nil)
    private let androidBrightnessValue = NSTextField(labelWithString: "—")
    private let androidNightDim = NSButton(checkboxWithTitle: "夜间调暗", target: nil, action: nil)
    private let androidLayout = NSPopUpButton(frame: .zero, pullsDown: false)
    private let androidFPS = NSPopUpButton(frame: .zero, pullsDown: false)
    private let androidThemeValues = ["auto", "clock", "system", "sky", "pet"]
    private let androidOrientationValues = ["auto", "portrait", "landscape", "reverse_portrait", "reverse_landscape"]
    private let androidLayoutValues = ["single", "dual", "triple", "strip", "quad"]
    private let androidFPSValues = [15, 30, 60]
    private let weatherToggle = NSButton(checkboxWithTitle: "天气反馈", target: nil, action: nil)
    private let weatherCityLabel = NSTextField(labelWithString: "武汉")
    private let weatherSummary = NSTextField(labelWithString: "正在读取…")
    private let weatherUpdated = NSTextField(labelWithString: "")
    private let weatherAstronomy = NSTextField(wrappingLabelWithString: "")
    private let weatherQuery = NSSearchField()
    private let weatherSearchButton = NSButton(title: "搜索", target: nil, action: nil)
    private let weatherRefreshButton = NSButton(title: "刷新", target: nil, action: nil)
    private let weatherResults = NSPopUpButton(frame: .zero, pullsDown: false)
    private let weatherChooseButton = NSButton(title: "切换城市", target: nil, action: nil)
    private let weatherResultRow = NSStackView()
    private let weatherFeedback = NSTextField(wrappingLabelWithString: "")
    private let applyButton = NSButton(title: "应用", target: nil, action: nil)
    private let startButton = NSButton(title: "全部启动", target: nil, action: nil)
    private let stopButton = NSButton(title: "全部停止", target: nil, action: nil)
    private let activity = NSProgressIndicator()
    private let activeAgents = NSStackView()
    private var overviewScroll: NSScrollView?
    private let otherAgents = NSStackView()
    private let settingsPanel = NSStackView()
    private let activeHeading = NSTextField(labelWithString: "活跃 Agent")
    private let otherDisclosure = NSButton(title: "其他 Agent", target: nil, action: nil)
    private let settingsDisclosure = NSButton(title: "显示设置", target: nil, action: nil)
    private let preview = NSImageView()
    private let previewPlaceholder = NSTextField(labelWithString: "暂无画面")
    private let navigation = NSSegmentedControl(labels: ["总览", "显示", "接入", "设备"], trackingMode: .selectOne, target: nil, action: nil)
    private let pageHost = NSView()
    private var pages: [NSView] = []
    private let connectionAgents = NSStackView()
    private let grokConsentCard = NSStackView()
    private let grokConsent = NSButton(checkboxWithTitle: "允许使用已有 Grok Bot 登录", target: nil, action: nil)
    private let grokAuthorize = NSButton(title: "授权连接", target: nil, action: nil)
    private let grokCancel = NSButton(title: "取消", target: nil, action: nil)
    private let dirtyLabel = NSTextField(labelWithString: "")
    private let footer = NSStackView()
    private let retryButton = NSButton(title: "重试", target: nil, action: nil)
    private let wifiButton = NSButton(title: "配置设备 Wi-Fi", target: nil, action: nil)
    private let wifiForm = NSStackView()
    private let wifiDevice = NSPopUpButton(frame: .zero, pullsDown: false)
    private let wifiScan = NSButton(title: "扫描 Wi-Fi", target: nil, action: nil)
    private let wifiName = NSComboBox()
    private let wifiPassword = NSSecureTextField(string: "")
    private let wifiSend = NSButton(title: "连接并配置", target: nil, action: nil)
    private let wifiMessage = NSTextField(wrappingLabelWithString: "")
    private let errorBanner = NSStackView()
    private let workThumbnail = NSImageView()
    private let idleThumbnail = NSImageView()
    private let workPlaceholder = NSTextField(labelWithString: "暂无预览")
    private let idlePlaceholder = NSTextField(labelWithString: "暂无预览")

    func applicationDidFinishLaunching(_ notification: Notification) {
        if let directory = argument(after: "--snapshot") {
            NSApp.setActivationPolicy(.prohibited)
            makeWindow()
            runSnapshots(to: URL(fileURLWithPath: directory, isDirectory: true))
            return
        }
        NSApp.setActivationPolicy(.regular)
        let firstLaunch = backend.runtime.packaged && !FileManager.default.fileExists(atPath: backend.script.path)
        do {
            try backend.runtime.prepare()
        } catch {
            let alert = NSAlert(error: error)
            alert.messageText = "无法安装 Agent Screen 后台"
            alert.runModal()
            NSApp.terminate(nil)
            return
        }
        makeMenu()
        makeWindow()
        if firstLaunch { showAndroidDevices() }
        if backend.runtime.packaged {
            if !FileManager.default.fileExists(atPath: backend.runtime.root.appendingPathComponent("previews/themes/classic.png").path) {
                backend.request("preview-themes") { [weak self] _ in self?.refresh() }
            }
            if backend.runtime.paired {
                usbConnect.isEnabled = false
                backend.startAndroid { [weak self] ready in
                    self?.usbConnect.isEnabled = true
                    self?.usbMessage.stringValue = ready ? "已配对。重新插线后，点「安装并连接」。" : "Android 连接未启动，请检查端口 18404 是否被占用。"
                }
            }
        }
        refresh()
        timer = Timer.scheduledTimer(timeInterval: 3, target: self,
                                    selector: #selector(refresh), userInfo: nil, repeats: true)
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func argument(after flag: String) -> String? {
        let arguments = CommandLine.arguments
        guard let index = arguments.firstIndex(of: flag), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }

    private func runSnapshots(to directory: URL) {
        let receive: (Result<[String: Any], Error>) -> Void = { [weak self] result in
            guard let self = self else { return }
            do {
                self.showSnapshot(try result.get())
                if CommandLine.arguments.contains("--snapshot-minimum") {
                    self.window.setContentSize(self.minimumContentSize)
                }
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                DispatchQueue.main.async {
                    do {
                        try self.capturePages(to: directory)
                        NSApp.terminate(nil)
                    } catch { self.snapshotFailed(error) }
                }
            } catch { self.snapshotFailed(error) }
        }
        if let path = argument(after: "--snapshot-state") {
            do {
                let data = try Data(contentsOf: URL(fileURLWithPath: path))
                guard let state = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                    throw BackendError.message("快照状态不是 JSON 对象")
                }
                receive(.success(state))
            } catch { receive(.failure(error)) }
        } else {
            backend.request("status", completion: receive)
        }
    }

    private func snapshotFailed(_ error: Error) {
        fputs("Snapshot failed: \(error.localizedDescription)\n", stderr)
        exit(1)
    }

    private func capturePages(to directory: URL) throws {
        guard let content = window.contentView else { throw BackendError.message("窗口内容不可用") }
        var captures: [(String, URL)] = []
        for (index, name) in ["overview", "display", "connections", "devices"].enumerated() {
            navigation.selectedSegment = index
            changePage()
            let url = directory.appendingPathComponent(name + ".png")
            try capture(content, to: url)
            captures.append((["总览", "显示", "接入", "设备"][index], url))
        }
        if CommandLine.arguments.contains("--snapshot-expanded") {
            navigation.selectedSegment = 2
            changePage()
            otherAgentsExpanded = true
            otherAgents.isHidden = false
            updateDisclosure(otherDisclosure, expanded: true)
            let url = directory.appendingPathComponent("connections-expanded.png")
            try capture(content, to: url)
            captures.append(("接入 · 展开", url))
        }
        let gallery = directory.appendingPathComponent("gallery.png")
        try captureGallery(captures, to: gallery)
        let result: [String: Any] = ["pages": captures.map { $0.1.path }, "gallery": gallery.path,
                                     "active_session_rows": activeAgents.arrangedSubviews.count]
        let data = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
        print(String(decoding: data, as: UTF8.self))
    }

    private func capture(_ content: NSView, to url: URL) throws {
        content.needsLayout = true
        content.layoutSubtreeIfNeeded()
        CATransaction.flush()
        guard let bitmap = content.bitmapImageRepForCachingDisplay(in: content.bounds) else {
            throw BackendError.message("无法创建离屏位图")
        }
        content.cacheDisplay(in: content.bounds, to: bitmap)
        // A view capture has a transparent window background. Flatten natively so
        // standalone PNG viewers preserve the same dark appearance as the window.
        guard let flattened = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: bitmap.pixelsWide,
                                               pixelsHigh: bitmap.pixelsHigh, bitsPerSample: 8,
                                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
              let context = NSGraphicsContext(bitmapImageRep: flattened) else {
            throw BackendError.message("无法创建快照背景")
        }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        let bounds = NSRect(x: 0, y: 0, width: bitmap.pixelsWide, height: bitmap.pixelsHigh)
        window.backgroundColor.setFill()
        NSBezierPath(rect: bounds).fill()
        let image = NSImage(size: content.bounds.size)
        image.addRepresentation(bitmap)
        image.draw(in: bounds)
        NSGraphicsContext.restoreGraphicsState()
        guard let png = flattened.representation(using: .png, properties: [:]) else {
            throw BackendError.message("无法编码快照")
        }
        try png.write(to: url, options: .atomic)
    }

    private func captureGallery(_ captures: [(String, URL)], to url: URL) throws {
        let pageWidth = 700, pageHeight = 640, gap = 22, titleHeight = 34
        let width = gap + captures.count * (pageWidth + gap)
        let height = pageHeight + titleHeight + gap * 2
        guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
                                           bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                           isPlanar: false, colorSpaceName: .deviceRGB,
                                           bytesPerRow: 0, bitsPerPixel: 0),
              let context = NSGraphicsContext(bitmapImageRep: bitmap) else {
            throw BackendError.message("无法创建快照画廊")
        }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        NSColor(srgbRed: 0.055, green: 0.06, blue: 0.07, alpha: 1).setFill()
        NSBezierPath(rect: NSRect(x: 0, y: 0, width: width, height: height)).fill()
        for (index, item) in captures.enumerated() {
            let x = gap + index * (pageWidth + gap)
            NSImage(contentsOf: item.1)?.draw(in: NSRect(x: x, y: gap, width: pageWidth, height: pageHeight))
            (item.0 as NSString).draw(at: NSPoint(x: x, y: gap + pageHeight + 10),
                                      withAttributes: [.font: NSFont.systemFont(ofSize: 16, weight: .medium),
                                                       .foregroundColor: NSColor.white])
        }
        NSGraphicsContext.restoreGraphicsState()
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw BackendError.message("无法编码快照画廊")
        }
        try png.write(to: url, options: .atomic)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { !backend.servingAndroid }
    func applicationWillTerminate(_ notification: Notification) {
        timer?.invalidate()
        backend.stopAndroid()
    }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        ensureWindowSize()
        window.makeKeyAndOrderFront(nil)
        return true
    }

    func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
        let minimum = sender.frameRect(forContentRect: NSRect(origin: .zero, size: minimumContentSize)).size
        return NSSize(width: max(frameSize.width, minimum.width), height: max(frameSize.height, minimum.height))
    }

    func windowDidResize(_ notification: Notification) { ensureWindowSize() }

    /// AppKit can recompute a window's fitting minimum when scroll/stack contents
    /// change. Enforce a real frame bound as well as content/Auto Layout bounds.
    private func ensureWindowSize(reset: Bool = false) {
        guard let window = window, let content = window.contentView, !repairingWindowSize else { return }
        repairingWindowSize = true
        defer { repairingWindowSize = false }
        let minimumFrame = window.frameRect(forContentRect: NSRect(origin: .zero, size: minimumContentSize)).size
        window.contentMinSize = minimumContentSize
        window.minSize = minimumFrame
        let tooSmall = window.frame.width < minimumFrame.width || window.frame.height < minimumFrame.height
            || content.bounds.width < minimumContentSize.width || content.bounds.height < minimumContentSize.height
        guard reset || tooSmall else { return }
        var frame = window.frameRect(forContentRect: NSRect(origin: .zero, size: defaultContentSize))
        frame.origin = NSPoint(x: window.frame.minX, y: window.frame.maxY - frame.height)
        window.setFrame(frame, display: false, animate: false)
    }

    private func makeMenu() {
        let bar = NSMenu()
        let appItem = NSMenuItem()
        let menu = NSMenu()
        let refreshItem = NSMenuItem(title: "刷新状态", action: #selector(refresh), keyEquivalent: "r")
        refreshItem.target = self
        menu.addItem(refreshItem)
        let saveItem = NSMenuItem(title: "应用显示设置", action: #selector(applySettings), keyEquivalent: "s")
        saveItem.target = self
        menu.addItem(saveItem)
        for (index, title) in ["总览", "显示", "接入", "设备"].enumerated() {
            let item = NSMenuItem(title: title, action: #selector(navigate(_:)), keyEquivalent: String(index + 1))
            item.tag = index
            item.target = self
            menu.addItem(item)
        }
        menu.addItem(.separator())
        menu.addItem(withTitle: "退出 Agent Screen", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = menu
        bar.addItem(appItem)
        NSApp.mainMenu = bar
    }

    private func label(_ text: String) -> NSTextField {
        let view = NSTextField(labelWithString: text)
        view.font = .systemFont(ofSize: 13)
        return view
    }

    private func horizontal(_ views: [NSView], spacing: CGFloat = 10) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .horizontal
        stack.distribution = .fill
        stack.alignment = .centerY
        stack.spacing = spacing
        stack.detachesHiddenViews = true
        return stack
    }

    private func sliderRow(_ title: String, slider: NSSlider, value: NSTextField) -> NSStackView {
        let name = label(title)
        name.widthAnchor.constraint(equalToConstant: 60).isActive = true
        value.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
        value.alignment = .right
        value.widthAnchor.constraint(equalToConstant: 42).isActive = true
        slider.setContentHuggingPriority(.defaultLow, for: .horizontal)
        slider.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        slider.target = self
        slider.action = #selector(settingsChanged(_:))
        slider.isContinuous = true
        slider.setAccessibilityLabel(title)
        return horizontal([name, slider, value])
    }

    private func vertical(_ views: [NSView] = [], spacing: CGFloat = 12) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = spacing
        stack.detachesHiddenViews = true
        return stack
    }

    private func stretch(_ views: [NSView], in stack: NSStackView) {
        for view in views { view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
    }

    private func separator() -> NSBox {
        let line = NSBox()
        line.boxType = .separator
        return line
    }

    private func scrollPage(_ stack: NSStackView, padding: CGFloat = 0) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = document
        stack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(stack)
        NSLayoutConstraint.activate([
            document.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            stack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: padding),
            stack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -padding),
            stack.topAnchor.constraint(equalTo: document.topAnchor, constant: padding),
            stack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -padding)
        ])
        return scroll
    }

    private func makeWindow() {
        window = NSWindow(contentRect: NSRect(origin: .zero, size: defaultContentSize),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable],
                          backing: .buffered, defer: false)
        window.title = "Agent Screen"
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.contentMinSize = minimumContentSize
        window.minSize = window.frameRect(forContentRect: NSRect(origin: .zero, size: minimumContentSize)).size
        window.appearance = NSAppearance(named: .darkAqua)
        window.backgroundColor = NSColor(srgbRed: 0.09, green: 0.10, blue: 0.12, alpha: 1)
        window.autorecalculatesKeyViewLoop = true
        window.center()
        guard let content = window.contentView else { return }
        let root = vertical(spacing: 18)
        root.distribution = .fill
        root.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(root)
        NSLayoutConstraint.activate([
            content.widthAnchor.constraint(greaterThanOrEqualToConstant: minimumContentSize.width),
            content.heightAnchor.constraint(greaterThanOrEqualToConstant: minimumContentSize.height),
            root.widthAnchor.constraint(greaterThanOrEqualToConstant: minimumContentSize.width - 56),
            root.heightAnchor.constraint(greaterThanOrEqualToConstant: minimumContentSize.height - 38),
            root.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 28),
            root.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -28),
            root.topAnchor.constraint(equalTo: content.topAnchor, constant: 18),
            root.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -20)
        ])
        let appTitle = label("Agent Screen")
        appTitle.font = .systemFont(ofSize: 22, weight: .semibold)
        deviceLabel.font = .systemFont(ofSize: 12)
        deviceLabel.textColor = .secondaryLabelColor
        deviceLabel.lineBreakMode = .byTruncatingTail
        let heading = vertical([appTitle, deviceLabel], spacing: 6)
        heading.setContentHuggingPriority(.defaultLow, for: .horizontal)
        stretch([appTitle, deviceLabel], in: heading)
        for button in [applyButton, startButton, stopButton, retryButton] {
            button.bezelStyle = .rounded
            button.controlSize = .large
            button.target = self
            button.setContentHuggingPriority(.required, for: .horizontal)
        }
        startButton.widthAnchor.constraint(equalToConstant: 96).isActive = true
        stopButton.widthAnchor.constraint(equalToConstant: 96).isActive = true
        applyButton.widthAnchor.constraint(equalToConstant: 96).isActive = true
        retryButton.widthAnchor.constraint(equalToConstant: 56).isActive = true
        applyButton.title = "应用更改"
        applyButton.action = #selector(applySettings)
        applyButton.keyEquivalent = "\r"
        startButton.action = #selector(start)
        stopButton.action = #selector(stop)
        retryButton.action = #selector(retryConnection)
        activity.style = .spinning
        activity.controlSize = .small
        activity.isDisplayedWhenStopped = false
        activity.widthAnchor.constraint(equalToConstant: 16).isActive = true
        let header = horizontal([heading, activity, startButton, stopButton], spacing: 10)
        root.addArrangedSubview(header)

        navigation.selectedSegment = 0
        navigation.segmentStyle = .rounded
        navigation.controlSize = .large
        navigation.target = self
        navigation.action = #selector(changePage)
        navigation.setAccessibilityLabel("页面")
        for index in 0..<4 { navigation.setWidth(94, forSegment: index) }
        root.addArrangedSubview(navigation)

        errorLabel.font = .systemFont(ofSize: 12)
        errorLabel.textColor = .systemRed
        errorLabel.maximumNumberOfLines = 3
        errorLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        errorLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        errorBanner.orientation = .horizontal
        errorBanner.distribution = .fill
        errorBanner.alignment = .centerY
        errorBanner.spacing = 12
        errorBanner.edgeInsets = NSEdgeInsets(top: 8, left: 12, bottom: 8, right: 8)
        errorBanner.wantsLayer = true
        errorBanner.layer?.cornerRadius = 9
        errorBanner.layer?.backgroundColor = NSColor.systemRed.withAlphaComponent(0.08).cgColor
        errorBanner.addArrangedSubview(errorLabel)
        errorBanner.addArrangedSubview(retryButton)
        errorBanner.isHidden = true
        root.addArrangedSubview(errorBanner)

        pages = [makeOverview(), makeDisplayPage(), makeConnectionsPage(), makeDevicesPage()]
        pageHost.setContentHuggingPriority(.defaultLow, for: .vertical)
        pageHost.heightAnchor.constraint(greaterThanOrEqualToConstant: 330).isActive = true
        for (index, page) in pages.enumerated() {
            page.translatesAutoresizingMaskIntoConstraints = false
            pageHost.addSubview(page)
            NSLayoutConstraint.activate([
                page.leadingAnchor.constraint(equalTo: pageHost.leadingAnchor),
                page.trailingAnchor.constraint(equalTo: pageHost.trailingAnchor),
                page.topAnchor.constraint(equalTo: pageHost.topAnchor),
                page.bottomAnchor.constraint(equalTo: pageHost.bottomAnchor)
            ])
            page.isHidden = index != 0
        }
        root.addArrangedSubview(pageHost)
        footer.orientation = .horizontal
        footer.distribution = .fill
        footer.alignment = .centerY
        dirtyLabel.font = .systemFont(ofSize: 12)
        dirtyLabel.textColor = .secondaryLabelColor
        dirtyLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        footer.addArrangedSubview(dirtyLabel)
        footer.addArrangedSubview(applyButton)
        footer.heightAnchor.constraint(equalToConstant: 34).isActive = true
        root.addArrangedSubview(footer)
        stretch([header, errorBanner, pageHost, footer], in: root)
        rebuildAgentLists()
        window.initialFirstResponder = navigation
        updateButtons()
        content.layoutSubtreeIfNeeded()
        ensureWindowSize(reset: true)
        window.center()
    }

    private func makeOverview() -> NSView {
        let bezel = NSView()
        bezel.wantsLayer = true
        bezel.layer?.backgroundColor = NSColor(srgbRed: 0.035, green: 0.04, blue: 0.045, alpha: 1).cgColor
        bezel.layer?.cornerRadius = 23
        bezel.layer?.borderWidth = 1
        bezel.layer?.borderColor = NSColor.white.withAlphaComponent(0.08).cgColor
        bezel.widthAnchor.constraint(equalToConstant: 272).isActive = true
        bezel.heightAnchor.constraint(equalToConstant: 272).isActive = true
        preview.imageScaling = .scaleNone
        preview.animates = true
        preview.setAccessibilityLabel("当前小屏画面，本地预览")
        preview.translatesAutoresizingMaskIntoConstraints = false
        bezel.addSubview(preview)
        previewPlaceholder.font = .systemFont(ofSize: 13)
        previewPlaceholder.textColor = .secondaryLabelColor
        previewPlaceholder.translatesAutoresizingMaskIntoConstraints = false
        bezel.addSubview(previewPlaceholder)
        NSLayoutConstraint.activate([
            preview.widthAnchor.constraint(equalToConstant: 240),
            preview.heightAnchor.constraint(equalToConstant: 240),
            preview.centerXAnchor.constraint(equalTo: bezel.centerXAnchor),
            preview.centerYAnchor.constraint(equalTo: bezel.centerYAnchor),
            previewPlaceholder.centerXAnchor.constraint(equalTo: bezel.centerXAnchor),
            previewPlaceholder.centerYAnchor.constraint(equalTo: bezel.centerYAnchor)
        ])
        currentLabel.font = .systemFont(ofSize: 16, weight: .medium)
        currentLabel.maximumNumberOfLines = 2
        currentLabel.lineBreakMode = .byWordWrapping
        currentProjectLabel.font = .systemFont(ofSize: 12)
        currentProjectLabel.textColor = .secondaryLabelColor
        currentProjectLabel.maximumNumberOfLines = 2
        currentProjectLabel.lineBreakMode = .byTruncatingTail
        let screenColumn = vertical([bezel, currentLabel, currentProjectLabel], spacing: 14)
        screenColumn.widthAnchor.constraint(equalToConstant: 272).isActive = true
        stretch([currentLabel, currentProjectLabel], in: screenColumn)
        activeHeading.font = .systemFont(ofSize: 15, weight: .semibold)
        activeAgents.orientation = .vertical
        activeAgents.alignment = .leading
        activeAgents.spacing = 16
        let agentsColumn = vertical([activeHeading, activeAgents], spacing: 20)
        stretch([activeHeading, activeAgents], in: agentsColumn)
        let agentScroll = scrollPage(agentsColumn)
        overviewScroll = agentScroll
        agentScroll.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let columns = horizontal([screenColumn, agentScroll], spacing: 30)
        columns.alignment = .top
        let container = NSView()
        columns.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(columns)
        NSLayoutConstraint.activate([
            columns.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            columns.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            columns.topAnchor.constraint(equalTo: container.topAnchor, constant: 8),
            agentScroll.widthAnchor.constraint(equalTo: container.widthAnchor, constant: -302),
            agentScroll.heightAnchor.constraint(equalTo: container.heightAnchor, constant: -8)
        ])
        return container
    }

    private func makeDisplayPage() -> NSView {
        let content = vertical(spacing: 20)
        let controls = vertical(spacing: 15)
        let heading = label("屏幕显示")
        heading.font = .systemFont(ofSize: 16, weight: .semibold)
        let fontRow = sliderRow("主字号", slider: fontSlider, value: fontValue)
        let brightnessRow = sliderRow("亮度", slider: brightnessSlider, value: brightnessValue)
        titleToggle.state = .on
        animationToggle.state = .on
        animationToggle.setAccessibilityLabel("工作状态点阵动画")
        for button in [titleToggle, animationToggle] {
            button.target = self
            button.action = #selector(settingsChanged(_:))
        }
        let switches = horizontal([titleToggle, animationToggle], spacing: 30)
        colorMode.addItems(withTitles: ["图标颜色", "自定义"])
        colorMode.target = self
        colorMode.action = #selector(settingsChanged(_:))
        colorMode.setAccessibilityLabel("文字颜色模式")
        colorWell.color = .white
        colorWell.target = self
        colorWell.action = #selector(settingsChanged(_:))
        colorWell.setAccessibilityLabel("自定义文字颜色")
        colorWell.widthAnchor.constraint(equalToConstant: 44).isActive = true
        colorWell.heightAnchor.constraint(equalToConstant: 26).isActive = true
        NSColorPanel.shared.showsAlpha = false
        let colorTitle = label("文字颜色")
        colorTitle.widthAnchor.constraint(equalToConstant: 60).isActive = true
        let colorRow = horizontal([colorTitle, colorMode, colorWell])
        for view in [heading, fontRow, brightnessRow, switches, colorRow] { controls.addArrangedSubview(view) }
        stretch([heading, fontRow, brightnessRow, switches, colorRow], in: controls)
        let weather = makeWeatherCard()
        let divider = separator()
        content.addArrangedSubview(controls)
        dotPattern.addItems(withTitles: ["Agent Status", "Thinking"])
        dotPattern.target = self
        dotPattern.action = #selector(settingsChanged(_:))
        dotPattern.setAccessibilityLabel("工作点阵动效")
        idleTheme.addItems(withTitles: ["点阵时钟", "系统状态", "天空", "宠物"])
        idleTheme.target = self
        idleTheme.action = #selector(settingsChanged(_:))
        idleTheme.setAccessibilityLabel("待机主题")
        petPicker.target = self
        petPicker.action = #selector(selectPet)
        petPicker.setAccessibilityLabel("桌宠")
        petPicker.isHidden = true
        let work = themeCard("工作时", menu: dotPattern, image: workThumbnail, placeholder: workPlaceholder)
        let idle = themeCard("待机时", menu: idleTheme, image: idleThumbnail, placeholder: idlePlaceholder,
                             selection: petPicker)
        let themes = horizontal([work, idle], spacing: 18)
        themes.alignment = .top
        themes.distribution = .fillEqually
        content.addArrangedSubview(themes)
        let android = makeAndroidCard()
        content.addArrangedSubview(android)
        content.addArrangedSubview(divider)
        content.addArrangedSubview(weather)
        stretch([controls, themes, android, divider, weather], in: content)
        return scrollPage(content, padding: 2)
    }

    private func makeAndroidCard() -> NSView {
        let card = vertical(spacing: 12)
        card.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        card.wantsLayer = true
        card.layer?.cornerRadius = 12
        card.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.035).cgColor
        let heading = label("Android")
        heading.font = .systemFont(ofSize: 15, weight: .semibold)
        let usb = NSButton(title: "USB 连接…", target: self, action: #selector(showAndroidDevices))
        let header = horizontal([heading, NSView(), usb])
        androidTheme.addItems(withTitles: ["自动", "时钟", "系统", "天空", "宠物"])
        androidOrientation.addItems(withTitles: ["自动", "0°", "90°", "180°", "270°"])
        androidLayout.addItems(withTitles: ["单屏", "双屏并排", "三屏并排", "四屏并排", "四宫格"])
        androidFPS.addItems(withTitles: ["15 FPS", "30 FPS", "60 FPS"])
        for menu in [androidTheme, androidOrientation, androidLayout, androidFPS] {
            menu.target = self
            menu.action = #selector(settingsChanged(_:))
        }
        androidTheme.setAccessibilityLabel("Android 主题")
        androidOrientation.setAccessibilityLabel("Android 屏幕方向")
        androidLayout.setAccessibilityLabel("Android 屏幕布局")
        androidFPS.setAccessibilityLabel("Android 目标帧率")
        androidNightDim.target = self
        androidNightDim.action = #selector(settingsChanged(_:))
        androidNightDim.setAccessibilityLabel("Android 夜间调暗")
        androidBrightness.setAccessibilityLabel("Android 亮度，0 跟随系统")
        let themeLabel = label("主题")
        themeLabel.widthAnchor.constraint(equalToConstant: 60).isActive = true
        let modeRow = horizontal([themeLabel, androidTheme, label("方向"), androidOrientation], spacing: 12)
        let brightnessRow = sliderRow("亮度", slider: androidBrightness, value: androidBrightnessValue)
        androidBrightness.setAccessibilityLabel("Android 亮度，0 跟随系统")
        let layoutLabel = label("布局")
        layoutLabel.widthAnchor.constraint(equalToConstant: 60).isActive = true
        let layoutRow = horizontal([layoutLabel, androidLayout, label("帧率"), androidFPS], spacing: 12)
        for row in [header, modeRow, layoutRow, brightnessRow, androidNightDim] { card.addArrangedSubview(row) }
        stretch([header, modeRow, layoutRow, brightnessRow, androidNightDim], in: card)
        return card
    }

    private func providerLink(_ title: String, url: String) -> NSTextField {
        let field = NSTextField(labelWithAttributedString: NSAttributedString(string: title, attributes: [
            .link: URL(string: url)!, .font: NSFont.systemFont(ofSize: 11),
            .foregroundColor: NSColor.secondaryLabelColor
        ]))
        field.isSelectable = true
        field.allowsEditingTextAttributes = true
        field.isEditable = false
        field.toolTip = url
        field.setContentHuggingPriority(.required, for: .horizontal)
        return field
    }

    private func makeWeatherCard() -> NSView {
        let card = vertical(spacing: 12)
        card.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        card.wantsLayer = true
        card.layer?.cornerRadius = 12
        card.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.035).cgColor
        let heading = label("天气与天空")
        heading.font = .systemFont(ofSize: 15, weight: .semibold)
        heading.setContentHuggingPriority(.defaultLow, for: .horizontal)
        weatherToggle.target = self
        weatherToggle.action = #selector(toggleWeather)
        weatherToggle.setAccessibilityLabel("启用所选城市天气反馈")
        let top = horizontal([heading, weatherToggle], spacing: 12)
        weatherCityLabel.font = .systemFont(ofSize: 18, weight: .medium)
        weatherCityLabel.lineBreakMode = .byTruncatingTail
        weatherCityLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        weatherSummary.font = .systemFont(ofSize: 16, weight: .medium)
        weatherSummary.setContentHuggingPriority(.required, for: .horizontal)
        let summary = horizontal([weatherCityLabel, weatherSummary], spacing: 12)
        weatherUpdated.font = .systemFont(ofSize: 12)
        weatherUpdated.textColor = .secondaryLabelColor
        weatherUpdated.setContentHuggingPriority(.defaultLow, for: .horizontal)
        weatherUpdated.lineBreakMode = .byTruncatingTail
        weatherRefreshButton.bezelStyle = .rounded
        weatherRefreshButton.controlSize = .small
        weatherRefreshButton.target = self
        weatherRefreshButton.action = #selector(refreshWeather)
        weatherRefreshButton.setAccessibilityLabel("刷新当前城市天气")
        let updated = horizontal([weatherUpdated, weatherRefreshButton], spacing: 12)
        weatherAstronomy.font = .systemFont(ofSize: 12)
        weatherAstronomy.textColor = .secondaryLabelColor
        weatherAstronomy.maximumNumberOfLines = 2
        weatherQuery.placeholderString = "搜索城市"
        weatherQuery.sendsWholeSearchString = true
        weatherQuery.sendsSearchStringImmediately = false
        weatherQuery.target = self
        weatherQuery.action = #selector(searchWeatherCities)
        weatherQuery.setAccessibilityLabel("搜索天气城市")
        weatherQuery.setContentHuggingPriority(.defaultLow, for: .horizontal)
        weatherQuery.widthAnchor.constraint(greaterThanOrEqualToConstant: 200).isActive = true
        weatherSearchButton.bezelStyle = .rounded
        weatherSearchButton.target = self
        weatherSearchButton.action = #selector(searchWeatherCities)
        let search = horizontal([weatherQuery, weatherSearchButton], spacing: 10)
        weatherResultRow.orientation = .horizontal
        weatherResultRow.alignment = .centerY
        weatherResultRow.spacing = 10
        weatherResults.setAccessibilityLabel("城市搜索结果")
        weatherResults.setContentHuggingPriority(.defaultLow, for: .horizontal)
        weatherChooseButton.bezelStyle = .rounded
        weatherChooseButton.target = self
        weatherChooseButton.action = #selector(chooseWeatherCity)
        weatherResultRow.addArrangedSubview(weatherResults)
        weatherResultRow.addArrangedSubview(weatherChooseButton)
        weatherResultRow.isHidden = true
        weatherFeedback.font = .systemFont(ofSize: 12)
        weatherFeedback.maximumNumberOfLines = 2
        weatherFeedback.isHidden = true
        let attribution = horizontal([
            providerLink("Open-Meteo", url: "https://open-meteo.com/"),
            label("·"), providerLink("GeoNames", url: "https://www.geonames.org/"),
            label("·"), providerLink("CC BY 4.0", url: "https://creativecommons.org/licenses/by/4.0/")
        ], spacing: 6)
        for view in [top, summary, updated, weatherAstronomy, search, weatherResultRow, weatherFeedback, attribution] {
            card.addArrangedSubview(view)
            view.widthAnchor.constraint(equalTo: card.widthAnchor, constant: -32).isActive = true
        }
        updateWeatherControls()
        return card
    }

    private func weatherTime(_ value: Any?, format: String) -> String? {
        guard let seconds = (value as? NSNumber)?.doubleValue, seconds.isFinite, seconds > 0 else { return nil }
        let city = weatherState["city"] as? [String: Any] ?? [:]
        let formatter = DateFormatter()
        formatter.timeZone = TimeZone(identifier: city["timezone"] as? String ?? "Asia/Shanghai")
        formatter.dateFormat = format
        return formatter.string(from: Date(timeIntervalSince1970: seconds))
    }

    private func weatherError(_ error: String) -> String {
        switch error {
        case "timeout": return "天气服务响应超时"
        case "network_error": return "暂时无法连接天气服务"
        case "http_error", "invalid_response", "response_too_large": return "天气服务暂不可用"
        case "invalid_city": return "城市资料无效，请重新搜索"
        case "invalid_settings": return "天气设置无法读取"
        case "refresh_unavailable": return "天气更新暂不可用"
        default: return "天气暂不可用"
        }
    }

    private func showWeather(_ value: [String: Any]) {
        weatherLoaded = !value.isEmpty
        weatherState = value
        let enabled = value["enabled"] as? Bool ?? (value["status"] as? String != "disabled")
        if !weatherActionPending, let configured = value["enabled"] as? Bool {
            weatherToggle.state = configured ? .on : .off
        }
        let city = value["city"] as? [String: Any] ?? [:]
        weatherCityLabel.stringValue = city["name"] as? String ?? "武汉"
        weatherCityLabel.toolTip = city["label"] as? String
        let current = value["current"] as? [String: Any] ?? [:]
        let temperature = (current["temperature_c"] as? NSNumber)?.doubleValue
        let condition = current["condition"] as? String ?? ""
        if !weatherLoaded {
            weatherSummary.stringValue = "正在读取…"
        } else if !enabled {
            weatherSummary.stringValue = "未启用"
        } else if let temperature = temperature, temperature.isFinite {
            weatherSummary.stringValue = [String(format: "%.0f°C", temperature), condition].filter { !$0.isEmpty }.joined(separator: "  ")
        } else {
            weatherSummary.stringValue = "暂无天气"
        }
        let status = value["status"] as? String ?? "unavailable"
        let updated = weatherTime(value["updated_at"], format: "MM-dd HH:mm")
        if !weatherLoaded || !enabled {
            weatherUpdated.stringValue = ""
        } else if status == "stale" || value["stale"] as? Bool == true {
            weatherUpdated.stringValue = "上次天气" + (updated.map { " · \($0)" } ?? "")
        } else if value["refreshing"] as? Bool == true || status == "loading" {
            weatherUpdated.stringValue = updated.map { "更新中 · \($0)" } ?? "正在更新…"
        } else if let updated = updated {
            weatherUpdated.stringValue = "更新于 \(updated)"
        } else {
            weatherUpdated.stringValue = (value["error"] as? String).map(weatherError) ?? "等待天气数据"
        }
        weatherUpdated.textColor = status == "stale" || status == "unavailable" ? .systemOrange : .secondaryLabelColor
        weatherUpdated.toolTip = (value["error"] as? String).map(weatherError)
        let astronomy = value["astronomy"] as? [String: Any] ?? [:]
        var details: [String] = []
        if let sunrise = weatherTime(astronomy["sunrise"], format: "HH:mm") { details.append("日出 \(sunrise)") }
        if let sunset = weatherTime(astronomy["sunset"], format: "HH:mm") { details.append("日落 \(sunset)") }
        if let phase = astronomy["moon_phase_label"] as? String, !phase.isEmpty { details.append(phase) }
        weatherAstronomy.stringValue = details.joined(separator: "    ")
        weatherAstronomy.isHidden = details.isEmpty
        updateWeatherControls()
    }

    private func updateWeatherControls() {
        weatherToggle.isEnabled = weatherLoaded && weatherState["enabled"] is Bool && !weatherActionPending
        weatherRefreshButton.isEnabled = weatherLoaded && weatherState["enabled"] as? Bool == true && !weatherActionPending
        weatherSearchButton.isEnabled = !weatherSearchPending && !weatherActionPending
        weatherResults.isEnabled = !weatherActionPending
        weatherChooseButton.isEnabled = !weatherActionPending && !weatherCities.isEmpty
        // A periodic snapshot never replaces text the user is typing here.
        weatherQuery.isEnabled = true
    }

    private func weatherMessage(_ message: String?, error: Bool = false) {
        weatherFeedback.stringValue = message ?? ""
        weatherFeedback.textColor = error ? .systemRed : .secondaryLabelColor
        weatherFeedback.isHidden = message?.isEmpty != false
    }

    @objc private func searchWeatherCities() {
        let query = weatherQuery.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !weatherSearchPending, !weatherActionPending else { return }
        guard query.count >= 2 else { weatherMessage("请输入至少两个字符"); return }
        weatherSearchPending = true
        weatherSearchRevision += 1
        let revision = weatherSearchRevision
        weatherCities = []
        weatherResultRow.isHidden = true
        weatherMessage("搜索中…")
        updateWeatherControls()
        backend.request("weather-search", payload: ["query": query]) { [weak self] result in
            guard let self = self, revision == self.weatherSearchRevision else { return }
            self.weatherSearchPending = false
            guard self.weatherQuery.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) == query else {
                self.weatherMessage(nil)
                self.updateWeatherControls()
                return
            }
            switch result {
            case .failure(let error): self.weatherMessage(self.weatherError(error.localizedDescription), error: true)
            case .success(let value):
                self.weatherCities = value["results"] as? [[String: Any]] ?? []
                self.weatherResults.removeAllItems()
                self.weatherResults.addItems(withTitles: self.weatherCities.map { $0["label"] as? String ?? $0["name"] as? String ?? "城市" })
                self.weatherResultRow.isHidden = self.weatherCities.isEmpty
                self.weatherMessage(self.weatherCities.isEmpty ? "没有找到城市" : nil)
            }
            self.updateWeatherControls()
        }
    }

    @objc private func chooseWeatherCity() {
        let index = weatherResults.indexOfSelectedItem
        guard weatherCities.indices.contains(index) else { return }
        changeWeather("weather-set", payload: ["city": weatherCities[index]])
    }

    @objc private func toggleWeather() {
        changeWeather("weather-set", payload: ["enabled": weatherToggle.state == .on])
    }

    @objc private func refreshWeather() { changeWeather("weather-refresh") }

    private func changeWeather(_ action: String, payload: [String: Any]? = nil) {
        guard weatherLoaded, !weatherActionPending else { return }
        weatherConfigRevision += 1
        weatherActionPending = true
        weatherMessage("更新中…")
        updateWeatherControls()
        backend.request(action, payload: payload) { [weak self] result in
            guard let self = self else { return }
            self.weatherActionPending = false
            switch result {
            case .failure(let error):
                self.showWeather(self.weatherState)
                self.weatherMessage(self.weatherError(error.localizedDescription), error: true)
            case .success(let data):
                if let weather = data["weather"] as? [String: Any] { self.showWeather(weather) }
                self.weatherMessage(nil)
                if payload?["city"] != nil {
                    self.weatherResultRow.isHidden = true
                    self.weatherCities = []
                    self.weatherQuery.stringValue = ""
                }
                self.refresh()
            }
            self.updateWeatherControls()
        }
    }

    private func themeCard(_ title: String, menu: NSPopUpButton? = nil, image: NSImageView, placeholder: NSTextField,
                           selection: NSPopUpButton? = nil) -> NSView {
        let card = vertical(spacing: 12)
        card.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        card.wantsLayer = true
        card.layer?.cornerRadius = 12
        card.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.035).cgColor
        let heading = label(title)
        heading.font = .systemFont(ofSize: 14, weight: .medium)
        let picture = NSView()
        picture.heightAnchor.constraint(equalToConstant: 132).isActive = true
        image.imageScaling = .scaleProportionallyUpOrDown
        image.translatesAutoresizingMaskIntoConstraints = false
        placeholder.font = .systemFont(ofSize: 12)
        placeholder.textColor = .tertiaryLabelColor
        placeholder.translatesAutoresizingMaskIntoConstraints = false
        picture.addSubview(image)
        picture.addSubview(placeholder)
        NSLayoutConstraint.activate([
            image.widthAnchor.constraint(equalToConstant: 132), image.heightAnchor.constraint(equalToConstant: 132),
            image.centerXAnchor.constraint(equalTo: picture.centerXAnchor), image.centerYAnchor.constraint(equalTo: picture.centerYAnchor),
            placeholder.centerXAnchor.constraint(equalTo: picture.centerXAnchor), placeholder.centerYAnchor.constraint(equalTo: picture.centerYAnchor)
        ])
        var headerViews: [NSView] = [heading]
        if let menu = menu { headerViews.append(menu) }
        let header = horizontal(headerViews, spacing: 12)
        header.heightAnchor.constraint(greaterThanOrEqualToConstant: 26).isActive = true
        var views: [NSView] = [header]
        if let selection = selection { views.append(selection) }
        views.append(picture)
        for view in views {
            card.addArrangedSubview(view)
            view.widthAnchor.constraint(equalTo: card.widthAnchor, constant: -32).isActive = true
        }
        return card
    }

    @objc private func showAndroidDevices() {
        navigation.selectedSegment = 3
        changePage()
        (pages[3] as? NSScrollView)?.documentView?.scroll(.zero)
    }

    private func makeAndroidDevice() -> NSView {
        let title = label("Android · USB")
        title.font = .systemFont(ofSize: 18, weight: .semibold)
        usbMessage.stringValue = "在开发者选项中打开 USB 调试，用数据线连接 Mac，解锁设备后点「允许」。"
        usbMessage.textColor = .secondaryLabelColor
        usbMessage.font = .systemFont(ofSize: 13)
        usbMessage.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let instructions = vertical([title, usbMessage], spacing: 6)
        stretch([usbMessage], in: instructions)
        instructions.setContentHuggingPriority(.defaultLow, for: .horizontal)
        usbConnect.target = self
        usbConnect.action = #selector(connectAndroid)
        usbConnect.controlSize = .large
        usbConnect.setContentHuggingPriority(.required, for: .horizontal)
        usbConnect.setContentCompressionResistancePriority(.required, for: .horizontal)
        usbConnect.setAccessibilityLabel("安装并连接 Android 版 Agent Screen")
        return horizontal([instructions, usbConnect], spacing: 20)
    }

    @objc private func connectAndroid() {
        let runtime = backend.runtime
        guard FileManager.default.fileExists(atPath: runtime.apk.path) else {
            usbMessage.stringValue = "未找到 APK。请安装完整的 Mac 版，或在源码目录运行 android/build.sh。"
            return
        }
        guard let adb = AndroidUSB.findADB(root: runtime.root) else {
            let alert = NSAlert()
            alert.messageText = "Mac 需要 Android 平台工具"
            alert.informativeText = "下载后解压，把 platform-tools 文件夹放到这里打开的目录，再点「安装并连接」。"
            alert.addButton(withTitle: "打开下载页和目录")
            alert.addButton(withTitle: "取消")
            alert.beginSheetModal(for: window) { response in
                guard response == .alertFirstButtonReturn else { return }
                NSWorkspace.shared.open(runtime.root)
                NSWorkspace.shared.open(URL(string: "https://developer.android.com/tools/releases/platform-tools")!)
            }
            return
        }
        usbConnect.isEnabled = false
        usbMessage.textColor = .secondaryLabelColor
        usbMessage.stringValue = "请在 Android 设备上确认 USB 调试和安装。"
        backend.startAndroid { [weak self] ready in
            guard let self = self else { return }
            guard ready else {
                self.usbConnect.isEnabled = true
                self.usbMessage.stringValue = "Android 连接未启动，请检查端口 18404 是否被占用。"
                return
            }
            self.installAndroid(adb: adb)
        }
    }

    private func installAndroid(adb: URL) {
        let runtime = backend.runtime
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try AndroidUSB.connect(adb: adb, apk: runtime.apk, tokenFile: runtime.token) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.usbConnect.isEnabled = true
                switch result {
                case .success:
                    self.usbMessage.stringValue = "已配对。重新插线后，点「安装并连接」。"
                    do { try runtime.markPaired() }
                    catch { self.usbMessage.stringValue = "已配对，但未能保存连接记录。下次打开 App 请重新连接。" }
                    self.usbMessage.textColor = .systemGreen
                case .failure(let error):
                    if !runtime.paired { self.backend.stopAndroid() }
                    self.usbMessage.stringValue = error.localizedDescription
                    self.usbMessage.textColor = .systemRed
                }
            }
        }
    }

    private func makeDevicesPage() -> NSView {
        let content = vertical(spacing: 24)
        let android = makeAndroidDevice()
        let divider = separator()
        content.addArrangedSubview(android)
        content.addArrangedSubview(divider)
        stretch([android, divider], in: content)
        for (index, controls) in displayControls.enumerated() {
            controls.title.font = .systemFont(ofSize: 18, weight: .semibold)
            controls.status.font = .systemFont(ofSize: 12)
            controls.status.textColor = .secondaryLabelColor
            controls.address.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
            controls.address.textColor = .secondaryLabelColor
            controls.error.font = .systemFont(ofSize: 12)
            controls.error.textColor = .systemRed
            controls.error.maximumNumberOfLines = 3
            controls.error.isHidden = true
            let identity = horizontal([controls.title, controls.status], spacing: 12)
            let heading = vertical([identity, controls.address], spacing: 7)
            heading.setContentHuggingPriority(.defaultLow, for: .horizontal)
            for button in [controls.start, controls.stop] {
                button.bezelStyle = .rounded
                button.controlSize = .large
                button.identifier = NSUserInterfaceItemIdentifier(controls.id)
                button.target = self
                button.widthAnchor.constraint(equalToConstant: 72).isActive = true
                button.setContentHuggingPriority(.required, for: .horizontal)
            }
            controls.start.action = #selector(startDevice(_:))
            controls.stop.action = #selector(stopDevice(_:))
            controls.start.setAccessibilityLabel("启动\(controls.title.stringValue)")
            controls.stop.setAccessibilityLabel("停止\(controls.title.stringValue)")
            controls.autostart.identifier = NSUserInterfaceItemIdentifier(controls.id)
            controls.autostart.target = self
            controls.autostart.action = #selector(changeDeviceAutostart(_:))
            controls.autostart.setAccessibilityLabel("\(controls.title.stringValue)登录时启动")
            controls.autostart.toolTip = "登录 Mac 后自动启动。手动停止仅影响当前会话，不改变下次登录的设置。"
            let row = horizontal([heading, controls.start, controls.stop])
            let section = vertical([row, controls.autostart, controls.error], spacing: 12)
            stretch([row, controls.error], in: section)
            content.addArrangedSubview(section)
            section.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
            if index == 0 {
                let divider = separator()
                content.addArrangedSubview(divider)
                divider.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
            }
        }
        let bezel = NSView()
        bezel.wantsLayer = true
        bezel.layer?.backgroundColor = NSColor(srgbRed: 0.035, green: 0.04, blue: 0.045, alpha: 1).cgColor
        bezel.layer?.cornerRadius = 12
        bezel.layer?.borderWidth = 1
        bezel.layer?.borderColor = NSColor.white.withAlphaComponent(0.08).cgColor
        timesGatePreview.imageScaling = .scaleProportionallyUpOrDown
        timesGatePreview.setAccessibilityLabel("Times Gate 五屏画面，本地预览")
        timesGatePreview.translatesAutoresizingMaskIntoConstraints = false
        bezel.addSubview(timesGatePreview)
        timesGatePlaceholder.font = .systemFont(ofSize: 13)
        timesGatePlaceholder.textColor = .secondaryLabelColor
        timesGatePlaceholder.translatesAutoresizingMaskIntoConstraints = false
        bezel.addSubview(timesGatePlaceholder)
        NSLayoutConstraint.activate([
            bezel.heightAnchor.constraint(equalTo: bezel.widthAnchor, multiplier: 128.0 / 680.0, constant: 16),
            timesGatePreview.leadingAnchor.constraint(equalTo: bezel.leadingAnchor, constant: 8),
            timesGatePreview.trailingAnchor.constraint(equalTo: bezel.trailingAnchor, constant: -8),
            timesGatePreview.topAnchor.constraint(equalTo: bezel.topAnchor, constant: 8),
            timesGatePreview.bottomAnchor.constraint(equalTo: bezel.bottomAnchor, constant: -8),
            timesGatePlaceholder.centerXAnchor.constraint(equalTo: bezel.centerXAnchor),
            timesGatePlaceholder.centerYAnchor.constraint(equalTo: bezel.centerYAnchor)
        ])
        content.addArrangedSubview(bezel)
        bezel.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
        let note = NSTextField(wrappingLabelWithString: "关闭窗口后继续运行；异常退出会自动恢复，手动停止则保持停止。")
        note.font = .systemFont(ofSize: 12)
        note.textColor = .secondaryLabelColor
        content.addArrangedSubview(note)
        note.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
        return scrollPage(content, padding: 2)
    }

    private func showDevices(_ values: [[String: Any]]) {
        devices = values.map(DisplayService.init).filter { ["smalltv", "times-gate"].contains($0.id) }
        hasDeviceStatus = !devices.isEmpty
        updateDeviceControls()
        refreshTimesGatePreview()
    }

    private func showDevice(_ value: [String: Any]) {
        let service = DisplayService(value)
        guard ["smalltv", "times-gate"].contains(service.id) else { return }
        if let index = devices.firstIndex(where: { $0.id == service.id }) {
            devices[index] = service
        } else {
            devices.append(service)
        }
        hasDeviceStatus = true
        updateDeviceControls()
        refreshTimesGatePreview()
    }

    private func updateDeviceControls() {
        for controls in displayControls {
            let service = devices.first { $0.id == controls.id }
            let active = service?.active ?? false
            controls.status.stringValue = hasStatus ? service?.statusText ?? "状态不可用"
                : (hasDeviceStatus ? "状态不可用" : "正在读取…")
            controls.status.textColor = hasStatus ? service?.statusColor ?? .secondaryLabelColor : .secondaryLabelColor
            controls.address.stringValue = service?.ip ?? ""
            controls.address.isHidden = controls.address.stringValue.isEmpty
            controls.start.isHidden = active
            controls.stop.isHidden = !active
            controls.start.isEnabled = hasStatus && service?.configured == true && !active && !actionPending
            controls.stop.isEnabled = hasStatus && active && !actionPending
            if !actionPending { controls.autostart.state = service?.autostart == true ? .on : .off }
            controls.autostart.isEnabled = hasStatus && service?.configured == true && !actionPending
            let error = service?.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            controls.error.stringValue = String(error.prefix(180))
            controls.error.toolTip = error.isEmpty ? nil : error
            controls.error.isHidden = error.isEmpty
        }
        if hasStatus && hasDeviceStatus {
            let summary = NSMutableAttributedString()
            for (index, service) in devices.enumerated() {
                let text = (index == 0 ? "" : "    ") + "\(service.name) · \(service.statusText)"
                summary.append(NSAttributedString(string: text, attributes: [
                    .font: NSFont.systemFont(ofSize: 12), .foregroundColor: service.statusColor
                ]))
            }
            deviceLabel.attributedStringValue = summary
            deviceLabel.toolTip = summary.string
        }
    }

    private func refreshTimesGatePreview() {
        let path = devices.first { $0.id == "times-gate" }?.previewPath
        let url = path.map { URL(fileURLWithPath: $0) }
            ?? backend.script.deletingLastPathComponent().appendingPathComponent("runtime/times-gate/preview/strip.png")
        guard let data = try? Data(contentsOf: url), data != timesGatePreviewData,
              let image = NSImage(data: data) else { return }
        timesGatePreviewData = data
        timesGatePreview.image = image
        timesGatePlaceholder.isHidden = true
        let modified = try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        if let date = modified {
            timesGatePreview.toolTip = "本地画面 · " + DateFormatter.localizedString(from: date, dateStyle: .none, timeStyle: .medium)
        }
    }

    @objc private func startDevice(_ sender: NSButton) {
        guard let id = sender.identifier?.rawValue else { return }
        runAction("device-start", payload: ["device": id])
    }

    @objc private func stopDevice(_ sender: NSButton) {
        guard let id = sender.identifier?.rawValue else { return }
        runAction("device-stop", payload: ["device": id])
    }

    @objc private func changeDeviceAutostart(_ sender: NSButton) {
        guard let id = sender.identifier?.rawValue else { return }
        runAction("device-autostart", payload: ["device": id, "enabled": sender.state == .on])
    }

    private func makeConnectionsPage() -> NSView {
        wifiButton.bezelStyle = .rounded
        wifiButton.controlSize = .large
        wifiButton.target = self
        wifiButton.action = #selector(configureWiFi)
        wifiButton.widthAnchor.constraint(equalToConstant: 152).isActive = true
        makeWiFiForm()
        makeGrokConsentCard()
        let heading = label("Agent 接入")
        heading.font = .systemFont(ofSize: 18, weight: .semibold)
        for list in [connectionAgents, otherAgents] {
            list.orientation = .vertical
            list.alignment = .leading
            list.spacing = 16
        }
        configureDisclosure(otherDisclosure, action: #selector(toggleOtherAgents))
        otherAgents.isHidden = true
        let divider = separator()
        let content = vertical([wifiButton, wifiForm, heading, grokConsentCard, connectionAgents, divider, otherDisclosure, otherAgents], spacing: 20)
        stretch([wifiForm, heading, grokConsentCard, connectionAgents, divider, otherDisclosure, otherAgents], in: content)
        return scrollPage(content, padding: 2)
    }

    private func makeGrokConsentCard() {
        grokConsentCard.orientation = .vertical
        grokConsentCard.alignment = .leading
        grokConsentCard.spacing = 12
        grokConsentCard.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        grokConsentCard.wantsLayer = true
        grokConsentCard.layer?.cornerRadius = 12
        grokConsentCard.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.045).cgColor
        let title = label("连接 Grok Bot")
        title.font = .systemFont(ofSize: 15, weight: .semibold)
        let scope = NSTextField(wrappingLabelWithString:
            "需要访问 Grok Bot 登录钥匙串。登录凭据拥有账号权限；本程序仅查询工作状态，回包中的消息预览不会解析或保存。")
        scope.font = .systemFont(ofSize: 12)
        scope.textColor = .secondaryLabelColor
        grokConsent.target = self
        grokConsent.action = #selector(grokConsentChanged)
        grokAuthorize.bezelStyle = .rounded
        grokAuthorize.target = self
        grokAuthorize.action = #selector(authorizeGrok)
        grokCancel.bezelStyle = .rounded
        grokCancel.target = self
        grokCancel.action = #selector(cancelGrokConsent)
        let actions = horizontal([grokAuthorize, grokCancel], spacing: 10)
        for view in [title, scope, grokConsent, actions] { grokConsentCard.addArrangedSubview(view) }
        for view in [title, scope, grokConsent, actions] {
            view.widthAnchor.constraint(equalTo: grokConsentCard.widthAnchor, constant: -32).isActive = true
        }
        grokConsentCard.isHidden = true
        updateGrokControls()
        updateWeatherControls()
    }

    private func updateGrokControls() {
        for button in grokRowButtons {
            button.title = grokIntegration.enabled ? "断开" : "连接"
            button.isEnabled = hasStatus && !actionPending
            button.setAccessibilityLabel(grokIntegration.enabled ? "断开 Grok Bot" : "连接 Grok Bot")
        }
        grokConsent.isEnabled = hasStatus && !actionPending && !grokIntegration.enabled
        grokAuthorize.isEnabled = hasStatus && !actionPending && !grokIntegration.enabled && grokConsent.state == .on
        grokCancel.isEnabled = !actionPending
    }

    @objc private func grokConnectionAction() {
        guard hasStatus && !actionPending else { return }
        if grokIntegration.enabled {
            runAction("grok-disconnect")
            return
        }
        navigation.selectedSegment = 2
        changePage()
        grokConsent.state = .off
        grokConsentCard.isHidden = false
        updateGrokControls()
        window.contentView?.layoutSubtreeIfNeeded()
        grokConsentCard.scrollToVisible(grokConsentCard.bounds)
        window.makeFirstResponder(grokConsent)
        window.recalculateKeyViewLoop()
    }

    @objc private func grokConsentChanged() { updateGrokControls() }

    @objc private func cancelGrokConsent() {
        guard !actionPending else { return }
        grokConsent.state = .off
        grokConsentCard.isHidden = true
        window.recalculateKeyViewLoop()
    }

    @objc private func authorizeGrok() {
        guard !grokConsentCard.isHidden && grokConsent.state == .on && !grokIntegration.enabled else { return }
        runAction("grok-connect")
    }

    @objc private func changePage() {
        for (index, page) in pages.enumerated() { page.isHidden = index != navigation.selectedSegment }
        updateButtons()
        window.recalculateKeyViewLoop()
        ensureWindowSize()
    }

    @objc private func navigate(_ sender: NSMenuItem) {
        navigation.selectedSegment = sender.tag
        changePage()
    }

    @objc private func retryConnection() {
        operationError = nil
        refresh()
    }

    private func makeWiFiForm() {
        wifiForm.orientation = .vertical
        wifiForm.alignment = .leading
        wifiForm.spacing = 14
        wifiForm.edgeInsets = NSEdgeInsets(top: 18, left: 18, bottom: 18, right: 18)
        wifiForm.wantsLayer = true
        wifiForm.layer?.cornerRadius = 12
        wifiForm.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.045).cgColor
        let title = label("连接小屏")
        title.font = .systemFont(ofSize: 16, weight: .semibold)
        let instructions = NSTextField(wrappingLabelWithString:
            "选择小屏上显示的热点，再选择它要使用的 2.4 GHz Wi-Fi。配置期间 Mac 会短暂断网，完成后自动连回。")
        instructions.font = .systemFont(ofSize: 12)
        instructions.textColor = .secondaryLabelColor
        wifiDevice.addItem(withTitle: "请先扫描小屏热点")
        wifiDevice.target = self
        wifiDevice.action = #selector(wifiDeviceChanged)
        wifiScan.bezelStyle = .rounded
        wifiScan.target = self
        wifiScan.action = #selector(scanSystemWiFi)
        let deviceRow = horizontal([wifiDevice, wifiScan], spacing: 10)
        wifiDevice.setContentHuggingPriority(.defaultLow, for: .horizontal)
        wifiDevice.setAccessibilityLabel("小屏热点")
        wifiName.usesDataSource = false
        wifiName.completes = true
        wifiName.numberOfVisibleItems = 7
        for (field, name) in [(wifiName as NSTextField, "小屏使用的 Wi-Fi"), (wifiPassword as NSTextField, "Wi-Fi 密码")] {
            field.placeholderString = name
            field.setAccessibilityLabel(name)
            field.font = .systemFont(ofSize: 14)
            field.isEditable = true
            field.isSelectable = true
            field.delegate = self
            field.heightAnchor.constraint(equalToConstant: 34).isActive = true
        }
        let deviceLabel = label("小屏热点")
        let nameLabel = label("小屏使用的 Wi-Fi")
        let passwordLabel = label("Wi-Fi 密码")
        let fields = vertical([deviceLabel, deviceRow, nameLabel, wifiName, passwordLabel, wifiPassword], spacing: 7)
        stretch([deviceLabel, deviceRow, nameLabel, wifiName, passwordLabel, wifiPassword], in: fields)
        wifiSend.bezelStyle = .rounded
        wifiSend.controlSize = .large
        wifiSend.target = self
        wifiSend.action = #selector(sendWiFi)
        wifiSend.widthAnchor.constraint(equalToConstant: 116).isActive = true
        wifiMessage.font = .systemFont(ofSize: 12)
        wifiMessage.textColor = .secondaryLabelColor
        wifiMessage.isHidden = true
        for view in [title, instructions, fields, wifiSend, wifiMessage] { wifiForm.addArrangedSubview(view) }
        for view in [title, instructions, fields, wifiMessage] {
            view.widthAnchor.constraint(equalTo: wifiForm.widthAnchor, constant: -36).isActive = true
        }
        wifiForm.isHidden = true
        updateWiFiControls()
    }

    @objc private func configureWiFi() {
        guard !actionPending else { return }
        wifiForm.isHidden.toggle()
        if wifiForm.isHidden {
            wifiPassword.stringValue = ""
        } else {
            scanSystemWiFi()
        }
        window.recalculateKeyViewLoop()
    }

    func controlTextDidChange(_ notification: Notification) { updateWiFiControls() }
    func comboBoxSelectionDidChange(_ notification: Notification) { updateWiFiControls() }
    @objc private func wifiDeviceChanged() { updateWiFiControls() }

    @objc private func scanSystemWiFi() {
        guard !wifiScanPending && !wifiSetupPending else { return }
        wifiScanPending = true
        showWiFiMessage("正在扫描附近的 Wi-Fi…")
        updateWiFiControls()
        systemWiFi.scan(hotspotNames: ["AgentScreen-2581fc"]) { [weak self] result in
            guard let self = self else { return }
            self.wifiScanPending = false
            switch result {
            case .success(let scan):
                self.wifiNetworks = scan.networks.filter { $0.ssid?.hasPrefix("AgentScreen-") == true }
                self.wifiDevice.removeAllItems()
                if self.wifiNetworks.isEmpty { self.wifiDevice.addItem(withTitle: "未发现小屏热点") }
                else { self.wifiDevice.addItems(withTitles: self.wifiNetworks.compactMap { $0.ssid }) }
                let typed = self.wifiName.stringValue
                self.wifiName.removeAllItems()
                let names = Set(scan.networks.filter { $0.is2GHz && $0.ssid?.hasPrefix("AgentScreen-") != true }.compactMap { $0.ssid })
                self.wifiName.addItems(withObjectValues: names.sorted())
                self.wifiName.stringValue = typed.isEmpty ? (scan.currentSSID.flatMap { names.contains($0) ? $0 : nil } ?? "") : typed
                self.showWiFiMessage(self.wifiNetworks.isEmpty ? "未发现小屏。请确认屏幕显示 AgentScreen 热点名称，再重新扫描。" : "已找到小屏。选择常用 Wi-Fi 并输入密码后连接。", warning: self.wifiNetworks.isEmpty)
            case .failure(let error): self.showWiFiMessage(error.localizedDescription, warning: true)
            }
            self.updateWiFiControls()
        }
    }

    private func showWiFiMessage(_ message: String, warning: Bool = false) {
        wifiMessage.stringValue = message
        wifiMessage.textColor = warning ? .systemOrange : .secondaryLabelColor
        wifiMessage.isHidden = message.isEmpty
    }

    private func updateWiFiControls() {
        let validName = !wifiName.stringValue.isEmpty && wifiName.stringValue.utf8.count <= 32
        wifiSend.isEnabled = validName && !actionPending && !wifiScanPending && wifiNetworks.indices.contains(wifiDevice.indexOfSelectedItem)
        wifiDevice.isEnabled = !actionPending && !wifiScanPending && !wifiNetworks.isEmpty
        wifiScan.isEnabled = !actionPending && !wifiScanPending
        wifiName.isEnabled = !actionPending
        wifiPassword.isEnabled = !actionPending
    }

    @objc private func sendWiFi() {
        guard wifiSend.isEnabled else { return }
        let payload = ["ssid": wifiName.stringValue, "password": wifiPassword.stringValue]
        let hotspot = wifiNetworks[wifiDevice.indexOfSelectedItem]
        let restoreSSID = wifiName.stringValue
        let restorePassword: String? = wifiPassword.stringValue
        wifiPassword.stringValue = ""
        wifiSetupPending = true
        actionPending = true
        showWiFiMessage("正在连接 \(hotspot.ssid ?? "小屏")…")
        updateButtons()
        systemWiFi.connect(to: hotspot, password: "agent-screen") { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .success: self.waitForSetupHotspot(payload: payload, restoreSSID: restoreSSID, restorePassword: restorePassword, attempt: 0)
            case .failure(let error): self.restoreWiFi(ssid: restoreSSID, password: restorePassword, submitted: false, failure: error.localizedDescription)
            }
        }
    }

    private func waitForSetupHotspot(payload: [String: String], restoreSSID: String, restorePassword: String?, attempt: Int) {
        showWiFiMessage("已连接小屏，正在等待网络就绪…")
        backend.request("wifi-status") { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .success:
                self.showWiFiMessage("正在配置小屏 Wi-Fi…")
                self.backend.request("wifi", payload: payload) { [weak self] sent in
                    guard let self = self else { return }
                    switch sent {
                    case .success: self.restoreWiFi(ssid: restoreSSID, password: restorePassword, submitted: true, failure: nil)
                    case .failure(let error): self.restoreWiFi(ssid: restoreSSID, password: restorePassword, submitted: false, failure: error.localizedDescription)
                    }
                }
            case .failure(let error):
                if attempt < 9 {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
                        self?.waitForSetupHotspot(payload: payload, restoreSSID: restoreSSID, restorePassword: restorePassword, attempt: attempt + 1)
                    }
                } else {
                    self.restoreWiFi(ssid: restoreSSID, password: restorePassword, submitted: false, failure: error.localizedDescription)
                }
            }
        }
    }

    private func restoreWiFi(ssid: String, password: String?, submitted: Bool, failure: String?) {
        showWiFiMessage("正在将 Mac 连回 \(ssid)…")
        systemWiFi.restore(ssid: ssid, password: password) { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .success:
                if submitted { self.waitForConfiguredDevice(attempt: 0) }
                else { self.finishWiFiSetup(failure ?? "配置未发送，请重试。", warning: true) }
            case .failure:
                self.finishWiFiSetup("Mac 未能自动连回 \(ssid)。请在系统 Wi-Fi 菜单恢复连接后重试。", warning: true)
            }
        }
    }

    private func waitForConfiguredDevice(attempt: Int) {
        showWiFiMessage("Mac 已恢复网络，正在确认小屏连接…")
        backend.request("status") { [weak self] result in
            guard let self = self else { return }
            if case .success(let data) = result,
               let device = data["device"] as? [String: Any], device["reachable"] as? Bool == true {
                self.finishWiFiSetup("小屏已连接，正在同步画面。", warning: false)
                self.showSnapshot(data)
            } else if attempt < 9 {
                DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak self] in self?.waitForConfiguredDevice(attempt: attempt + 1) }
            } else {
                self.finishWiFiSetup("配置已发送，Mac 已恢复网络；尚未确认小屏。请查看屏幕上的地址；若已有地址，可重启小屏后重试。", warning: true)
            }
        }
    }

    private func finishWiFiSetup(_ message: String, warning: Bool) {
        wifiSetupPending = false
        actionPending = false
        operationError = nil
        showWiFiMessage(message, warning: warning)
        updateButtons()
        refresh()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool { !wifiSetupPending }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if wifiSetupPending {
            showWiFiMessage("正在配置并恢复 Mac 网络，请稍候。")
            return .terminateCancel
        }
        return .terminateNow
    }

    private func updateThemePreviews() {
        let root = backend.script.deletingLastPathComponent().appendingPathComponent("previews/themes")
        let pattern = dotPatternValues[max(0, min(dotPatternValues.count - 1, dotPattern.indexOfSelectedItem))]
        workThumbnail.image = NSImage(contentsOf: root.appendingPathComponent("classic-\(pattern).png"))
            ?? NSImage(contentsOf: root.appendingPathComponent("classic.png"))
        workThumbnail.setAccessibilityLabel((dotPattern.titleOfSelectedItem ?? "Agent Status") + "动效预览")
        workPlaceholder.isHidden = workThumbnail.image != nil

        let index = max(0, min(idleThemeValues.count - 1, idleTheme.indexOfSelectedItem))
        if idleThemeValues[index] == "pet" {
            let item = petOptions.first { $0.id == (pendingPetID ?? selectedPetID) }
            if let item = item {
                idleThumbnail.image = item.previewPath.flatMap { NSImage(contentsOfFile: $0) }
            } else {
                idleThumbnail.image = NSImage(contentsOf: root.appendingPathComponent("pet.png"))
            }
            idleThumbnail.setAccessibilityLabel((item?.name ?? "桌宠") + "预览")
        } else {
            idleThumbnail.image = NSImage(contentsOf: root.appendingPathComponent(idleThemeValues[index] + ".png"))
            idleThumbnail.setAccessibilityLabel((idleTheme.titleOfSelectedItem ?? "") + "预览")
        }
        idlePlaceholder.isHidden = idleThumbnail.image != nil
    }

    private func showPets(_ value: [String: Any]) {
        let options = (value["items"] as? [[String: Any]] ?? []).compactMap(PetOption.init)
        if options != petOptions {
            petOptions = options
            petPicker.removeAllItems()
            for item in options {
                petPicker.addItem(withTitle: item.name)
                petPicker.lastItem?.representedObject = item.id
            }
        }
        selectedPetID = value["selected"] as? String ?? ""
        updatePetControls()
    }

    private func updatePetControls() {
        let index = idleTheme.indexOfSelectedItem
        petPicker.isHidden = petOptions.isEmpty || !idleThemeValues.indices.contains(index) || idleThemeValues[index] != "pet"
        petPicker.isEnabled = hasStatus && hasSettings && !actionPending && !petOptions.isEmpty
        petPicker.selectItem(at: petOptions.firstIndex { $0.id == (pendingPetID ?? selectedPetID) } ?? -1)
    }

    @objc private func selectPet() {
        guard hasStatus && hasSettings && !actionPending,
              let id = petPicker.selectedItem?.representedObject as? String,
              id != selectedPetID else { return }
        pendingPetID = id
        petRevision += 1
        actionPending = true
        operationError = nil
        showError(nil)
        updateButtons()
        backend.request("pet-select", payload: ["id": id]) { [weak self] result in
            guard let self = self else { return }
            // Also invalidate status reads that began during the selection request.
            self.petRevision += 1
            self.pendingPetID = nil
            self.actionPending = false
            switch result {
            case .success(let data):
                if let pets = data["pets"] as? [String: Any] {
                    self.showPets(pets)
                    self.operationError = nil
                    self.showError(nil)
                } else {
                    self.operationError = "桌宠响应无效，请重试"
                    self.showError(self.operationError)
                }
            case .failure(let error):
                self.operationError = error.localizedDescription
                self.showError(error.localizedDescription)
            }
            self.updateButtons()
            self.refresh()
        }
    }

    private func configureDisclosure(_ button: NSButton, action: Selector) {
        button.target = self
        button.action = action
        button.isBordered = false
        button.alignment = .left
        button.font = .systemFont(ofSize: 13, weight: .medium)
        button.imagePosition = .imageLeading
        button.contentTintColor = .secondaryLabelColor
        button.heightAnchor.constraint(equalToConstant: 26).isActive = true
        updateDisclosure(button, expanded: false)
    }

    private func updateDisclosure(_ button: NSButton, expanded: Bool) {
        button.image = NSImage(systemSymbolName: expanded ? "chevron.down" : "chevron.right",
                               accessibilityDescription: nil)
        button.setAccessibilityValue(expanded ? "已展开" : "已折叠")
    }

    @objc private func toggleOtherAgents() {
        otherAgentsExpanded.toggle()
        otherAgents.isHidden = !otherAgentsExpanded
        updateDisclosure(otherDisclosure, expanded: otherAgentsExpanded)
    }

    @objc private func toggleSettings() {
        settingsExpanded.toggle()
        settingsPanel.isHidden = !settingsExpanded
        updateDisclosure(settingsDisclosure, expanded: settingsExpanded)
    }

    private func currentSettings() -> DisplaySettings {
        var value = DisplaySettings()
        value.font_size = Int(fontSlider.doubleValue.rounded())
        value.brightness = Int(brightnessSlider.doubleValue.rounded())
        value.show_title = titleToggle.state == .on
        value.animation = animationToggle.state == .on
        value.color_mode = colorMode.indexOfSelectedItem == 1 ? "custom" : "agent"
        let color = colorWell.color.usingColorSpace(.sRGB) ?? .white
        value.custom_color = String(format: "#%02X%02X%02X", Int((color.redComponent * 255).rounded()),
                                    Int((color.greenComponent * 255).rounded()), Int((color.blueComponent * 255).rounded()))
        value.work_theme = "classic"
        value.dot_pattern = dotPatternValues[max(0, min(dotPatternValues.count - 1, dotPattern.indexOfSelectedItem))]
        value.idle_theme = idleThemeValues[max(0, min(idleThemeValues.count - 1, idleTheme.indexOfSelectedItem))]
        value.android_theme = androidThemeValues[max(0, min(androidThemeValues.count - 1, androidTheme.indexOfSelectedItem))]
        value.android_orientation = androidOrientationValues[max(0, min(androidOrientationValues.count - 1, androidOrientation.indexOfSelectedItem))]
        value.android_brightness = Int(androidBrightness.doubleValue.rounded())
        value.android_night_dim = androidNightDim.state == .on
        value.android_layout = androidLayoutValues[max(0, min(androidLayoutValues.count - 1, androidLayout.indexOfSelectedItem))]
        value.android_fps = androidFPSValues[max(0, min(androidFPSValues.count - 1, androidFPS.indexOfSelectedItem))]
        return value
    }

    private func showSettings(_ value: [String: Any]) {
        updatingControls = true
        defer { updatingControls = false }
        fontSlider.doubleValue = Double(value["font_size"] as? Int ?? 76)
        brightnessSlider.doubleValue = Double(value["brightness"] as? Int ?? 191)
        titleToggle.state = value["show_title"] as? Bool == false ? .off : .on
        animationToggle.state = value["animation"] as? Bool == false ? .off : .on
        colorMode.selectItem(at: value["color_mode"] as? String == "custom" ? 1 : 0)
        dotPattern.selectItem(at: dotPatternValues.firstIndex(of: value["dot_pattern"] as? String ?? "agent_status") ?? 0)
        idleTheme.selectItem(at: idleThemeValues.firstIndex(of: value["idle_theme"] as? String ?? "clock") ?? 0)
        androidTheme.selectItem(at: androidThemeValues.firstIndex(of: value["android_theme"] as? String ?? "auto") ?? 0)
        androidOrientation.selectItem(at: androidOrientationValues.firstIndex(of: value["android_orientation"] as? String ?? "auto") ?? 0)
        androidBrightness.doubleValue = Double(value["android_brightness"] as? Int ?? 0)
        androidNightDim.state = value["android_night_dim"] as? Bool == false ? .off : .on
        androidLayout.selectItem(at: androidLayoutValues.firstIndex(of: value["android_layout"] as? String ?? "single") ?? 0)
        androidFPS.selectItem(at: androidFPSValues.firstIndex(of: value["android_fps"] as? Int ?? 30) ?? 1)
        if let hex = value["custom_color"] as? String, hex.count == 7,
           let number = UInt32(hex.dropFirst(), radix: 16) {
            colorWell.color = NSColor(srgbRed: CGFloat((number >> 16) & 255) / 255,
                                      green: CGFloat((number >> 8) & 255) / 255,
                                      blue: CGFloat(number & 255) / 255, alpha: 1)
        } else {
            colorWell.color = .white
        }
        settingsBaseline = currentSettings()
        updateControlLabels()
    }

    private func updateControlLabels() {
        fontValue.stringValue = hasSettings ? String(Int(fontSlider.doubleValue.rounded())) : "—"
        let requested = Int(brightnessSlider.doubleValue.rounded())
        brightnessValue.stringValue = hasSettings ? "\(Int((Double(requested) / 255 * 100).rounded()))%" : "—"
        let handheldBrightness = Int(androidBrightness.doubleValue.rounded())
        androidBrightnessValue.stringValue = hasSettings ? (handheldBrightness == 0 ? "系统" : "\(handheldBrightness)%") : "—"
        if deviceReachable, let actual = deviceBrightness {
            let percent = Int((Double(actual) / 255 * 100).rounded())
            brightnessValue.toolTip = "设备当前亮度：\(percent)%"
            brightnessValue.textColor = actual == requested ? .secondaryLabelColor : .systemOrange
        } else {
            brightnessValue.toolTip = "等待设备确认亮度"
            brightnessValue.textColor = hasSettings ? .systemOrange : .secondaryLabelColor
        }
        colorWell.isEnabled = hasStatus && hasSettings && colorMode.indexOfSelectedItem == 1
        updatePetControls()
        updateThemePreviews()
    }

    private func updateButtons() {
        applyButton.isEnabled = hasStatus && hasSettings && dirty && !actionPending
        let canStart = hasDeviceStatus ? devices.contains { $0.configured && !$0.active } : !running
        let canStop = hasDeviceStatus ? devices.contains { $0.active } : running
        startButton.isEnabled = hasStatus && canStart && !actionPending
        stopButton.isEnabled = hasStatus && canStop && !actionPending
        startButton.isHidden = !canStart
        stopButton.isHidden = !canStop
        updateDeviceControls()
        wifiButton.isHidden = deviceReachable
        wifiButton.isEnabled = !actionPending
        updateWiFiControls()
        updateGrokControls()
        applyButton.isHidden = navigation.selectedSegment != 1 && !dirty
        dirtyLabel.stringValue = dirty ? "未应用更改" : ""
        for control: NSControl in [fontSlider, brightnessSlider, titleToggle, animationToggle, colorMode, dotPattern, idleTheme,
                                  androidTheme, androidOrientation, androidBrightness, androidNightDim, androidLayout, androidFPS] {
            control.isEnabled = hasStatus && hasSettings
        }
        updateControlLabels()
        if actionPending { activity.startAnimation(nil) } else { activity.stopAnimation(nil) }
    }

    private func showError(_ message: String?) {
        let text = message?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        errorLabel.stringValue = String(text.prefix(180))
        errorLabel.toolTip = text.isEmpty ? nil : text
        errorLabel.isHidden = text.isEmpty
        errorBanner.isHidden = text.isEmpty
    }

    @objc private func settingsChanged(_ sender: Any?) {
        guard !updatingControls else { return }
        editRevision += 1
        dirty = !currentSettings().changes(from: settingsBaseline).isEmpty
        operationError = nil
        updateControlLabels()
        updateButtons()
    }

    @objc private func refresh() {
        refreshPreview()
        refreshTimesGatePreview()
        guard !statusPending else { return }
        statusPending = true
        let weatherRevision = weatherConfigRevision
        let servicesRevision = deviceRevision
        let petsRevision = petRevision
        let displayRevision = settingsWriteRevision
        backend.request("status") { [weak self] result in
            guard let self = self else { return }
            self.statusPending = false
            switch result {
            case .success(let data):
                self.showSnapshot(data,
                                  includeWeather: weatherRevision == self.weatherConfigRevision && !self.weatherActionPending,
                                  includeDevices: servicesRevision == self.deviceRevision && !self.actionPending,
                                  includePets: petsRevision == self.petRevision && !self.actionPending,
                                  includeSettings: displayRevision == self.settingsWriteRevision && !self.actionPending)
            case .failure(let error):
                self.hasStatus = false
                self.deviceReachable = false
                self.deviceBrightness = nil
                self.deviceLabel.stringValue = "无法读取设备状态"
                self.deviceLabel.textColor = .systemRed
                self.showError(error.localizedDescription)
                self.updateButtons()
            }
        }
    }

    private func showSnapshot(_ data: [String: Any], includeWeather: Bool = true, includeDevices: Bool = true,
                              includePets: Bool = true, includeSettings: Bool = true) {
        let firstSnapshot = !hasStatus
        hasStatus = true
        running = data["running"] as? Bool ?? false
        if includeDevices, let values = data["devices"] as? [[String: Any]] { showDevices(values) }
        if includePets, let pets = data["pets"] as? [String: Any] { showPets(pets) }
        let device = data["device"] as? [String: Any] ?? [:]
        let ip = device["ip"] as? String ?? "设备"
        let reachable = device["reachable"] as? Bool ?? false
        deviceReachable = reachable
        deviceBrightness = reachable ? device["brightness"] as? Int : nil
        let deliveryError = (data["error"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let delivery: String
        if !running {
            delivery = "已停止"
            deviceLabel.textColor = .secondaryLabelColor
        } else if !reachable {
            delivery = "等待设备"
            deviceLabel.textColor = .systemOrange
        } else if !deliveryError.isEmpty {
            delivery = "同步异常"
            deviceLabel.textColor = .systemRed
        } else if data["delivered"] as? Bool == true {
            delivery = "已同步"
            deviceLabel.textColor = .systemGreen
        } else {
            delivery = "等待设备"
            deviceLabel.textColor = .systemOrange
        }
        deviceLabel.stringValue = "\(delivery)  \(ip)"
        let integrations = data["integrations"] as? [String: Any] ?? [:]
        if includeWeather { showWeather(data["weather"] as? [String: Any] ?? [:]) }
        let updatedGrok = GrokIntegration(integrations["grok"] as? [String: Any] ?? [:])
        let grokChanged = grokIntegration != updatedGrok
        grokIntegration = updatedGrok
        if grokIntegration.enabled {
            grokConsent.state = .off
            grokConsentCard.isHidden = true
        }
        let updatedRows = (data["agents"] as? [[String: Any]] ?? []).map(AgentRow.init)
        if firstSnapshot || grokChanged || rows != updatedRows {
            rows = updatedRows
            rebuildAgentLists()
        }
        let screen = data["screen"] as? [String: Any] ?? [:]
        let source = screen["source"] as? String ?? ""
        let name = rows.first { $0.id == source }?.name ?? source
        let state = screen["state"] as? String ?? "unknown"
        let names = ["working": "工作中", "approval": "等待批准", "waiting": "等待批准", "question": "等待回答",
                     "error": "需要检查", "done": "已完成", "quiet": "空闲", "idle": "待机", "away": "已离开",
                     "recap": "离开期间", "unknown": "状态待确认", "offline": "连接中断"]
        let stateName = names[state] ?? "状态待确认"
        if let count = screen["carousel_count"] as? Int, count > 1 {
            let interval = screen["carousel_interval_seconds"] as? Int
                ?? ((device["protocol"] as? String) == "native" ? 30 : 5)
            currentLabel.stringValue = "\(count) 个会话"
            currentLabel.setAccessibilityLabel("\(count) 个会话自动轮播")
            preview.setAccessibilityLabel("小屏轮播预览，\(count) 个会话，每 \(interval) 秒横滑")
        } else {
            currentLabel.stringValue = name.isEmpty || ["quiet", "idle", "away", "recap"].contains(state)
                ? stateName : "\(name) · \(stateName)"
            currentLabel.setAccessibilityLabel(currentLabel.stringValue)
            preview.setAccessibilityLabel("当前小屏画面，\(currentLabel.stringValue)")
        }
        currentLabel.toolTip = screen["updated_at"] as? String
        currentProjectLabel.isHidden = true
        if includeSettings, !hasSettings || (!dirty && !actionPending), let settings = data["settings"] as? [String: Any] {
            hasSettings = true
            showSettings(settings)
        }
        showError(operationError ?? data["error"] as? String)
        updateButtons()
        refreshPreview()
        ensureWindowSize()
    }

    private func refreshPreview() {
        let url = backend.previewURL
        guard let data = try? Data(contentsOf: url), data != previewData,
              let image = NSImage(data: data) else { return }
        previewData = data
        preview.image = image
        previewPlaceholder.isHidden = true
        let modified = try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        if let date = modified {
            let time = DateFormatter.localizedString(from: date, dateStyle: .none, timeStyle: .medium)
            preview.toolTip = "本地画面 · \(time)"
        } else {
            preview.toolTip = "当前本地画面"
        }
    }

    @objc private func applySettings() {
        guard hasStatus && hasSettings && dirty && !actionPending else { return }
        let revision = editRevision
        let submitted = currentSettings()
        let patch = submitted.changes(from: settingsBaseline)
        guard !patch.isEmpty else { dirty = false; updateButtons(); return }
        settingsWriteRevision += 1
        actionPending = true
        updateButtons()
        backend.request("set", payload: patch) { [weak self] result in
            guard let self = self else { return }
            self.actionPending = false
            self.settingsWriteRevision += 1
            switch result {
            case .success(let data):
                // Edits made during the request remain a draft relative to the
                // submitted controls, never relative to unseen remote changes.
                self.settingsBaseline = submitted
                self.dirty = revision != self.editRevision
                    && !self.currentSettings().changes(from: submitted).isEmpty
                if !self.dirty, let settings = data["settings"] as? [String: Any] {
                    self.showSettings(settings)
                }
                self.operationError = nil
                self.showError(nil)
            case .failure(let error):
                self.operationError = error.localizedDescription
                self.showError(error.localizedDescription)
            }
            self.updateButtons()
            self.refresh()
        }
    }

    @objc private func start() { runAction("start") }
    @objc private func stop() { runAction("stop") }
    private func runAction(_ action: String, payload: [String: Any]? = nil) {
        guard hasStatus && !actionPending else { return }
        if action == "start" || action == "stop" || action.hasPrefix("device-") { deviceRevision += 1 }
        actionPending = true
        updateButtons()
        backend.request(action, payload: payload) { [weak self] result in
            guard let self = self else { return }
            self.actionPending = false
            switch result {
            case .failure(let error):
                self.operationError = error.localizedDescription
                self.showError(error.localizedDescription)
            case .success(let data):
                self.operationError = nil
                if let values = data["devices"] as? [[String: Any]] {
                    self.showDevices(values)
                } else if let value = data["device"] as? [String: Any] {
                    self.showDevice(value)
                }
                if action == "grok-connect" || action == "grok-disconnect" {
                    self.grokConsent.state = .off
                    self.grokConsentCard.isHidden = true
                }
            }
            self.updateButtons()
            self.refresh()
        }
    }

    private func statePresentation(_ state: String) -> (String, String, NSColor) {
        switch state {
        case "working": return ("工作中", "circle.fill", .systemGreen)
        case "approval", "waiting": return ("等待批准", "hand.raised.fill", .systemOrange)
        case "question": return ("等待回答", "questionmark.circle.fill", .systemOrange)
        case "error": return ("需要检查", "exclamationmark.circle.fill", .systemRed)
        case "done": return ("已完成", "checkmark.circle.fill", .systemGreen)
        case "quiet": return ("空闲", "moon.fill", .secondaryLabelColor)
        case "idle": return ("待机", "moon.fill", .secondaryLabelColor)
        case "away": return ("已离开", "moon.fill", .secondaryLabelColor)
        case "recap": return ("离开期间", "clock", .secondaryLabelColor)
        case "offline": return ("连接中断", "wifi.slash", .systemOrange)
        default: return ("状态待确认", "circle.dotted", .secondaryLabelColor)
        }
    }

    private func agentView(_ item: AgentRow, detailed: Bool = true, session: SessionRow? = nil,
                           showGrokControl: Bool = false) -> NSView {
        let icon = NSImageView()
        if let path = item.iconPath, path.hasPrefix("/") {
            if let cached = iconCache[path] { icon.image = cached }
            else if let image = NSImage(contentsOfFile: path) {
                iconCache[path] = image
                icon.image = image
            }
        }
        if icon.image == nil {
            icon.image = NSImage(systemSymbolName: "terminal", accessibilityDescription: nil)
            icon.contentTintColor = .secondaryLabelColor
        }
        icon.imageScaling = .scaleProportionallyUpOrDown
        icon.widthAnchor.constraint(equalToConstant: detailed ? 34 : 28).isActive = true
        icon.heightAnchor.constraint(equalToConstant: detailed ? 34 : 28).isActive = true
        icon.setAccessibilityLabel(item.name + " 图标")
        let name = label(item.name)
        name.font = .systemFont(ofSize: detailed ? 14 : 13, weight: .semibold)
        name.lineBreakMode = .byTruncatingTail
        name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let (stateName, _, stateColor) = statePresentation(session?.state ?? item.state)
        var sessionStatus = stateName
        if let elapsed = session?.elapsedSeconds, session?.state == "working" {
            sessionStatus += elapsed < 60 ? " · <1m" : " · \(elapsed / 60)m"
        }
        let status = label(item.active ? sessionStatus : (item.status ?? "未发现"))
        status.font = .systemFont(ofSize: 11)
        status.textColor = item.active ? stateColor : .secondaryLabelColor
        if item.id == "grok" {
            status.stringValue = grokIntegration.connected
                ? (item.active ? sessionStatus : "已连接") : grokIntegration.disconnectedLabel
            status.textColor = grokIntegration.connected
                ? (item.active ? stateColor : .systemGreen) : .secondaryLabelColor
            status.toolTip = grokIntegration.error
        }
        status.setContentHuggingPriority(.required, for: .horizontal)
        let firstLine = horizontal([name, status], spacing: 10)
        let text = vertical([firstLine], spacing: 7)
        text.setContentHuggingPriority(.defaultLow, for: .horizontal)
        text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        stretch([firstLine], in: text)
        let title: String
        if let session = session { title = session.title.isEmpty ? session.project : session.title }
        else { title = item.title.isEmpty ? item.project : item.title }
        if detailed && item.active && !title.isEmpty {
            let taskTitle = NSTextField(wrappingLabelWithString: title)
            taskTitle.font = .systemFont(ofSize: 13)
            taskTitle.textColor = .secondaryLabelColor
            taskTitle.maximumNumberOfLines = 3
            taskTitle.lineBreakMode = .byTruncatingTail
            taskTitle.toolTip = title
            text.addArrangedSubview(taskTitle)
            stretch([taskTitle], in: text)
        }
        if session == nil && item.activeCount > 1 {
            let count = label("\(item.activeCount) 个会话")
            count.font = .systemFont(ofSize: 11)
            count.textColor = .tertiaryLabelColor
            text.addArrangedSubview(count)
        }
        let row = horizontal([icon, text], spacing: 12)
        if item.id == "grok" && showGrokControl {
            let button = NSButton(title: grokIntegration.enabled ? "断开" : "连接", target: self,
                                  action: #selector(grokConnectionAction))
            button.bezelStyle = .rounded
            button.controlSize = .small
            button.setContentHuggingPriority(.required, for: .horizontal)
            button.setContentCompressionResistancePriority(.required, for: .horizontal)
            grokRowButtons.append(button)
            row.addArrangedSubview(button)
        }
        row.alignment = .top
        row.heightAnchor.constraint(greaterThanOrEqualToConstant: detailed ? 52 : 34).isActive = true
        row.setAccessibilityElement(!(item.id == "grok" && showGrokControl))
        row.setAccessibilityLabel([item.name, status.stringValue, detailed ? title : ""].filter { !$0.isEmpty }.joined(separator: "，"))
        return row
    }

    private func rebuildAgentLists() {
        let previousOffset = overviewScroll?.contentView.bounds.origin ?? .zero
        grokRowButtons.removeAll()
        for list in [activeAgents, otherAgents, connectionAgents] {
            for view in list.arrangedSubviews { list.removeArrangedSubview(view); view.removeFromSuperview() }
        }
        let active = rows.filter { $0.active }
        let inactive = rows.filter { !$0.active }
        activeHeading.stringValue = active.isEmpty ? "当前状态" : "活跃会话"
        if active.isEmpty {
            for list in [activeAgents, connectionAgents] {
                let empty = label(hasStatus ? "暂无活跃会话" : "正在读取…")
                empty.font = .systemFont(ofSize: 14)
                empty.textColor = .secondaryLabelColor
                list.addArrangedSubview(empty)
                stretch([empty], in: list)
            }
        }
        for item in active {
            // The physical display has six pages; the desktop list keeps every
            // current session, including multiple sessions from one agent.
            let sessionViews = item.sessions.isEmpty ? [agentView(item)]
                : item.sessions.map { agentView(item, session: $0) }
            for view in sessionViews {
                activeAgents.addArrangedSubview(view)
                stretch([view], in: activeAgents)
            }
            let connection = agentView(item, detailed: false, showGrokControl: true)
            connectionAgents.addArrangedSubview(connection)
            stretch([connection], in: connectionAgents)
        }
        for item in inactive {
            let view = agentView(item, detailed: false, showGrokControl: true)
            otherAgents.addArrangedSubview(view)
            stretch([view], in: otherAgents)
        }
        otherDisclosure.title = "其他 Agent (\(inactive.count))"
        otherDisclosure.isEnabled = !inactive.isEmpty
        otherAgents.isHidden = !otherAgentsExpanded || inactive.isEmpty
        updateGrokControls()
        if let scroll = overviewScroll {
            scroll.documentView?.layoutSubtreeIfNeeded()
            let height = scroll.documentView?.bounds.height ?? 0
            let maximum = max(0, height - scroll.contentView.bounds.height)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: min(maximum, max(0, previousOffset.y))))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
    }

}

@main
private struct AgentScreenMain {
    static func main() {
        let application = NSApplication.shared
        let controller = Controller()
        application.delegate = controller
        withExtendedLifetime(controller) { application.run() }
    }
}
