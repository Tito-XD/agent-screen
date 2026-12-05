import AppKit
import CoreLocation
import CoreWLAN

/// User-initiated Wi-Fi setup. Initializing this object does not request access,
/// scan, or change the network. Every completion is delivered on the main queue.
/// The app must provide NSLocationUsageDescription and
/// NSLocationWhenInUseUsageDescription in its Info.plist.
final class SystemWiFi: NSObject, CLLocationManagerDelegate {
    struct Network: Identifiable {
        let id: UUID
        let ssid: String?
        let rssi: Int
        let isSecure: Bool
        let isCurrent: Bool
        let is2GHz: Bool
        fileprivate let raw: CWNetwork
        fileprivate let interfaceName: String?
    }

    struct ScanResult {
        let networks: [Network]
        let currentSSID: String?
    }

    enum Failure: LocalizedError {
        case locationDisabled
        case permissionDenied
        case permissionRestricted
        case permissionPending
        case missingUsageDescription
        case appNotActive
        case noInterface
        case wifiDisabled
        case namesUnavailable
        case unnamedNetwork
        case invalidSSID
        case networkNotFound
        case enterpriseUnsupported
        case scanFailed(Int)
        case associationFailed(Int)
        case associationUnconfirmed

        var errorDescription: String? {
            switch self {
            case .locationDisabled:
                return "系统定位服务已关闭，无法读取 Wi-Fi 名称。请在系统设置的定位服务中开启。"
            case .permissionDenied:
                return "定位权限已被拒绝。请在系统设置 → 隐私与安全性 → 定位服务中允许 Agent Screen。"
            case .permissionRestricted:
                return "系统限制了定位权限，无法扫描 Wi-Fi。"
            case .permissionPending:
                return "尚未完成定位授权，请授权后再次扫描。"
            case .missingUsageDescription:
                return "App 缺少定位权限说明，请更新 Agent Screen 后重试。"
            case .appNotActive:
                return "请在 Agent Screen 窗口中点击扫描，以显示系统授权请求。"
            case .noInterface:
                return "未找到可用的 Wi-Fi 接口。"
            case .wifiDisabled:
                return "Mac 的 Wi-Fi 已关闭，请开启后重试。"
            case .namesUnavailable:
                return "系统未提供 Wi-Fi 名称。请确认定位服务已开启并允许 Agent Screen，然后重新扫描。"
            case .unnamedNetwork:
                return "该热点未提供名称，请选择屏幕上显示的热点。"
            case .invalidSSID:
                return "Wi-Fi 名称无效，请重新选择。"
            case .networkNotFound:
                return "未找到要连接的 Wi-Fi，请确认网络在附近后重试。"
            case .enterpriseUnsupported:
                return "此网络需要企业认证，请选择使用普通 Wi-Fi 密码的网络。"
            case .scanFailed(let code):
                return "Wi-Fi 扫描失败（\(code)），请重试。"
            case .associationFailed(let code):
                return "Wi-Fi 连接失败（\(code)）。请检查密码；已保存的网络也可能需要重新输入密码。"
            case .associationUnconfirmed:
                return "系统尚未确认连接到所选 Wi-Fi，请重试。"
            }
        }
    }

    private let worker = DispatchQueue(label: "cafe.tito.agent-screen.wifi", qos: .userInitiated)
    // These properties are accessed only on the main thread. The manager is
    // intentionally created lazily on that thread so its delegate has a run loop.
    private var locationManager: CLLocationManager?
    private var authorizationCallbacks: [(Result<Void, Error>) -> Void] = []
    private var requestingAuthorization = false
    private var authorizationTimeout: DispatchWorkItem?

