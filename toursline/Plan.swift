import Foundation

// Decode only the fields used on the panel. Don't retain the collector's payload.
struct Snapshot: Decodable {
  struct Row: Decodable {
    let state: String?
    let source: String?
  }
  struct Presence: Decodable { let available, away, locked: Bool? }
  struct View: Decodable {
    let now: Double
    let source_fresh, paused, display_hold: Bool?
    let mode: String?
    let pages: [Row]?
    let presence: Presence?
  }
  let version: Int
  let view: View

  func picture(at now: Double, agents: [String: String]) -> String? {
    let v = view
    guard version == 1, (-2...15).contains(now - v.now),
      v.source_fresh == true, v.display_hold != true
    else { return nil }
    guard v.paused != true, v.presence?.available == true, v.presence?.locked == false,
      v.presence?.away == false, v.mode != "away", v.mode != "quiet"
    else { return "dark.bmp" }
    if v.mode == "idle" || v.mode == "recap" { return "idle.gif" }
    guard v.mode == "work", let pages = v.pages else { return nil }
    for state in ["approval", "question", "waiting", "error", "working", "done"] {
      if let page = pages.first(where: { $0.state == state }) {
        let source = (page.source ?? "").lowercased().filter {
          $0.isASCII && ($0.isLetter || $0.isNumber)
        }
        let agent = agents[source] ?? "default"
        let ext = state == "error" || state == "done" ? "bmp" : "gif"
        return "\(state)-\(agent).\(ext)"
      }
    }
    return nil
  }
}

// A preview runs only while the collector is idle. Advance from each receipt,
// so even a slow transfer leaves enough time to read the current scene.
struct Showcase {
  static let scenes = ["working-codex.gif", "approval-claude.gif", "question-kimi.gif", "done-grok.bmp"]
  private(set) var index = 0
  private var until = Double.infinity
  var image: String { Self.scenes[index] }
  var title: String { "点阵试播 · \(index+1) / \(Self.scenes.count)" }

  mutating func received(_ file: String, at t: Double) {
    if file == image { until = t + 6 }
  }

  mutating func next(live: String?, at t: Double) -> String? {
    guard live == "idle.gif" else { return nil }
    if t >= until {
      guard index+1 < Self.scenes.count else { return nil }
      index += 1
      until = .infinity
    }
    return image
  }
}

struct Plan {
  private(set) var candidate: String?
  private(set) var confirmed: String?
  private(set) var inflight: String?
  private var since = 0.0
  private var notBefore = 0.0
  private var missingSince: Double?
  mutating func observe(_ image: String?, at t: Double) {
    if image == nil {
      if missingSince == nil { missingSince = t }
      candidate = nil
      if confirmed != nil && t - (missingSince ?? t) >= 20 { candidate = "dark.bmp" }
      return
    }
    missingSince = nil
    if image != candidate {
      candidate = image
      since = t
    }
  }
  mutating func begin(at t: Double) -> String? {
    guard let image = candidate, inflight == nil, image != confirmed else { return nil }
    let dark = image == "dark.bmp"
    let wait = dark ? 0.0 : image == "idle.gif" ? 8.0 : 1.5
    guard t - since >= wait, dark || t >= notBefore else { return nil }
    inflight = image
    return image
  }
  mutating func finish(_ success: Bool, at t: Double) {
    guard let current = inflight else { return }
    confirmed = success ? current : nil
    inflight = nil
    notBefore = t + (success ? 6 : 15)
  }
  mutating func invalidate() {
    confirmed = nil
    inflight = nil
  }
}
