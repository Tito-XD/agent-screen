import WebKit

final class Engine: NSObject, WKScriptMessageHandlerWithReply, WKNavigationDelegate, WKUIDelegate {
  private(set) var radio: Radio
  private(set) var status = "正在启动"
  var changed: (String) -> Void = { _ in }
  var preview: (String) -> Void = { _ in }
  let root: URL
  let agents: [String: String]
  let snapshot = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(
    "Library/Application Support/Agent Screen/runtime/rust-collector.json")
  var view: WKWebView?
  var plan = Plan()
  var awake = false
  var opened = false
  var retryAt = 0.0, timeout = 0.0, delay = 5.0
  var tx0 = 0, rx0 = 0, bytes0 = 0, sequence = 0, sent = 0
  var started = 0.0, checkpoint = 0.0
  var tickTimer: Timer?
  var controls: () -> Void = {}
  var livePicture: String?
  private(set) var editing = false
  var closeEditor: () -> Void = {}
  var canEdit: Bool { awake && opened && !editing && !clipEnabled && plan.inflight == nil }
  func editLights() -> WKWebView? {
    guard canEdit, let web = view, radio.online else { return nil }
    editing = true
    tx0 = radio.tx
    rx0 = radio.rx
    bytes0 = radio.bytes
    timeout = time + 300
    report("尾灯设置中 · 暂停画面同步")
    return web
  }
  func finishEditing() {
    guard editing else { return }
    report("结束尾灯设置 · \(radio.bytes-bytes0) B · \(radio.tx-tx0) 包 · \(radio.rx-rx0) 次通知")
    reset("恢复自动同步")
    retryAt = 0
    delay = 5
  }
  func webView(
    _ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
    initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void
  ) {
    // The dedicated editor only offers the bundled 32x16 picture.
    guard editing, webView === view, frame.isMainFrame,
      frame.securityOrigin.protocol == "https", frame.securityOrigin.host == "easyled.tongxingxian.com"
    else { completionHandler(nil); return }
    completionHandler([root.appendingPathComponent("Frames/Tito.bmp")])
  }
  var clip: Showcase?
  var clipEnabled: Bool { clip != nil }
  var canPreview: Bool { awake && opened && !editing && livePicture == "idle.gif" && plan.inflight == nil }
  func toggleClip() {
    guard canPreview else { return }
    clip = clipEnabled ? nil : Showcase()
    report(clipEnabled ? "正在准备点阵试播" : "恢复自动同步")
    checkpoint = 0
    tick()
  }
  var time: Double { Date().timeIntervalSince1970 }
  var lastReceipt = "等待首次同步"
  init(_ name: String, resources: URL) throws {
    radio = Radio(name: name)
    root = resources
    agents = try JSONDecoder().decode(
      [String: String].self,
      from: Data(contentsOf: resources.appendingPathComponent("Frames/agents.json")))
    super.init()
    radio.diagnostic = { [weak self] msg in self?.report(msg) }
    radio.ready = { [weak self] in self?.load() }
    radio.fault = { [weak self] msg in self?.reset(msg) }
    radio.receive = { [weak self] data in
      self?.view?.evaluateJavaScript("window.panelReceive?.('\(data.base64EncodedString())')")
    }
  }
  func report(_ message: String) {
    status = message
    changed(message)
    print(Int(time), message)
  }
  func start() {
    guard !awake else { return }
    checkpoint = 0
    awake = true
    retryAt = 0
    delay = 5
    let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in self?.tick() }
    tickTimer = timer
    RunLoop.main.add(timer, forMode: .common)
    tick()
  }
  func halt() {
    awake = false
    tickTimer?.invalidate()
    tickTimer = nil
    reset("已暂停，蓝牙已释放")
  }
  func reset(_ reason: String) {
    opened = false
    if editing { editing = false; closeEditor() }
    clip = nil
    checkpoint = 0
    timeout = 0
    let old = view
    view = nil
    old?.configuration.userContentController.removeScriptMessageHandler(forName: "panel")
    old?.navigationDelegate = nil
    old?.stopLoading()
    radio.stop()
    if plan.inflight != nil { plan.finish(false, at: time) }
    plan.invalidate()
    if awake {
      retryAt = time + delay
      delay = min(120, delay * 2)
    }
    report(reason + (awake ? " · 稍后重连" : ""))
  }
  func load() {
    report("蓝牙已连接 · 正在连接电牌机")
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    // The upload bridge has no visible window. Keep its receipt handlers running.
    if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
    let bridge = config.userContentController
    guard let js = try? String(contentsOf: root.appendingPathComponent("panel.js"), encoding: .utf8)
    else {
      reset("缺少连接模块")
      return
    }
    bridge.addScriptMessageHandler(self, contentWorld: .page, name: "panel")
    bridge.addUserScript(
      WKUserScript(
        source: js.replacingOccurrences(of: "__SCREEN__", with: radio.name),
        injectionTime: .atDocumentStart, forMainFrameOnly: true))
    let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 920, height: 700), configuration: config)
    view = web
    web.navigationDelegate = self
    web.uiDelegate = self
    timeout = time + 55
    web.load(URLRequest(url: URL(string: "https://easyled.tongxingxian.com/")!))
  }
  func webView(
    _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    let url = action.request.url
    let allowed =
      url?.scheme == "https" && url?.host == "easyled.tongxingxian.com" && url?.port == nil
      && action.targetFrame?.isMainFrame == true
    decisionHandler(allowed ? .allow : .cancel)
  }
  func webView(
    _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    if webView === view { reset("电牌机加载失败 \((error as NSError).code)") }
  }
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    if webView === view { reset("电牌机连接已结束") }
  }
  func userContentController(
    _ controller: WKUserContentController, didReceive message: WKScriptMessage,
    replyHandler reply: @escaping (Any?, String?) -> Void
  ) {
    let origin = message.frameInfo.securityOrigin
    guard awake, message.webView === view, message.frameInfo.isMainFrame,
      origin.protocol == "https", origin.host == "easyled.tongxingxian.com",
      let obj = message.body as? [String: Any], let op = obj["op"] as? String
    else {
      reply(nil, "denied")
      return
    }
    let value = obj["value"] as? String ?? ""
    switch op {
    case "tx":
      guard !opened || plan.inflight != nil || editing, value.count <= 684,
        let bytes = Data(base64Encoded: value)
      else {
        reply(nil, "outside transfer")
        return
      }
      radio.send(bytes) { ok in reply(ok, ok ? nil : "write failed") }
    case "ready":
      guard !opened, radio.online else {
        reply(nil, "unexpected ready")
        return
      }
      opened = true
      timeout = 0
      reply(true, nil)
      report("已确认设备 · 32×16")
    case "sent":
      guard let image = plan.inflight, obj["value"] as? Int == sequence, radio.tx > tx0,
        radio.online
      else {
        reply(nil, "invalid receipt")
        return
      }
      reply(true, nil)
      timeout = 0
      delay = 5
      sent += 1
      plan.finish(true, at: time)
      lastReceipt =
        "已发送 \(radio.bytes-bytes0) B · \(radio.tx-tx0) 包 · \(radio.rx-rx0) 次通知 · \(Int(time-started)) 秒"
      if clip?.image == image {
        clip?.received(image, at: time)
        report((clip?.title ?? "点阵试播") + " · " + lastReceipt)
      } else {
        report("已同步 · " + lastReceipt)
      }
      preview(image)
    case "fail":
      reply(true, nil)
      let reason =
        [
          "connect": "设备握手失败", "image-page": "无法打开图片发送", "prepare": "画面未就绪", "validate": "画面校验失败",
          "receipt": "未获得发送回执",
        ][value] ?? "传输异常"
      reset(reason)
    default: reply(nil, "unknown operation")
    }
  }
  func tick() {
    guard awake else { return }
    let t = time
    if editing {
      if t > timeout { finishEditing() }
      return
    }
    if t >= checkpoint {
      checkpoint = t + 2
      let snapshotData = try? Data(contentsOf: snapshot)
      let current = snapshotData.flatMap { try? JSONDecoder().decode(Snapshot.self, from: $0) }?
        .picture(at: t, agents: agents)
      livePicture = current
      let demo = clip?.next(live: current, at: t)
      if clipEnabled && demo == nil {
        clip = nil
        report("恢复自动同步")
      }
      plan.observe(demo ?? current, at: t)
      controls()
    }
    if t >= retryAt {
      retryAt = .infinity
      radio.start()
      return
    }
    if timeout > 0 && t > timeout {
      reset("等待回执超时")
      return
    }
    guard opened, radio.online, let web = view, let image = plan.begin(at: t) else { return }
    guard let data = try? Data(contentsOf: root.appendingPathComponent("Frames/" + image)) else {
      reset("画面资源缺失")
      return
    }
    sequence += 1
    tx0 = radio.tx
    rx0 = radio.rx
    bytes0 = radio.bytes
    started = t
    timeout = t + 115
    let ext = image.hasSuffix("gif") ? "gif" : "bmp"
    report("正在发送 · \(data.count) B")
    web.evaluateJavaScript(
      "void window.panelDisplay('\(data.base64EncodedString())','\(ext)',\(sequence))"
    ) { [weak self, weak web] _, err in
      if let self = self, web === self.view, err != nil { self.reset("图片接口不可用") }
    }
  }
}
