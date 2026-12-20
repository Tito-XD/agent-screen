import AppKit
import WebKit
import Darwin

final class Panel: NSImageView {
  override func draw(_ dirtyRect: NSRect) {
    NSGraphicsContext.current?.imageInterpolation = .none
    super.draw(dirtyRect)
  }
}
final class Lite: NSObject, NSApplicationDelegate, NSWindowDelegate {
  let engine: Engine
  let window = NSWindow(
    contentRect: NSRect(x: 0, y: 0, width: 408, height: 418),
    styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
  let label = NSTextField(labelWithString: "正在启动")
  let detail = NSTextField(labelWithString: "等待首次同步")
  let picture = Panel()
  let play = NSButton(title: "点阵试播", target: nil, action: nil)
  let toggle = NSButton(title: "暂停并释放蓝牙", target: nil, action: nil)
  let lights = NSButton(title: "Tito · 尾灯设置", target: nil, action: nil)
  var editor: NSWindow?
  var statusItem: NSStatusItem!
  var pauseItem: NSMenuItem!
  var shouldResume = false
  init(_ engine: Engine) {
    self.engine = engine
    super.init()
  }
  func applicationDidFinishLaunching(_ note: Notification) {
    window.title = "Agent Screen Lite"
    window.isReleasedWhenClosed = false
    window.delegate = self
    let body = window.contentView!
    let name = NSTextField(
      labelWithString: "运动屏 Lite   ·   32 × 16   ·   " + engine.radio.name)
    name.font = .monospacedSystemFont(ofSize: 12, weight: .medium)
    name.textColor = .secondaryLabelColor
    name.frame = NSRect(x: 24, y: 377, width: 362, height: 19)
    body.addSubview(name)
    picture.frame = NSRect(x: 24, y: 184, width: 360, height: 180)
    picture.wantsLayer = true
    picture.layer?.backgroundColor = NSColor.black.cgColor
    picture.layer?.cornerRadius = 9
    picture.layer?.masksToBounds = true
    picture.imageScaling = .scaleAxesIndependently
    picture.animates = true
    picture.setAccessibilityLabel("最近一次发送成功的画面")
    body.addSubview(picture)
    label.frame = NSRect(x: 24, y: 142, width: 370, height: 24)
    label.font = .systemFont(ofSize: 16, weight: .semibold)
    body.addSubview(label)
    detail.frame = NSRect(x: 24, y: 119, width: 370, height: 21)
    detail.textColor = .secondaryLabelColor
    detail.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
    body.addSubview(detail)
    toggle.target = self
    toggle.action = #selector(pause)
    toggle.frame = NSRect(x: 16, y: 60, width: 150, height: 36)
    body.addSubview(toggle)
    play.frame = NSRect(x: 167, y: 60, width: 123, height: 36)
    play.target = self
    play.action = #selector(playClip)
    play.toolTip = "待机时依次试播四个任务画面，然后恢复睡觉的小狼。真实任务优先。"
    play.isEnabled = false
    body.addSubview(play)
    let stop = NSButton(title: "退出", target: self, action: #selector(quit))
    stop.frame = NSRect(x: 303, y: 60, width: 89, height: 36)
    body.addSubview(stop)
    lights.frame = NSRect(x: 16, y: 18, width: 376, height: 36)
    lights.target = self
    lights.action = #selector(editLights)
    lights.isEnabled = false
    body.addSubview(lights)
    engine.closeEditor = { [weak self] in
      self?.editor?.orderOut(nil)
      self?.editor = nil
    }
    statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    statusItem.button?.image = NSImage(
      systemSymbolName: "rectangle.grid.3x2", accessibilityDescription: "Agent Screen Lite")
    let menu = NSMenu()
    for (title, action) in [
      ("Agent Screen Lite", #selector(show)), ("暂停并释放蓝牙", #selector(pause)),
      ("退出", #selector(quit)),
    ] {
      let item = menu.addItem(withTitle: title, action: action, keyEquivalent: "")
      item.target = self
      if action == #selector(pause) { pauseItem = item }
    }
    statusItem.menu = menu
    engine.changed = { [weak self] text in
      guard let self = self else { return }
      let summary =
        text.hasPrefix("已同步") ? "已同步" : (text.hasPrefix("点阵试播 ·") ? self.engine.clip?.title ?? text : text)
      self.label.stringValue = summary
      self.lights.isEnabled = self.engine.canEdit
      self.play.isEnabled = self.engine.canPreview
      self.play.title = self.engine.clipEnabled ? "结束试播" : "点阵试播"
      self.detail.stringValue = self.engine.lastReceipt
      self.statusItem.button?.toolTip = "Agent Screen Lite · " + summary
    }
    engine.preview = { [weak self] image in
      guard let self = self else { return }
      self.picture.image = NSImage(
        contentsOf: self.engine.root.appendingPathComponent("Frames/" + image))
    }
    engine.controls = { [weak self] in
      guard let self = self else { return }
      self.lights.isEnabled = self.engine.canEdit
      self.play.isEnabled = self.engine.canPreview
      self.play.title = self.engine.clipEnabled ? "结束试播" : "点阵试播"
    }
    let events = NSWorkspace.shared.notificationCenter
    events.addObserver(
      self, selector: #selector(sleepMac), name: NSWorkspace.willSleepNotification, object: nil)
    events.addObserver(
      self, selector: #selector(wakeMac), name: NSWorkspace.didWakeNotification, object: nil)
    window.center()
    window.orderFrontRegardless()
    engine.start()
  }
  @objc func sleepMac() {
    shouldResume = engine.awake
    if shouldResume { engine.halt() }
  }
  @objc func wakeMac() {
    if shouldResume { engine.start() }
    shouldResume = false
  }
  @objc func show() {
    NSApp.activate(ignoringOtherApps: true)
    window.makeKeyAndOrderFront(nil)
  }
  @objc func editLights() {
    guard let web = engine.editLights() else { return }
    let screen = window.screen?.visibleFrame ?? NSRect(x:0, y:0, width:1000, height:800)
    let w = min(930, screen.width - 24), h = min(760, screen.height - 56)
    let sheet = NSWindow(contentRect: NSRect(x:0, y:0, width:w, height:h),
      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    editor = sheet
    sheet.isReleasedWhenClosed = false
    sheet.delegate = self
    sheet.title = "Tito · 桌面专用 · 骑行前请恢复出厂刹车"
    let body = sheet.contentView!
    let hint = NSTextField(labelWithString: "返回首页 → 车辆尾灯 → 刹车 → 图片。选图自动填入 Tito.bmp，更新后关闭此窗口。")
    hint.frame = NSRect(x:14, y:h-31, width:w-24, height:22)
    hint.autoresizingMask = [.width,.minYMargin]
    body.addSubview(hint)
    web.frame = NSRect(x:0, y:0, width:w, height:h-42)
    web.autoresizingMask = [.width,.height]
    body.addSubview(web)
    sheet.center()
    sheet.makeKeyAndOrderFront(nil)
  }
  func windowWillClose(_ notification: Notification) {
    if let editor, notification.object as? NSWindow === editor { engine.finishEditing() }
  }
  @objc func playClip() { engine.toggleClip() }
  @objc func pause() {
    if engine.awake { engine.halt() } else { engine.start() }
    toggle.title = engine.awake ? "暂停并释放蓝牙" : "恢复同步"
    pauseItem.title = toggle.title
  }
  @objc func quit() { NSApp.terminate(nil) }
  func applicationWillTerminate(_ notification: Notification) { engine.halt() }
  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool
  {
    show()
    return true
  }
}
let app = NSApplication.shared
guard let name = Bundle.main.object(forInfoDictionaryKey: "TargetDisplay") as? String,
  name.range(of: "^TL[0-9]{10}$", options: .regularExpression) != nil,
  let root = Bundle.main.resourceURL
else { exit(64) }
let state = Bundle.main.bundleURL.deletingLastPathComponent()
let fd = open(state.appendingPathComponent("lite.lock").path, O_CREAT | O_RDWR, 0o600)
guard fd >= 0, flock(fd, LOCK_EX | LOCK_NB) == 0 else { exit(75) }
if freopen(state.appendingPathComponent("lite.log").path, "w", stdout) != nil {
  setbuf(stdout, nil)
}
let delegate = Lite(try Engine(name, resources: root))
app.delegate = delegate
app.run()
