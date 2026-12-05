//! ACK-gated text timing; shaping and grapheme segmentation belong to the renderer.
use crate::common::Panel;
use serde_json::{json, Value};
use std::collections::VecDeque;

const GRAPHEME_MS: u64 = 65;
const BLINK_MS: u64 = 280;
const COMPLETED_LIMIT: usize = 128;

#[derive(Default)]
pub struct TextReveal {
    active: Option<Active>,
    completed: VecDeque<String>,
}

struct Active {
    key: String,
    started: Option<f64>,
    rendered_complete: bool,
}

impl TextReveal {
    /// Select one text region. A new region stays blank until its cursor frame
    /// is acknowledged; unrelated redraws never restart the same region.
    pub fn apply(
        &mut self,
        view: &mut Value,
        target: Option<(usize, String, usize)>,
        now: f64,
        enabled: bool,
    ) {
        let Some(pages) = view["pages"].as_array_mut() else {
            self.active = None;
            return;
        };
        for page in pages.iter_mut() {
            if let Some(fields) = page.as_object_mut() {
                fields.remove("_text_reveal");
            }
        }
        let Some((index, key, count)) = target.filter(|_| enabled) else {
            self.active = None;
            return;
        };
        let Some(page) = pages.get_mut(index).filter(|p| p.is_object()) else {
            self.active = None;
            return;
        };
        if self.active.as_ref().is_none_or(|active| active.key != key) {
            self.active = Some(Active {
                key: key.clone(),
                started: None,
                rendered_complete: false,
            });
        }
        let active = self.active.as_mut().unwrap();
        let count = count as u64;
        let (visible, cursor, complete) = if self.completed.contains(&key) {
            (count, false, true)
        } else if let Some(started) = active.started {
            // An epsilon only absorbs floating point subtraction at exact
            // millisecond boundaries; it is far below one display tick.
            let elapsed = if now.is_finite() {
                (((now - started).max(0.) * 1000.) + 0.000_001).floor() as u64
            } else {
                0
            };
            let visible = (elapsed / GRAPHEME_MS).min(count);
            let end = count.saturating_mul(GRAPHEME_MS);
            if elapsed < end {
                (visible, true, false)
            } else {
                let blink = (elapsed - end) / BLINK_MS;
                (visible, blink < 4 && blink % 2 == 0, blink >= 4)
            }
        } else {
            (0, true, false)
        };
        active.rendered_complete = complete;
        page["_text_reveal"] =
            json!({"key":key,"visible":visible,"cursor":cursor,"complete":complete});
    }

    /// Only the actual displayed panel can start typing or complete a region.
    pub fn displayed(&mut self, panel: &Panel, now: f64) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if panel.meta["text_key"].as_str() != Some(active.key.as_str())
            || panel.meta["text_complete"].as_bool() != Some(active.rendered_complete)
        {
            return;
        }
        if active.rendered_complete {
            if let Some(index) = self.completed.iter().position(|key| *key == active.key) {
                self.completed.remove(index);
            }
            self.completed.push_back(active.key.clone());
            while self.completed.len() > COMPLETED_LIMIT {
                self.completed.pop_front();
            }
        } else if active.started.is_none() && now.is_finite() {
            active.started = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    fn panel(key: &str, complete: bool) -> Panel {
        Panel {
            name: "fixture".into(),
            image: RgbImage::new(1, 1),
            meta: json!({"text_key":key,"text_complete":complete}),
        }
    }
    fn apply(
        reveal: &mut TextReveal,
        view: &mut Value,
        key: &str,
        count: usize,
        now: f64,
    ) -> Value {
        reveal.apply(view, Some((0, key.into(), count)), now, true);
        view["pages"][0]["_text_reveal"].clone()
    }
    fn view() -> Value {
        json!({"pages":[{},{}]})
    }

    #[test]
    fn no_ack_keeps_the_cursor_blank_and_wrong_panel_cannot_start_it() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        let initial = apply(&mut reveal, &mut view, "first", 8, 1.);
        assert_eq!(
            initial,
            json!({"key":"first","visible":0,"cursor":true,"complete":false})
        );
        assert_eq!(apply(&mut reveal, &mut view, "first", 8, 100.), initial);
        reveal.displayed(&panel("other", false), 100.);
        reveal.displayed(&panel("first", true), 100.);
        assert_eq!(apply(&mut reveal, &mut view, "first", 8, 200.), initial);
        assert!(reveal.completed.is_empty());
        reveal.displayed(&panel("first", false), 200.);
        assert_eq!(
            apply(&mut reveal, &mut view, "first", 8, 200.064)["visible"],
            0
        );
        assert_eq!(
            apply(&mut reveal, &mut view, "first", 8, 200.065)["visible"],
            1
        );
    }

