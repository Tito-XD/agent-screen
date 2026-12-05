use super::*;

struct Layout {
    page: Value,
    index: usize,
    count: usize,
    state: String,
    words: Vec<String>,
    title_page: usize,
    title_count: usize,
    titles: Vec<String>,
    detail_page: usize,
    detail_count: usize,
    details: Vec<String>,
    detail_key: String,
}

fn focus(view: &Value, elapsed: f64) -> usize {
    let count = pages(view).len();
    if count == 0 || view["holding_request"] == true {
        0
    } else {
        (elapsed.max(0.) / 30.) as usize % count
    }
}
fn reason_chunks(a: &Assets, text: &str, columns: usize) -> Vec<Vec<String>> {
    if text.trim().is_empty() {
        return vec![];
    }
    let mut lines = vec![];
    let mut line = String::new();
    for unit in graphemes(text) {
        if unit == "\r" {
            continue;
        }
        if unit == "\n" {
            lines.push(std::mem::take(&mut line));
            continue;
        }
        if !line.is_empty() && a.bounds(&format!("{line}{unit}"), 16, false).advance > 112. {
            if "，。！？、；：）】》”’".contains(unit.as_str()) {
                let mut units = graphemes(&line);
                let last = units.pop().unwrap();
                lines.push(units.concat());
                line = last;
            } else {
                lines.push(std::mem::take(&mut line));
            }
        }
        line.push_str(&unit);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
        .chunks(columns.max(1) * 3)
        .map(|x| x.to_vec())
        .collect()
}
fn layout(a: &Assets, view: &Value, settings: &Value, elapsed: f64) -> Layout {
    let choices = if mode(view) == "offline" {
        vec![]
    } else {
        pages(view)
    };
    let index = focus(view, elapsed);
    let page = choices
        .get(index)
        .map(|p| (*p).clone())
        .unwrap_or(json!({}));
    let state = match mode(view) {
        "idle" | "quiet" => "idle",
        "offline" => "offline",
        _ => page["state"].as_str().unwrap_or("unknown"),
    }
    .to_owned();
    let words = words(&state)
        .iter()
        .flat_map(|w| w.split_whitespace())
        .take(5)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let titles = ribbon_titles(a, title(&page), words.len());
    let cycle = 30.
        * if view["holding_request"] == true {
            1
        } else {
            choices.len().max(1)
        } as f64;
    let title_page = (elapsed.max(0.) / cycle) as usize % titles.len();
    let reasons = reason_chunks(a, detail_text(&page), words.len());
    let detail_page = page["gate_detail_page"].as_u64().unwrap_or(0) as usize;
    let detail_page = if reasons.is_empty() {
        0
    } else {
        detail_page.min(reasons.len())
    };
    let title_page = if detail_page > 0 { 0 } else { title_page };
    Layout {
        detail_key: json!([detail_key(&page), page["started_at"]]).to_string(),
        page,
        index,
        count: choices.len(),
        state,
        words,
        title_page,
        title_count: titles.len(),
        titles: if enabled(settings, "show_title") {
            titles[title_page].clone()
        } else {
            vec![]
        },
        detail_page,
        detail_count: reasons.len(),
        details: if detail_page > 0 {
            reasons[detail_page - 1].clone()
        } else {
            vec![]
        },
    }
}
fn transition_key(l: &Layout, settings: &Value) -> Value {
    json!([
        "gate-ribbon-v3",
        l.page["source"],
        l.page["session_id"],
        l.state,
        l.words,
        l.titles,
        l.detail_key,
        l.detail_page,
        foreground(string(&l.page["source"]), settings)
    ])
}
pub(super) fn semantic_key(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
) -> Result<Value> {
    let l = layout(&*assets(root)?, view, settings, elapsed);
    Ok(json!({"transition":transition_key(&l,settings),"word_count":l.words.len()}))
}

// Reveal text in reading order across the occupied LCDs, then the next row.
fn visible_lines(lines: &[String], reveal: &Value) -> (Vec<String>, Option<(usize, usize)>) {
    let total = lines.iter().map(|s| graphemes(s).len()).sum::<usize>();
    let visible = reveal["visible"]
        .as_u64()
        .map(|n| n as usize)
        .unwrap_or(total)
        .min(total);
    let mut left = visible;
    let mut shown = Vec::with_capacity(lines.len());
    let mut cursor = None;
    for (i, line) in lines.iter().enumerate() {
        let units = graphemes(line);
        let n = left.min(units.len());
        shown.push(units[..n].concat());
        left -= n;
        if cursor.is_none() && (n < units.len() || i + 1 == lines.len()) {
            cursor = Some((i, n));
        }
    }
    if reveal["cursor"] != true {
        cursor = None;
    }
    (shown, cursor)
}
fn components(l: &Layout) -> (Vec<String>, Vec<String>, Option<(usize, usize)>) {
    let reveal = &l.page["_gate_text_reveal"];
    if l.detail_page > 0 {
        let (lines, cursor) = visible_lines(&l.details, reveal);
        (l.titles.clone(), lines, cursor)
    } else {
        let (lines, cursor) = visible_lines(&l.titles, reveal);
        (lines, vec![], cursor)
    }
}
fn panel_semantic(l: &Layout, settings: &Value, i: usize) -> Value {
    let count = l.words.len();
    json!([
        "gate-panel-v3",
        l.page["source"],
        l.page["session_id"],
        l.page["started_at"],
        l.detail_key,
        l.state,
        l.words[i],
        l.detail_page,
        l.titles
            .iter()
            .enumerate()
            .filter(|(n, _)| n % count == i)
            .map(|(_, s)| s)
            .collect::<Vec<_>>(),
        l.details
            .iter()
            .enumerate()
            .filter(|(n, _)| n % count == i)
            .map(|(_, s)| s)
            .collect::<Vec<_>>(),
        if i == 1 {
            progress_label(&l.page)
        } else {
            None
        },
        foreground(string(&l.page["source"]), settings)
    ])
}
pub fn gate_panel_keys(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
) -> Result<Vec<Value>> {
    let l = layout(&*assets(root)?, view, settings, elapsed);
    let (titles, details, cursor) = components(&l);
    let count = l.words.len();
    Ok((0..count)
        .map(|i| {
            json!({
                "semantic":panel_semantic(&l,settings,i),
                "timer":if i == 0 {
                    session_label(&l.page, number(&view["now"], 0.))
                } else {
                    String::new()
                },
                "reveal":[l.page["_gate_text_reveal"]["key"],l.page["_gate_text_reveal"]["complete"],titles
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| n % count == i)
                    .map(|(_, s)| s)
                    .collect::<Vec<_>>(),
                details
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| n % count == i)
                    .map(|(_, s)| s)
                    .collect::<Vec<_>>(),
                cursor.filter(|(n, _)| n % count == i)]
            })
        })
        .collect())
}

