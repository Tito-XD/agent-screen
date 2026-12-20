import CoreBluetooth
import Foundation

// Dedicated transport for a single preselected screen. No other service is accessible.
final class Radio: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
  let name: String
  var ready: () -> Void = {}
  var fault: (String) -> Void = { _ in }
  var receive: (Data) -> Void = { _ in }
  var diagnostic: (String) -> Void = { _ in }
  private var manager: CBCentralManager!
  private var peer: CBPeripheral?
  private var output: CBCharacteristic?
  private var input: CBCharacteristic?
  private var pending: [(Data, (Bool) -> Void)] = []
  private var enabled = false
  private(set) var online = false
  private(set) var tx = 0, rx = 0, bytes = 0
  private var bound: UUID?
  private var deadline: DispatchWorkItem?
  init(name: String) {
    self.name = name
    super.init()
  }
  func start() {
    enabled = true
    if manager == nil {
      manager = CBCentralManager(
        delegate: self, queue: .main, options: [CBCentralManagerOptionShowPowerAlertKey: false])
    } else {
      centralManagerDidUpdateState(manager)
    }
  }
  func stop() {
    enabled = false
    deadline?.cancel()
    if manager?.isScanning == true { manager.stopScan() }
    let old = peer
    peer = nil
    output = nil
    input = nil
    online = false
    if let old = old {
      old.delegate = nil
      manager.cancelPeripheralConnection(old)
    }
    let forgotten = pending
    pending.removeAll()
    for item in forgotten { item.1(false) }
  }
  private func fail(_ reason: String) {
    guard enabled else { return }
    stop()
    fault(reason)
  }
  private func timer(_ seconds: Double, _ reason: String) {
    deadline?.cancel()
    let job = DispatchWorkItem { [weak self] in self?.fail(reason) }
    deadline = job
    DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: job)
  }
  func centralManagerDidUpdateState(_ central: CBCentralManager) {
    guard enabled else { return }
    switch central.state {
    case .poweredOn:
      guard peer == nil && !central.isScanning else { return }
      diagnostic("正在查找运动屏")
      timer(30, "未发现指定屏幕")
      central.scanForPeripherals(withServices: nil, options: nil)
    case .unknown, .resetting: timer(15, "蓝牙初始化超时")
    case .unauthorized: fail("请在系统设置中允许蓝牙")
    default: fail("蓝牙暂不可用")
    }
  }
  func centralManager(
    _ m: CBCentralManager, didDiscover p: CBPeripheral, advertisementData info: [String: Any],
    rssi: NSNumber
  ) {
    guard enabled, peer == nil,
      (info[CBAdvertisementDataLocalNameKey] as? String ?? p.name) == name,
      bound == nil || bound == p.identifier
    else { return }
    peer = p
    m.stopScan()
    p.delegate = self
    timer(18, "蓝牙连接超时")
    diagnostic("已发现指定屏幕")
    m.connect(p)
  }
  func centralManager(_ m: CBCentralManager, didConnect p: CBPeripheral) {
    guard p === peer else { return }
    p.discoverServices([CBUUID(string: "FFF0")])
  }
  func centralManager(_ m: CBCentralManager, didFailToConnect p: CBPeripheral, error: Error?) {
    if p === peer { fail("连接失败") }
  }
  func centralManager(_ m: CBCentralManager, didDisconnectPeripheral p: CBPeripheral, error: Error?)
  {
    if p === peer { fail("运动屏断开") }
  }
  func peripheral(_ p: CBPeripheral, didDiscoverServices error: Error?) {
    guard p === peer else { return }
    guard error == nil, let s = p.services?.first(where: { $0.uuid == CBUUID(string: "FFF0") })
    else {
      fail("服务不匹配")
      return
    }
    p.discoverCharacteristics([CBUUID(string: "FFF1"), CBUUID(string: "FFF2")], for: s)
  }
  func peripheral(_ p: CBPeripheral, didDiscoverCharacteristicsFor s: CBService, error: Error?) {
    guard p === peer else { return }
    guard error == nil,
      let a = s.characteristics?.first(where: {
        $0.uuid == CBUUID(string: "FFF1") && $0.properties.contains(.notify)
      }),
      let b = s.characteristics?.first(where: {
        $0.uuid == CBUUID(string: "FFF2") && $0.properties.contains(.writeWithoutResponse)
      })
    else {
      fail("特征不匹配")
      return
    }
    input = a
    output = b
    p.setNotifyValue(true, for: a)
  }
  func peripheral(
    _ p: CBPeripheral, didUpdateNotificationStateFor c: CBCharacteristic, error: Error?
  ) {
    guard p === peer, c === input else { return }
    guard error == nil, c.isNotifying else {
      fail("无法接收屏幕通知")
      return
    }
    bound = p.identifier
    online = true
    deadline?.cancel()
    ready()
  }
  func peripheral(_ p: CBPeripheral, didUpdateValueFor c: CBCharacteristic, error: Error?) {
    guard p === peer, c === input, online, error == nil, let value = c.value else { return }
    rx += 1
    receive(value)
  }
  func send(_ data: Data, complete: @escaping (Bool) -> Void) {
    guard online, !data.isEmpty, data.count <= 512, pending.count < 64 else {
      complete(false)
      return
    }
    pending.append((data, complete))
    flush()
  }
  func peripheralIsReady(toSendWriteWithoutResponse p: CBPeripheral) { if p === peer { flush() } }
  private func flush() {
    guard online, let p = peer, let c = output else { return }
    let limit = min(20, p.maximumWriteValueLength(for: .withoutResponse))
    guard limit > 0 else {
      fail("蓝牙负载异常")
      return
    }
    while !pending.isEmpty && p.canSendWriteWithoutResponse {
      let part = pending[0].0.prefix(limit)
      pending[0].0.removeFirst(part.count)
      p.writeValue(Data(part), for: c, type: .withoutResponse)
      tx += 1
      bytes += part.count
      if pending[0].0.isEmpty { pending.removeFirst().1(true) }
    }
  }
}