    #[test]
    fn repeated_apply_and_ack_keep_time_and_use_the_supplied_unicode_count() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        let key = "👩🏽‍💻e\u{301}中";
        apply(&mut reveal, &mut view, key, 3, 0.);
        reveal.displayed(&panel(key, false), 10.);
        assert_eq!(apply(&mut reveal, &mut view, key, 3, 10.065)["visible"], 1);
        reveal.displayed(&panel(key, false), 10.065);
        assert_eq!(apply(&mut reveal, &mut view, key, 3, 10.130)["visible"], 2);
        assert_eq!(apply(&mut reveal, &mut view, key, 3, 10.195)["visible"], 3);
    }

    #[test]
    fn two_terminal_blinks_stop_and_completion_is_remembered_only_after_ack() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        apply(&mut reveal, &mut view, "a", 2, 0.);
        reveal.displayed(&panel("a", false), 0.);
        for (now, cursor, complete) in [
            (0.130, true, false),
            (0.409, true, false),
            (0.410, false, false),
            (0.690, true, false),
            (0.970, false, false),
            (1.250, false, true),
            (10., false, true),
        ] {
            let state = apply(&mut reveal, &mut view, "a", 2, now);
            assert_eq!(state["visible"], 2);
            assert_eq!(state["cursor"], cursor);
            assert_eq!(state["complete"], complete);
        }
        assert!(reveal.completed.is_empty());
        apply(&mut reveal, &mut view, "b", 1, 10.);
        reveal.displayed(&panel("a", true), 10.);
        assert_eq!(apply(&mut reveal, &mut view, "a", 2, 11.)["visible"], 0);
        reveal.displayed(&panel("a", false), 11.);
        apply(&mut reveal, &mut view, "a", 2, 13.);
        reveal.displayed(&panel("a", true), 13.);
        apply(&mut reveal, &mut view, "b", 1, 14.);
        assert_eq!(
            apply(&mut reveal, &mut view, "a", 2, 15.),
            json!({"key":"a","visible":2,"cursor":false,"complete":true})
        );
    }

    #[test]
    fn a_new_key_resets_and_only_the_selected_page_has_reveal_metadata() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        apply(&mut reveal, &mut view, "turn-1", 4, 0.);
        reveal.displayed(&panel("turn-1", false), 0.);
        assert_eq!(
            apply(&mut reveal, &mut view, "turn-1", 4, 0.13)["visible"],
            2
        );
        reveal.apply(
            &mut view,
            Some((1, "request-2:page-1".into(), 3)),
            0.2,
            true,
        );
        assert!(view["pages"][0].get("_text_reveal").is_none());
        assert_eq!(view["pages"][1]["_text_reveal"]["visible"], 0);
        reveal.displayed(&panel("turn-1", false), 0.2);
        reveal.apply(
            &mut view,
            Some((1, "request-2:page-1".into(), 3)),
            10.,
            true,
        );
        assert_eq!(view["pages"][1]["_text_reveal"]["visible"], 0);
    }

    #[test]
    fn disabling_or_removing_the_target_clears_fields_and_rejects_late_acks() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        apply(&mut reveal, &mut view, "a", 2, 0.);
        view["pages"][1]["_text_reveal"] = json!({"key":"stale"});
        reveal.apply(&mut view, Some((0, "a".into(), 2)), 1., false);
        assert!(view["pages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p.get("_text_reveal").is_none()));
        reveal.displayed(&panel("a", false), 1.);
        assert_eq!(apply(&mut reveal, &mut view, "a", 2, 2.)["visible"], 0);
        reveal.apply(&mut view, None, 3., true);
        assert!(view["pages"][0].get("_text_reveal").is_none());
        assert!(reveal.active.is_none());
        reveal.apply(&mut view, Some((9, "a".into(), 2)), 4., true);
        assert!(reveal.active.is_none());
    }

    #[test]
    fn completion_cache_is_bounded_and_recently_acknowledged_pages_are_retained() {
        let mut reveal = TextReveal::default();
        let mut view = view();
        for n in 0..COMPLETED_LIMIT {
            let key = n.to_string();
            apply(&mut reveal, &mut view, &key, 1, 0.);
            reveal.displayed(&panel(&key, false), 0.);
            apply(&mut reveal, &mut view, &key, 1, 2.);
            reveal.displayed(&panel(&key, true), 2.);
        }
        assert_eq!(apply(&mut reveal, &mut view, "0", 1, 3.)["complete"], true);
        reveal.displayed(&panel("0", true), 3.);
        apply(&mut reveal, &mut view, "new", 1, 3.);
        reveal.displayed(&panel("new", false), 3.);
        apply(&mut reveal, &mut view, "new", 1, 5.);
        reveal.displayed(&panel("new", true), 5.);
        assert_eq!(reveal.completed.len(), COMPLETED_LIMIT);
        assert_eq!(apply(&mut reveal, &mut view, "0", 1, 6.)["complete"], true);
        assert_eq!(apply(&mut reveal, &mut view, "1", 1, 6.)["visible"], 0);
    }
}