pub(super) fn render_words(
    a: &Assets,
    mut panels: Vec<Panel>,
    view: &Value,
    settings: &Value,
    elapsed: f64,
) -> Vec<Panel> {
    let l = layout(a, view, settings, elapsed);
    let source = string(&l.page["source"]);
    let fg = foreground(source, settings);
    let count = l.words.len();
    let title_rows = l.titles.len().div_ceil(count).clamp(1, 2);
    let title_baseline = 120. - 17. * (title_rows - 1) as f64;
    let words = l.words.iter().map(String::as_str).collect::<Vec<_>>();
    let (size, baseline) = word_geometry(a, &words);
    let (titles, details, cursor) = components(&l);
    for (i, word) in l.words.iter().enumerate() {
        let mut c = Canvas::new(128, a);
        if i == 0 && !source.is_empty() {
            c.icon(source, 18, 8, 5);
            c.fit(
                &session_label(&l.page, number(&view["now"], 0.)),
                31.,
                7.,
                12,
                WHITE,
                false,
                89.,
            );
        }
        if i == count.min(2) - 1 {
            if let Some(progress) = progress_label(&l.page) {
                if count > 1 {
                    c.fit(&progress, 8., 7., 12, fg, false, 112.);
                }
            }
        }
        if l.detail_page == 0 {
            let b = a.bounds(word, size, true);
            c.baseline(
                word,
                8. - b.left as f64,
                baseline,
                size,
                if i == 0 { WHITE } else { fg },
                true,
            );
        } else {
            for row in 0..3 {
                let index = i + row * count;
                if let Some(line) = details.get(index) {
                    c.text(line, 8., 32. + 20. * row as f64, 16, WHITE, false);
                }
            }
        }
        let lines = (0..2)
            .map(|row| titles.get(i + row * count).cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        for (row, line) in lines.iter().enumerate() {
            let mut text_size = 14;
            while text_size > 1 && a.bounds(line, text_size, false).width() > 112. {
                text_size -= 1;
            }
            let b = a.bounds(line, text_size, false);
            c.baseline(
                line,
                8. - b.left.min(0.) as f64,
                title_baseline + 17. * row as f64,
                text_size,
                rgb("#D8D8D2"),
                false,
            );
        }
        if let Some((index, _)) = cursor.filter(|(n, _)| n % count == i) {
            let row = index / count;
            let (text, y, height) = if l.detail_page > 0 {
                (&details[index], 32. + 20. * row as f64, 16)
            } else {
                (&titles[index], title_baseline + 17. * row as f64 - 12., 14)
            };
            let x = (8. + a.bounds(text, height, false).advance as f64).min(118.);
            c.rect(x, y + 1., x + 1., y + height as f64 - 1., fg);
        }
        panels[i] = panel(
            format!("ribbon:{}:{i}", canonical(source)),
            c,
            json!({
                "source":source,"state":l.state,"session_id":l.page["session_id"],"title":title(&l.page),
                "task_index":l.index,"task_count":l.count,"title_page":l.title_page,"title_page_count":l.title_count,
                "word_count":count,"word":word,"word_size":size,"title_lines":lines,
                "detail":detail_text(&l.page),"detail_kind":l.page["detail_kind"],"progress":l.page["progress"],
                "gate_detail_key":l.detail_key,"gate_detail_page":l.detail_page,"gate_transition_key":transition_key(&l,settings).to_string(),
            "gate_reading_key":if l.detail_page==0 {json!([l.page["title"],l.titles]).to_string()} else {json!([l.detail_key,l.detail_page]).to_string()},
            "text_key":l.page["_gate_text_reveal"]["key"],"text_complete":l.page["_gate_text_reveal"]["complete"]!=false,
            "gate_text_complete":l.page["_gate_text_reveal"]["complete"]!=false,"gate_semantic_key":panel_semantic(&l,settings,i)
            }),
        );
    }
    panels
}

#[derive(Default)]
pub struct GatePresentation {
    key: String,
    page: usize,
    count: usize,
    shown: Option<f64>,
    reading_region: String,
    reveal: reveal::TextReveal,
}
impl GatePresentation {
    pub fn apply(
        &mut self,
        root: &Path,
        view: &mut Value,
        settings: &Value,
        now: f64,
        enabled: bool,
    ) -> Result<()> {
        if let Some(pages) = view["pages"].as_array_mut() {
            for p in pages {
                if let Some(fields) = p.as_object_mut() {
                    fields.remove("_gate_text_reveal");
                    fields.remove("gate_detail_page");
                }
            }
        }
        let active = view["_gate_clock"] != true
            && view["work_layout"].as_str().unwrap_or("ribbon") == "ribbon"
            && mode(view) == "work";
        if !active {
            self.key.clear();
            self.shown = None;
            self.reveal
                .apply(&mut json!({"pages":[{}]}), None, now, false);
            return Ok(());
        }
        let a = assets(root)?;
        let l = layout(&a, view, settings, now);
        if self.key != l.detail_key || self.count != l.detail_count {
            self.key = l.detail_key.clone();
            self.page = 0;
            self.count = l.detail_count;
            self.shown = None;
        }
        let reading_region = if self.page == 0 {
            json!([l.page["title"], l.titles]).to_string()
        } else {
            json!([l.detail_key, self.page]).to_string()
        };
        if self.reading_region != reading_region {
            self.reading_region = reading_region;
            self.shown = None;
        }
        if self.count > 0
            && self
                .shown
                .is_some_and(|at| now - at >= if self.page == 0 { 2.5 } else { 5.5 })
        {
            self.page = (self.page + 1) % (self.count + 1);
            self.shown = None;
            self.reading_region = if self.page == 0 {
                json!([l.page["title"], l.titles]).to_string()
            } else {
                json!([l.detail_key, self.page]).to_string()
            };
        }
        if !view["pages"][l.index].is_object() {
            return Ok(());
        }
        view["pages"][l.index]["gate_detail_page"] = json!(self.page);
        let l = layout(&a, view, settings, now);
        let lines = if self.page > 0 { &l.details } else { &l.titles };
        let can_type = self.page == 0 || matches!(l.state.as_str(), "approval" | "error");
        let count = lines.iter().map(|s| graphemes(s).len()).sum::<usize>();
        let key = json!([
            "gate",
            l.page["source"],
            l.page["session_id"],
            l.state,
            l.page["started_at"],
            l.page["detail_id"],
            self.page,
            lines
        ])
        .to_string();
        let target = if can_type && count > 0 {
            Some((0, key, count))
        } else {
            None
        };
        let mut fragment = json!({"pages":[{}]});
        self.reveal.apply(&mut fragment, target, now, enabled);
        view["pages"][l.index]["_gate_text_reveal"] = fragment["pages"][0]["_text_reveal"].clone();
        Ok(())
    }
    pub fn displayed(&mut self, panels: &[Panel], now: f64) {
        let Some(p) = panels.first() else {
            return;
        };
        self.reveal.displayed(p, now);
        if !self.key.is_empty()
            && p.meta["gate_detail_key"] == self.key
            && p.meta["gate_detail_page"].as_u64() == Some(self.page as u64)
            && p.meta["gate_reading_key"] == self.reading_region
            && p.meta["text_complete"] != false
        {
            self.shown.get_or_insert(now);
        }
    }
}

#[cfg(test)]
#[path = "gate_details_tests.rs"]
mod tests;
