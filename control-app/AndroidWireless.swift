import AppKit
import dnssd

/// Advertise only on the interface whose private IPv4 address the bridge bound.
/// No SSID, location access, network scans, or changes to the Mac's Wi-Fi.
struct AndroidLAN: Equatable {
    let name: String
    let ip: String
    var address: String { "\(ip):18405" }

    static func accepts(name: String, ip: String) -> Bool {
        var bytes = [UInt8](repeating: 0, count: 4)
        guard name.hasPrefix("en"), Int(name.dropFirst(2)) != nil,
              inet_pton(AF_INET, ip, &bytes) == 1 else { return false }
        return bytes[0] == 10 || (bytes[0] == 172 && (16...31).contains(bytes[1]))
            || (bytes[0] == 192 && bytes[1] == 168) || (bytes[0] == 169 && bytes[1] == 254)
    }

    static func available() -> [AndroidLAN] {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0, let head = first else { return [] }
        defer { freeifaddrs(head) }
        var list: [AndroidLAN] = []
        for node in sequence(first: head, next: { $0.pointee.ifa_next }) {
            let item = node.pointee
            guard let address = item.ifa_addr, address.pointee.sa_family == AF_INET,
                  item.ifa_flags & UInt32(IFF_UP) != 0 else { continue }
            var host = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard getnameinfo(address, socklen_t(address.pointee.sa_len), &host,
                              socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { continue }
            let ip = String(cString: host), name = String(cString: item.ifa_name)
            if accepts(name: name, ip: ip) { list.append(AndroidLAN(name: name, ip: ip)) }
        }
        return list.sorted {
            if $0.ip.hasPrefix("169.254.") != $1.ip.hasPrefix("169.254.") {
                return $1.ip.hasPrefix("169.254.")
            }
            return $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }
    }
}

final class AndroidWireless: NSObject {
    private let bridge: AndroidBridge
    private let preference = "AndroidWirelessInterface"
    private var options: [AndroidLAN] = []
    private var selected: AndroidLAN?
    private var service: DNSServiceRef?
    private var bound: AndroidLAN?
    private var pending = false
    private var paired: Bool
    private var pairing = false
    private var confirmationID: String?
    private var approvingID: String?
    private var notice: String?
    private var failure: String?
    var active: Bool { pending || bound != nil }
    var didStop: (() -> Void)?

    let menu = NSPopUpButton(frame: .zero, pullsDown: false)
    let address = NSTextField(labelWithString: "")
    let message = NSTextField(wrappingLabelWithString: "")
    let code = NSTextField(labelWithString: "")
    let pair = NSButton(title: "无线配对", target: nil, action: nil)
    let cancel = NSButton(title: "取消", target: nil, action: nil)
    let forget = NSButton(title: "取消配对", target: nil, action: nil)
    let approve = NSButton(title: "号码一致，配对", target: nil, action: nil)

    init(bridge: AndroidBridge, paired: Bool) {
        self.bridge = bridge
        self.paired = paired
        super.init()
        bridge.wirelessChanged = { [weak self] event in self?.receive(event) }
        bridge.disconnected = { [weak self] in
            guard let self = self, self.active else { return }
            self.reset()
            self.failure = "Android 服务已停止，请检查端口 18404 后重试。"
            self.update()
        }
        menu.target = self
        menu.action = #selector(selectNetwork)
        menu.setAccessibilityLabel("Android 无线连接地址")
        address.isSelectable = true
        address.font = .monospacedDigitSystemFont(ofSize: 13, weight: .regular)
        message.font = .systemFont(ofSize: 13)
        message.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        message.setContentHuggingPriority(.defaultLow, for: .horizontal)
        code.font = .monospacedDigitSystemFont(ofSize: 23, weight: .semibold)
        code.setContentCompressionResistancePriority(.required, for: .horizontal)
        for button in [pair, cancel, forget, approve] {
            button.target = self
            button.controlSize = .large
            button.setContentCompressionResistancePriority(.required, for: .horizontal)
            button.setContentHuggingPriority(.required, for: .horizontal)
        }
        pair.action = #selector(beginPairing)
        cancel.action = #selector(cancelPairing)
        forget.action = #selector(forgetDevice)
        approve.action = #selector(confirmPairing)
        update()
    }

    /// Recheck DHCP changes using the App's existing refresh timer. Don't open
    /// a fresh pairing window after a network change or on App restart.
    func refresh() {
        guard !pending else { return }
        let next = AndroidLAN.available()
        guard next != options else { return }
        options = next
        let preferred = selected?.name ?? UserDefaults.standard.string(forKey: preference)
        let choice = options.first { $0 == selected } ?? options.first { $0.name == preferred } ?? options.first
        menu.removeAllItems()
        for option in options { menu.addItem(withTitle: "\(option.ip) · \(option.name)") }
        if let choice = choice, let index = options.firstIndex(of: choice) { menu.selectItem(at: index) }
        change(to: choice)
    }

    @objc private func selectNetwork() {
        guard options.indices.contains(menu.indexOfSelectedItem) else { return }
        change(to: options[menu.indexOfSelectedItem])
    }

    private func change(to network: AndroidLAN?) {
        guard selected != network else { update(); return }
        selected = network
        failure = nil
        notice = nil
        let wasActive = active
        advertise(nil)
        if paired, let network = network {
            send("wireless-start", address: network.address)
        } else if wasActive {
            send("wireless-pause")
        } else {
            update()
        }
    }

