import CoreBluetooth
import Darwin
import Foundation

// Only connect to the user's named display. Never subscribe or send commands.
final class Inspector: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
  var central: CBCentralManager!
  var screen: CBPeripheral?
  var pending = 0
  var failed = false
  var closing = false
  let name: String
  let info: [String: String] = [
    "2A24": "model", "2A26": "firmware", "2A27": "hardware", "2A28": "software",
    "2A29": "manufacturer",
  ]
  init(_ target: String) {
    name = target
    super.init()
  }
  func start() {
    print("CoreBluetooth authorization", CBManager.authorization.rawValue)
    central = CBCentralManager(
      delegate: self, queue: .main,
      options: [CBCentralManagerOptionShowPowerAlertKey: false])
    DispatchQueue.main.asyncAfter(deadline: .now() + 100) { self.finish("timeout", 1) }
  }
  func finish(_ result: String, _ status: Int32) {
    if closing { return }
    closing = true
    if central.isScanning { central.stopScan() }
    print(result)
    if let p = screen, p.state != .disconnected {
      central.cancelPeripheralConnection(p)
      DispatchQueue.main.asyncAfter(deadline: .now() + 1) { exit(status) }
    } else {
      exit(status)
    }
  }
  func centralManagerDidUpdateState(_ manager: CBCentralManager) {
    print("state", manager.state.rawValue, "authorization", CBManager.authorization.rawValue)
    switch manager.state {
    case .poweredOn:
      if screen == nil {
        print("scanning", name)
        manager.scanForPeripherals(withServices: nil, options: nil)
      }
    case .unknown, .resetting: break
    default: finish("Bluetooth unavailable", 2)
    }
  }
  func centralManager(
    _ manager: CBCentralManager, didDiscover p: CBPeripheral, advertisementData data: [String: Any],
    rssi: NSNumber
  ) {
    guard screen == nil, (data[CBAdvertisementDataLocalNameKey] as? String ?? p.name) == name else {
      return
    }
    screen = p
    manager.stopScan()
    p.delegate = self
    print("matched", name, "rssi", rssi, "services", data[CBAdvertisementDataServiceUUIDsKey] ?? [])
    manager.connect(p, options: nil)
  }
  func centralManager(_ manager: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?)
  { finish("connect failed", 3) }
  func centralManager(
    _ manager: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?
  ) { finish("disconnected early", 3) }
  func centralManager(_ manager: CBCentralManager, didConnect p: CBPeripheral) {
    print(
      "connected, maximum write lengths (with/without response)",
      p.maximumWriteValueLength(for: .withResponse),
      p.maximumWriteValueLength(for: .withoutResponse))
    p.discoverServices(nil)
  }
  func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
    guard error == nil, let services = p.services, !services.isEmpty else {
      finish("no services", 4)
      return
    }
    pending = services.count
    for s in services {
      print("service", s.uuid.uuidString)
      p.discoverCharacteristics(nil, for: s)
    }
  }
  func complete(_ error: Error?) {
    if error != nil { failed = true }
    pending -= 1
    if pending == 0 { finish(failed ? "partial" : "complete", failed ? 5 : 0) }
  }
  func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor s: CBService, error: Error?) {
    defer { complete(error) }
    guard error == nil else { return }
    for c in s.characteristics ?? [] {
      let id = c.uuid.uuidString
      let flags: [(CBCharacteristicProperties, String)] = [
        (.read, "read"), (.write, "write"), (.writeWithoutResponse, "writeNoResponse"),
        (.notify, "notify"), (.indicate, "indicate"),
      ]
      print(
        s.uuid.uuidString, id,
        flags.filter { c.properties.contains($0.0) }.map { $0.1 }.joined(separator: ","))
      if c.properties.contains(.read)
        && ((s.uuid.uuidString == "180A" && info[id] != nil)
          || (s.uuid.uuidString == "180F" && id == "2A19"))
      {
        pending += 1
        p.readValue(for: c)
      }
    }
  }
  func peripheral(_ p: CBPeripheral, didUpdateValueFor c: CBCharacteristic, error: Error?) {
    defer { complete(error) }
    guard error == nil, let value = c.value else { return }
    if let field = info[c.uuid.uuidString] {
      print(
        field,
        String(decoding: value.prefix(80), as: UTF8.self).components(
          separatedBy: .controlCharacters
        ).joined())
    } else if c.uuid.uuidString == "2A19", let level = value.first {
      print("battery", level)
    }
  }
}
let configured = Bundle.main.object(forInfoDictionaryKey: "TargetDisplay") as? String
if configured != nil {
  let report = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent(
    "inspection.log")
  guard freopen(report.path, "w", stdout) != nil else { exit(73) }
}
setbuf(stdout, nil)
guard let target = configured ?? CommandLine.arguments.dropFirst().first,
  target.range(of: "^TL[0-9]{10}$", options: .regularExpression) != nil
else { exit(64) }
let reader = Inspector(target)
reader.start()
RunLoop.main.run()
