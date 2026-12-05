//! A presentation-only reminder for an unanswered request. No source mutation,
//! acknowledgement of the request itself, or persistent request-age inference.
use crate::common::{string, Panel};
use serde_json::{json, Value};

const FIRST_WAIT_SECONDS: f64 = 120.;
const REPEAT_SECONDS: f64 = 300.;
const VISIBLE_SECONDS: f64 = 2.5;

#[derive(Default)]
pub struct RequestNudge {
    current: Option<Request>,
}
struct Request {
    key: String,
    first_shown: Option<f64>,
    last_nudge: Option<f64>,
    page: Option<u64>,
    active: bool,
    nudge_shown: Option<f64>,
}
fn request_key(page: &Value) -> String {
    let id = string(&page["detail_id"]);
    json!([
        page["source"],
        page["session_id"],
        page["state"],
        page["detail_kind"],
        if id.is_empty() {
            super::detail_text(page)
        } else {
            id
        },
    ])
    .to_string()
}
impl RequestNudge {
    fn suspend(&mut self) {
        if let Some(request) = &mut self.current {
            // A resumed view needs another readable ACK, but a short source or
            // presence interruption must not shorten the 300-second cooldown.
            request.first_shown = None;
            request.page = None;
            request.active = false;
            request.nudge_shown = None;
        }
    }
    /// Add only private presentation metadata to the pinned request. A reminder
    /// joins its next natural brand-page slot, never interrupts an explanation.
    pub fn apply(&mut self, view: &mut Value, now: f64, enabled: bool) {
        let eligible = enabled
            && now.is_finite()
            && view["mode"] == "work"
            && view["holding_request"] == true
            && view["source_fresh"] == true
            && view["display_hold"] != true
            && view["work_theme"].as_str().unwrap_or("classic") == "classic";
        let Some(pages) = view["pages"].as_array_mut() else {
            self.suspend();
            return;
        };
        for page in pages.iter_mut() {
            if let Some(fields) = page.as_object_mut() {
                fields.remove("_request_nudge");
            }
        }
        if !eligible {
            self.suspend();
            return;
        }
        let Some(page) = pages
            .first_mut()
            .filter(|page| matches!(string(&page["state"]), "approval" | "question"))
        else {
            self.current = None;
            return;
        };
        let key = request_key(page);
        if self
            .current
            .as_ref()
            .is_none_or(|request| request.key != key)
        {
            self.current = Some(Request {
                key,
                first_shown: None,
                last_nudge: None,
                page: None,
                active: false,
                nudge_shown: None,
            });
        }
        let request = self.current.as_mut().unwrap();
        let page_number = page["detail_page"].as_u64().unwrap_or(0);
        let entered_brand = page_number == 0 && request.page != Some(0);
        let no_explanation = super::detail_text(page).is_empty();
        if page_number != 0
            || request
                .nudge_shown
                .is_some_and(|shown| now - shown >= VISIBLE_SECONDS)
        {
            request.active = false;
            request.nudge_shown = None;
        }
        let due = request
            .first_shown
            .is_some_and(|shown| now - shown >= FIRST_WAIT_SECONDS)
            && request
                .last_nudge
                .is_none_or(|shown| now - shown >= REPEAT_SECONDS);
        if !request.active && page_number == 0 && due && (entered_brand || no_explanation) {
            request.active = true;
            request.nudge_shown = None;
        }
        request.page = Some(page_number);
        page["_request_nudge"] = json!({"key":request.key,"active":request.active});
    }