    @objc private func beginPairing() {
        guard let selected = selected, !pending else { return }
        send(paired && bound == nil ? "wireless-start" : "wireless-pair", address: selected.address)
    }

    @objc private func cancelPairing() { send("wireless-cancel") }

    @objc private func confirmPairing() {
        guard let id = confirmationID, !pending, pairing else { return }
        send("wireless-approve", id: id)
    }

    @objc private func forgetDevice() {
        guard let window = forget.window else { return }
        let alert = NSAlert()
        alert.messageText = "取消 Android 无线配对？"
        alert.informativeText = "已配对的设备将无法再通过无线连接此 Mac。"
        alert.addButton(withTitle: "保留")
        alert.addButton(withTitle: "取消配对")
        alert.beginSheetModal(for: window) { [weak self] response in
            if response == .alertSecondButtonReturn { self?.send("wireless-stop") }
        }
    }

    private func send(_ command: String, address: String? = nil, id: String? = nil) {
        pending = true
        notice = nil
        failure = nil
        confirmationID = nil
        approvingID = id
        if id == nil { code.stringValue = "" }
        update()
        bridge.send(command, address: address, id: id)
    }

    private func reset() {
        pending = false
        pairing = false
        confirmationID = nil
        approvingID = nil
        code.stringValue = ""
        advertise(nil)
    }

    private func receive(_ event: AndroidBridge.Event) {
        pending = false
        paired = event.paired ?? paired
        pairing = event.state == "pairing" || event.state == "confirm"
        failure = nil
        notice = nil
        confirmationID = nil
        // The pairing window has closed. Leave the digits visible briefly
        // while the user finishes verification on the Android screen.
        if paired, event.state == "ready", event.reason == "approved", let id = approvingID {
            DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                guard let self = self, self.approvingID == id else { return }
                self.approvingID = nil
                self.code.stringValue = ""
                self.update()
            }
        } else {
            approvingID = nil
            code.stringValue = ""
        }
        let listener = options.first { $0.address == event.address }
        if event.state == "error", let listener = listener, let index = options.firstIndex(of: listener) {
            // A failed rebind can leave the previous listener active.
            selected = listener
            menu.selectItem(at: index)
        }
        advertise(listener)
        if event.state == "confirm", listener == selected, listener != nil,
           let id = event.id, !id.isEmpty, let digits = event.code,
           digits.utf8.count == 6, digits.utf8.allSatisfy({ (48...57).contains($0) }) {
            confirmationID = id
            code.stringValue = digits
        } else if event.reason == "expired" {
            notice = "配对已超时，请重试。"
        } else if event.state == "error" {
            if event.reason == "bind" {
                failure = "请检查局域网连接及端口 18405。"
            } else {
                failure = event.reason == "unpaired" ? "请重新配对。" : "无线连接失败，请重试。"
            }
        }
        if paired, let listener = listener, event.state == "ready" {
            UserDefaults.standard.set(listener.name, forKey: preference)
        }
        update()
        if listener == nil && !paired && !pairing { didStop?() }
    }

    private func advertise(_ network: AndroidLAN?) {
        guard network != bound else { return }
        if let service = service { DNSServiceRefDeallocate(service) }
        service = nil
        bound = network
        guard let network = network else { return }
        let index = if_nametoindex(network.name)
        guard index != 0 else { return }
        // No TXT fields. A manually entered address works even if mDNS is blocked.
        DNSServiceRegister(&service, 0, index, nil, "_agent-screen._tcp", "local.", nil,
                           UInt16(18405).bigEndian, 0, nil, nil, nil)
    }

    private func update() {
        let confirming = confirmationID != nil
        let showingCode = confirming || approvingID != nil
        // Keep the fallback IP readable and selectable while pairing.
        menu.isHidden = options.count < 2 || pairing || showingCode
        menu.isEnabled = !pending
        address.isHidden = !menu.isHidden || selected == nil || showingCode
        address.stringValue = selected?.ip ?? ""
        code.isHidden = !showingCode
        approve.isHidden = !confirming
        approve.title = paired ? "号码一致，替换配对" : "号码一致，配对"
        cancel.isHidden = !pairing
        cancel.isEnabled = !pending
        forget.isHidden = !paired || pairing
        forget.isEnabled = !pending
        pair.isHidden = pairing
        pair.isEnabled = !pending && selected != nil
        pair.title = paired ? (bound == nil ? "恢复无线" : "重新配对") : "无线配对"
        message.textColor = failure == nil ? .secondaryLabelColor : .systemRed
        if let failure = failure { message.stringValue = failure }
        else if pending { message.stringValue = "正在处理…" }
        else if selected == nil { message.stringValue = "请连接 Wi-Fi 或以太网。" }
        else if confirming { message.stringValue = "核对 Android 上的号码" }
        else if approvingID != nil { message.stringValue = "已允许，请在 Android 上完成配对。" }
        else if pairing { message.stringValue = "在 Android 上打开「无线配对」，选择这台 Mac。" }
        else if let notice = notice { message.stringValue = notice }
        else if paired && bound != nil { message.stringValue = "已授权无线连接" }
        else { message.stringValue = "Android 和 Mac 需接入同一局域网。" }
    }
}
