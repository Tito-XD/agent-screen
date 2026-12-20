import Foundation

@main struct Verify {
  static func main() throws {
    let mapping = [
      "codex": "codex", "openaicodex": "codex", "cursor": "cursor", "copilot": "copilot",
    ]
    let ok: [String: Any] = [
      "now": 100, "mode": "work", "source_fresh": true,
      "presence": ["available": true, "locked": false, "away": false],
      "pages": [["state": "working", "source": "codex", "title": "unrelated"]],
    ]
    func sample(_ fields: [String: Any] = [:]) throws -> String? {
      let cache: [String: Any] = ["version": 1, "view": ok.merging(fields) { _, b in b }]
      return try JSONDecoder().decode(
        Snapshot.self, from: JSONSerialization.data(withJSONObject: cache)
      ).picture(at: 100, agents: mapping)
    }
    let work = try sample()
    precondition(work == "working-codex.gif")
    for (patch, expected) in [
      (["mode": "idle"] as [String: Any], "idle.gif" as String?), (["paused": true], "dark.bmp"),
      (["mode": "away"], "dark.bmp"), (["mode": "quiet"], "dark.bmp"), (["now": 70], nil),
      (["source_fresh": false], nil), (["display_hold": true], nil),
      (["pages": [["state": "working"], ["state": "approval"]]], "approval-default.gif"),
      (["pages": [["state": "working", "source": "OpenAI Codex"]]], "working-codex.gif"),
      (["pages": [["state": "working", "source": "Cursor"]]], "working-cursor.gif"),
      (["pages": [["state": "working", "source": "Copilot"]]], "working-copilot.gif"),
      (["pages": [["state": "question", "source": "Codex"]]], "question-codex.gif"),
      (["pages": [["state": "waiting", "source": "Codex"]]], "waiting-codex.gif"),
      (["pages": [["state": "error"]]], "error-default.bmp"),
      (["pages": [["state": "done"]]], "done-default.bmp"),
    ] {
      let result = try sample(patch)
      precondition(result == expected)
    }
    var demo = Showcase()
    precondition(demo.next(live: "dark.bmp", at: 0) == nil)
    precondition(demo.next(live: work, at: 1) == nil)
    precondition(demo.next(live: nil, at: 2) == nil)
    for (i, file) in Showcase.scenes.enumerated() {
      let start = Double(i * 30)
      precondition(demo.next(live: "idle.gif", at: start) == file)
      demo.received("idle.gif", at: start+1)
      precondition(demo.next(live: "idle.gif", at: start+24) == file)
      demo.received(file, at: start+24)
      precondition(demo.next(live: "idle.gif", at: start+29) == file)
    }
    precondition(demo.next(live: "idle.gif", at: 120) == nil)
    var p = Plan()
    p.observe(work, at: 0)
    precondition(p.begin(at: 1) == nil && p.begin(at: 2) == work)
    p.observe("idle.gif", at: 3)
    precondition(p.begin(at: 12) == nil)
    p.observe(work, at: 13)
    p.finish(true, at: 16)
    precondition(p.begin(at: 100) == nil)
    p.observe("idle.gif", at: 101)
    precondition(p.begin(at: 106) == nil && p.begin(at: 109) == "idle.gif")
    p.finish(false, at: 110)
    precondition(p.begin(at: 120) == nil && p.begin(at: 125) == "idle.gif")
    p.finish(true, at: 127)
    p.invalidate()
    precondition(p.begin(at: 134) == "idle.gif")
    p.finish(true, at: 137)
    p.observe(nil, at: 138)
    precondition(p.begin(at: 141) == nil)
    p.observe(nil, at: 160)
    precondition(p.begin(at: 161) == "dark.bmp")
    print("PASS · selection, freshness, deduplication, coalescing, retry, reconnect, privacy")
  }
}