    func scan(hotspotNames: [String] = [], completion: @escaping (Result<ScanResult, Error>) -> Void) {
        authorized { result in
            switch result {
            case .failure(let error): completion(.failure(error))
            case .success:
                self.worker.async {
                    do {
                        let interface = try self.interface()
                        let currentSSID = interface.ssid()
                        let currentBSSID = interface.bssid()
                        var found: [CWNetwork]
                        do { found = Array(try interface.scanForNetworks(withName: nil, includeHidden: true)) }
                        catch { throw Failure.scanFailed((error as NSError).code) }
                        var attempted = Set<String>()
                        for name in hotspotNames {
                            guard !name.isEmpty, name.utf8.count <= 32 else { throw Failure.invalidSSID }
                            guard attempted.insert(name).inserted,
                                  !found.contains(where: { $0.ssid == name }) else { continue }
                            let directed: Set<CWNetwork>
                            do { directed = try interface.scanForNetworks(withName: name) }
                            catch { throw Failure.scanFailed((error as NSError).code) }
                            // A response to a directed probe is not proof of its
                            // SSID. Keep the returned name, never the query name.
                            if !directed.contains(where: { $0.ssid == name }),
                               directed.contains(where: { $0.ssid?.isEmpty != false }) {
                                throw Failure.namesUnavailable
                            }
                            // Deduplicate below by actual SSID/band. An Array
                            // preserves a newly named result alongside an earlier
                            // anonymous CWNetwork with the same BSSID identity.
                            found.append(contentsOf: directed)
                        }
                        if !found.isEmpty && found.allSatisfy({ $0.ssid?.isEmpty != false }) {
                            throw Failure.namesUnavailable
                        }
                        // Keep a separate best result for each band. A dual-band
                        // SSID must retain its 2.4 GHz option for the ESP8266.
                        var strongest: [String: Network] = [:]
                        var unnamed: [Network] = []
                        for raw in found {
                            let ssid = raw.ssid.flatMap { $0.isEmpty ? nil : $0 }
                            let is2GHz = raw.wlanChannel?.channelBand == .band2GHz
                            let secure = !raw.supportsSecurity(.none)
                            let isCurrent = currentBSSID != nil && raw.bssid != nil
                                ? raw.bssid == currentBSSID : (ssid != nil && ssid == currentSSID)
                            let network = Network(id: UUID(), ssid: ssid, rssi: raw.rssiValue,
                                                  isSecure: secure, isCurrent: isCurrent,
                                                  is2GHz: is2GHz, raw: raw,
                                                  interfaceName: interface.interfaceName)
                            guard let ssid = ssid else { unnamed.append(network); continue }
                            let band = raw.wlanChannel?.channelBand.rawValue ?? 0
                            let key = "\(ssid.utf8.count):\(ssid):\(band):\(secure)"
                            if strongest[key] == nil || raw.rssiValue > strongest[key]!.rssi {
                                strongest[key] = network
                            }
                        }
                        let networks = (Array(strongest.values) + unnamed).sorted {
                            if $0.rssi != $1.rssi { return $0.rssi > $1.rssi }
                            return ($0.ssid ?? "").localizedStandardCompare($1.ssid ?? "") == .orderedAscending
                        }
                        self.deliver(.success(ScanResult(networks: networks, currentSSID: currentSSID)), to: completion)
                    } catch { self.deliver(.failure(error), to: completion) }
                }
            }
        }
    }

    /// Associates only when explicitly called by the user's setup flow. The
    /// selected CWNetwork is retained by the DTO; no network is reconstructed.
    func connect(to network: Network, password: String?, completion: @escaping (Result<Void, Error>) -> Void) {
        authorized { result in
            switch result {
            case .failure(let error): completion(.failure(error))
            case .success:
                self.worker.async {
                    do {
                        guard let ssid = network.ssid, !ssid.isEmpty else { throw Failure.unnamedNetwork }
                        let interface = try self.interface(named: network.interfaceName)
                        try self.associate(interface, network: network.raw, expectedSSID: ssid, password: password)
                        self.deliver(.success(()), to: completion)
                    } catch { self.deliver(.failure(error), to: completion) }
                }
            }
        }
    }

    /// Call after provisioning, including its failure path, to return to the
    /// chosen ordinary network. A nil password does not guarantee that macOS
    /// will reuse saved credentials; association failures are returned honestly.
    func restore(ssid: String, password: String?, completion: @escaping (Result<Void, Error>) -> Void) {
        guard !ssid.isEmpty, ssid.utf8.count <= 32 else {
            deliver(.failure(Failure.invalidSSID), to: completion)
            return
        }
        authorized { result in
            switch result {
            case .failure(let error): completion(.failure(error))
            case .success:
                self.worker.async {
                    do {
                        let interface = try self.interface()
                        if interface.ssid() == ssid {
                            self.deliver(.success(()), to: completion)
                            return
                        }
                        let found: Set<CWNetwork>
                        do { found = try interface.scanForNetworks(withName: ssid, includeHidden: true) }
                        catch { throw Failure.scanFailed((error as NSError).code) }
                        if !found.isEmpty && found.allSatisfy({ $0.ssid?.isEmpty != false }) {
                            throw Failure.namesUnavailable
                        }
                        guard let network = found.filter({ $0.ssid == ssid })
                            .max(by: { $0.rssiValue < $1.rssiValue }) else { throw Failure.networkNotFound }
                        try self.associate(interface, network: network, expectedSSID: ssid, password: password)
                        self.deliver(.success(()), to: completion)
                    } catch { self.deliver(.failure(error), to: completion) }
                }
            }
        }
    }