    /// Only a successful, fully readable display ACK starts either wait. Late
    /// ACKs for another request/page or an unrendered reminder cannot consume it.
    pub fn displayed(&mut self, panel: &Panel, now: f64) {
        let Some(request) = self.current.as_mut().filter(|_| now.is_finite()) else {
            return;
        };
        if panel.meta["request_nudge_key"].as_str() != Some(request.key.as_str())
            || panel.meta["detail_page"].as_u64() != request.page
            || panel.meta["text_complete"] != true
            || panel.meta["request_nudge_active"].as_bool() != Some(request.active)
        {
            return;
        }
        request.first_shown.get_or_insert(now);
        if request.active && request.nudge_shown.is_none() {
            request.nudge_shown = Some(now);
            request.last_nudge = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(id: &str, page: u64, detail: &str) -> Value {
        json!({"mode":"work","holding_request":true,"source_fresh":true,"work_theme":"classic",
            "pages":[{"source":"codex","session_id":"task","state":"approval","detail_kind":"approval",
                "detail_id":id,"detail":detail,"detail_page":page,"started_at":1,"updated_at":1}]})
    }
    fn apply(nudge: &mut RequestNudge, id: &str, page: u64, detail: &str, now: f64) -> Value {
        let mut v = view(id, page, detail);
        nudge.apply(&mut v, now, true);
        v["pages"][0]["_request_nudge"].clone()
    }
    fn panel(flag: &Value, page: u64, complete: bool) -> Panel {
        Panel {
            name: "request".into(),
            image: image::RgbImage::new(1, 1),
            meta: json!({"request_nudge_key":flag["key"],"request_nudge_active":flag["active"],
                "detail_page":page,"text_complete":complete}),
        }
    }
    #[test]
    fn first_wait_starts_only_after_complete_matching_ack() {
        let mut n = RequestNudge::default();
        let flag = apply(&mut n, "one", 0, "Reason", 0.);
        n.displayed(&panel(&flag, 0, false), 1.);
        n.displayed(&panel(&flag, 1, true), 2.);
        let mut wrong = panel(&flag, 0, true);
        wrong.meta["request_nudge_key"] = json!("other");
        n.displayed(&wrong, 3.);
        assert_eq!(apply(&mut n, "one", 0, "Reason", 1000.)["active"], false);
        n.displayed(&panel(&flag, 0, true), 1000.);
        apply(&mut n, "one", 1, "Reason", 1001.);
        assert_eq!(apply(&mut n, "one", 0, "Reason", 1119.999)["active"], false);
        // The threshold passed inside a brand page: wait for the next natural slot.
        assert_eq!(apply(&mut n, "one", 0, "Reason", 1120.)["active"], false);
        assert_eq!(apply(&mut n, "one", 1, "Reason", 1121.)["active"], false);
        assert_eq!(apply(&mut n, "one", 0, "Reason", 1122.)["active"], true);
    }
    #[test]
    fn repeated_nudge_uses_display_ack_and_waits_at_least_five_minutes() {
        let mut n = RequestNudge::default();
        let first = apply(&mut n, "one", 0, "", 0.);
        n.displayed(&panel(&first, 0, true), 0.);
        let remind = apply(&mut n, "one", 0, "", 120.);
        assert_eq!(remind["active"], true);
        // A failed upload neither expires the visible reminder nor consumes cooldown.
        assert_eq!(apply(&mut n, "one", 0, "", 500.)["active"], true);
        n.displayed(&panel(&first, 0, true), 500.); // stale normal-page ACK
        assert!(n.current.as_ref().unwrap().last_nudge.is_none());
        n.displayed(&panel(&remind, 0, true), 500.);
        n.displayed(&panel(&remind, 0, true), 501.); // repeated ACK cannot extend cooldown
        assert_eq!(apply(&mut n, "one", 0, "", 502.499)["active"], true);
        assert_eq!(apply(&mut n, "one", 0, "", 502.5)["active"], false);
        assert_eq!(apply(&mut n, "one", 0, "", 799.999)["active"], false);
        assert_eq!(apply(&mut n, "one", 0, "", 800.)["active"], true);
    }
    #[test]
    fn details_are_not_interrupted_and_request_identity_controls_reset() {
        let mut n = RequestNudge::default();
        let first = apply(&mut n, "one", 0, "Reason", 0.);
        n.displayed(&panel(&first, 0, true), 0.);
        assert_eq!(
            apply(&mut n, "one", 1, "Edited reason", 500.)["active"],
            false
        );
        assert_eq!(
            apply(&mut n, "one", 0, "Edited reason", 501.)["active"],
            true
        );
        let next = apply(&mut n, "two", 0, "Next question", 502.);
        assert_eq!(next["active"], false);
        n.displayed(&panel(&first, 0, true), 503.);
        assert!(n.current.as_ref().unwrap().first_shown.is_none());
        assert_eq!(
            apply(&mut n, "two", 1, "Next question", 1000.)["active"],
            false
        );
        let absent_id = apply(&mut n, "", 0, "A", 1001.);
        n.displayed(&panel(&absent_id, 0, true), 1001.);
        assert_eq!(apply(&mut n, "", 0, "B", 1500.)["active"], false);
    }
    #[test]
    fn suspension_preserves_cooldown_for_the_same_unanswered_request() {
        for reason in 0..4 {
            let mut n = RequestNudge::default();
            let first = apply(&mut n, "one", 0, "", 0.);
            n.displayed(&panel(&first, 0, true), 0.);
            let remind = apply(&mut n, "one", 0, "", 120.);
            n.displayed(&panel(&remind, 0, true), 120.);
            let mut hidden = view("one", 0, "");
            match reason {
                0 => hidden["source_fresh"] = json!(false),
                1 => hidden["display_hold"] = json!(true),
                2 => hidden["mode"] = json!("away"),
                _ => hidden
                    .as_object_mut()
                    .unwrap()
                    .remove("pages")
                    .map(|_| ())
                    .unwrap(),
            }
            n.apply(&mut hidden, 130., true);
            // A late pre-suspension ACK cannot restart or consume a wait.
            n.displayed(&panel(&remind, 0, true), 130.);
            let resumed = apply(&mut n, "one", 0, "", 131.);
            n.displayed(&panel(&resumed, 0, true), 131.);
            assert_eq!(apply(&mut n, "one", 0, "", 251.)["active"], false);
            assert_eq!(apply(&mut n, "one", 0, "", 419.999)["active"], false);
            assert_eq!(apply(&mut n, "one", 0, "", 420.)["active"], true);
        }
    }
    #[test]
    fn only_current_fresh_held_request_can_remind() {
        for change in 0..8 {
            let mut n = RequestNudge::default();
            let first = apply(&mut n, "one", 0, "", 0.);
            n.displayed(&panel(&first, 0, true), 0.);
            let mut v = view("one", 0, "");
            match change {
                0 => v["mode"] = json!("away"),
                1 => v["mode"] = json!("recap"),
                2 => v["source_fresh"] = json!(false),
                3 => v["display_hold"] = json!(true),
                4 => v["holding_request"] = json!(false),
                5 => v["pages"][0]["state"] = json!("working"),
                6 => v["pages"][0]["state"] = json!("error"),
                _ => {}
            }
            n.apply(&mut v, 500., change != 7);
            assert!(v["pages"][0].get("_request_nudge").is_none());
            if change == 5 || change == 6 {
                assert!(n.current.is_none());
            } else {
                assert!(n.current.as_ref().unwrap().first_shown.is_none());
            }
            assert_eq!(apply(&mut n, "one", 0, "", 501.)["active"], false);
        }
    }
}