    private func interface(named name: String? = nil) throws -> CWInterface {
        let client = CWWiFiClient.shared()
        guard let interface = name == nil ? client.interface() : client.interface(withName: name) else {
            throw Failure.noInterface
        }
        guard interface.powerOn() else { throw Failure.wifiDisabled }
        return interface
    }

    private func associate(_ interface: CWInterface, network: CWNetwork,
                           expectedSSID: String, password: String?) throws {
        let enterprise: [CWSecurity] = [.enterprise, .wpaEnterprise, .wpaEnterpriseMixed,
                                        .wpa2Enterprise, .wpa3Enterprise]
        if enterprise.contains(where: { network.supportsSecurity($0) }) {
            throw Failure.enterpriseUnsupported
        }
        do { try interface.associate(to: network, password: password?.isEmpty == true ? nil : password) }
        catch { throw Failure.associationFailed((error as NSError).code) }
        // Association can succeed before DHCP. Report only the link state here;
        // the caller must retry its device HTTP request until the route is ready.
        guard interface.ssid() == expectedSSID else { throw Failure.associationUnconfirmed }
    }

    private func authorized(_ completion: @escaping (Result<Void, Error>) -> Void) {
        DispatchQueue.main.async {
            if self.locationManager == nil {
                let manager = CLLocationManager()
                self.locationManager = manager
                manager.delegate = self
            }
            guard let manager = self.locationManager else { return }
            switch manager.authorizationStatus {
            case .authorizedAlways, .authorizedWhenInUse: completion(.success(()))
            case .denied: completion(.failure(Failure.permissionDenied))
            case .restricted: completion(.failure(Failure.permissionRestricted))
            case .notDetermined:
                let keys = ["NSLocationUsageDescription", "NSLocationWhenInUseUsageDescription"]
                guard keys.allSatisfy({ (Bundle.main.object(forInfoDictionaryKey: $0) as? String)?.isEmpty == false }) else {
                    completion(.failure(Failure.missingUsageDescription))
                    return
                }
                guard NSApp?.isActive == true else {
                    completion(.failure(Failure.appNotActive))
                    return
                }
                self.authorizationCallbacks.append(completion)
                guard !self.requestingAuthorization else { return }
                self.requestingAuthorization = true
                self.worker.async {
                    let enabled = CLLocationManager.locationServicesEnabled()
                    DispatchQueue.main.async {
                        guard !self.authorizationCallbacks.isEmpty else { return }
                        guard enabled else {
                            self.finishAuthorization(.failure(Failure.locationDisabled))
                            return
                        }
                        let timeout = DispatchWorkItem { [weak self = self] in
                            self?.finishAuthorization(.failure(Failure.permissionPending))
                        }
                        self.authorizationTimeout = timeout
                        DispatchQueue.main.asyncAfter(deadline: .now() + 180, execute: timeout)
                        manager.requestWhenInUseAuthorization()
                    }
                }
            @unknown default: completion(.failure(Failure.permissionRestricted))
            }
        }
    }

    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        switch manager.authorizationStatus {
        case .authorizedAlways, .authorizedWhenInUse: finishAuthorization(.success(()))
        case .denied: finishAuthorization(.failure(Failure.permissionDenied))
        case .restricted: finishAuthorization(.failure(Failure.permissionRestricted))
        case .notDetermined: break
        @unknown default: finishAuthorization(.failure(Failure.permissionRestricted))
        }
    }

    private func finishAuthorization(_ result: Result<Void, Error>) {
        authorizationTimeout?.cancel()
        authorizationTimeout = nil
        requestingAuthorization = false
        let callbacks = authorizationCallbacks
        authorizationCallbacks.removeAll()
        callbacks.forEach { $0(result) }
    }

    private func deliver<T>(_ result: Result<T, Error>, to completion: @escaping (Result<T, Error>) -> Void) {
        DispatchQueue.main.async { completion(result) }
    }
}
