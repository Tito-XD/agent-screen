//! Bounded public weather requests, shared cached observations and offline sky data.
use crate::common::{now, number, read_json, string, write_json};
use anyhow::{bail, ensure, Result};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use fs2::FileExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
const LIMIT: u64 = 256 * 1024;
fn default_city() -> Value {
    json!({"id":1791247,"name":"武汉","label":"武汉 · 湖北 · 中国","latitude":30.58333,"longitude":114.26667,"timezone":"Asia/Shanghai","country":"中国","country_code":"CN","admin1":"湖北"})
}
fn text(v: &Value, max: usize, optional: bool) -> Result<String> {
    if v.is_null() && optional {
        return Ok(String::new());
    }
    let s = v.as_str().ok_or_else(|| anyhow::anyhow!("invalid_city"))?;
    ensure!(
        s.chars().count() <= max && !s.chars().any(|c| c < ' '),
        "invalid_city"
    );
    Ok(s.trim().to_string())
}
fn num(v: &Value, min: f64, max: f64, optional: bool) -> Result<Value> {
    if v.is_null() && optional {
        return Ok(Value::Null);
    }
    let n = v
        .as_f64()
        .filter(|n| n.is_finite() && *n >= min && *n <= max)
        .ok_or_else(|| anyhow::anyhow!("invalid_response"))?;
    Ok(json!(n))
}
pub fn city(v: &Value) -> Result<Value> {
    let id = v["id"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow::anyhow!("invalid_city"))?;
    let name = text(&v["name"], 120, false)?;
    let zone = text(&v["timezone"], 80, false)?;
    ensure!(
        !name.is_empty() && zone.parse::<Tz>().is_ok(),
        "invalid_city"
    );
    let country = text(&v["country"], 120, true)?;
    let admin = text(&v["admin1"], 120, true)?;
    let mut labels = vec![];
    for s in [&name, &admin, &country] {
        if !s.is_empty() && !labels.contains(s) {
            labels.push(s.clone());
        }
    }
    Ok(
        json!({"id":id,"name":name,"latitude":num(&v["latitude"],-90.,90.,false)?,"longitude":num(&v["longitude"],-180.,180.,false)?,"timezone":zone,"country":country,"country_code":text(&v["country_code"],3,true)?,"admin1":admin,"label":labels.join(" · ")}),
    )
}
pub fn key(c: &Value) -> String {
    let raw = json!([c["id"], c["latitude"], c["longitude"], c["timezone"]]).to_string();
    hex::encode(Sha256::digest(raw.as_bytes()))[..24].into()
}
fn config(root: &Path) -> (Value, Option<&'static str>) {
    let p = root.join("runtime/weather-settings.json");
    if !p.exists() {
        return (json!({"enabled":true,"city":default_city()}), None);
    }
    let v = read_json(p);
    if let (Some(enabled), Ok(c)) = (v["enabled"].as_bool(), city(&v["city"])) {
        (json!({"enabled":enabled,"city":c}), None)
    } else {
        (
            json!({"enabled":false,"city":default_city()}),
            Some("invalid_settings"),
        )
    }
}
fn cache_path(root: &Path, c: &Value) -> PathBuf {
    root.join("runtime/weather")
        .join(format!("{}.json", key(c)))
}
fn cache(root: &Path, c: &Value) -> Value {
    let v = read_json(cache_path(root, c));
    if v["version"] == 1 && v["city_key"] == key(c) {
        v
    } else {
        json!({})
    }
}
fn date(at: f64, c: &Value) -> String {
    let z = string(&c["timezone"])
        .parse::<Tz>()
        .unwrap_or(chrono_tz::UTC);
    DateTime::<Utc>::from_timestamp(at as i64, 0)
        .unwrap_or_default()
        .with_timezone(&z)
        .format("%Y-%m-%d")
        .to_string()
}
pub fn snapshot(root: &Path, at: f64) -> Value {
    let (c, err) = config(root);
    let city = &c["city"];
    let v = cache(root, city);
    let data = &v["data"];
    let enabled = c["enabled"] == true;
    let fetched = number(&v["fetched_at"], 0.);
    let updated = number(&data["updated_at"], 0.);
    let deadline = number(&v["fetching_until"], 0.);
    let refreshing = enabled && deadline > at && deadline <= at + 50.;
    let usable = enabled
        && data["current"].is_object()
        && data["daily"].is_object()
        && fetched > 0.
        && updated > 0.
        && fetched <= at
        && updated <= at
        && at - fetched <= 21600.
        && at - updated <= 21600.
        && data["daily"]["date"] == date(at, city);
    let fresh = usable && at - fetched < 900. && at - updated < 1800.;
    let state = if !enabled {
        "disabled"
    } else if fresh {
        "fresh"
    } else if data["current"].is_object() {
        "stale"
    } else if refreshing {
        "loading"
    } else {
        "unavailable"
    };
    let mut result = json!({"enabled":enabled,"city":city,"timezone":city["timezone"],"status":state,"updated_at":data["updated_at"],"checked_at":v["checked_at"],"fetched_at":v["fetched_at"],"fresh":fresh,"stale":state=="stale","refreshing":refreshing,"usable":usable,"age_seconds":if updated>0.{json!((at-updated).max(0.) as u64)}else{Value::Null},"current":data["current"],"daily":data["daily"],"attribution":{"name":"Open-Meteo","url":"https://open-meteo.com/","license":"CC BY 4.0","license_url":"https://creativecommons.org/licenses/by/4.0/"}});
    let error = err.unwrap_or(string(&v["error"]));
    if [
        "invalid_settings",
        "timeout",
        "network_error",
        "http_error",
        "invalid_response",
        "response_too_large",
        "refresh_unavailable",
    ]
    .contains(&error)
    {
        result["error"] = json!(error)
    }
    result["render_key"] = json!(
        &hex::encode(Sha256::digest(
            json!([enabled, key(city), state, usable, fetched, data])
                .to_string()
                .as_bytes()
        ))[..20]
    );
    if let Ok(mut astro) = crate::astronomy::sky_state(
        (at / 60.).floor() * 60.,
        number(&city["latitude"], 30.58),
        number(&city["longitude"], 114.27),
        string(&city["timezone"]),
    ) {
        astro["sunrise"] = astro["sun"]["sunrise"].clone();
        astro["sunset"] = astro["sun"]["sunset"].clone();
        astro["moon_phase_label"] = astro["moon"]["phase_name"].clone();
        result["astronomy"] = astro;
    }
    result
}
fn request(endpoint: &str, params: &[(&str, String)]) -> Result<Value> {
    ensure!(
        [
            "https://geocoding-api.open-meteo.com/v1/search",
            "https://api.open-meteo.com/v1/forecast"
        ]
        .contains(&endpoint),
        "network_error"
    );
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .redirects(0)
        .build();
    let mut req = agent
        .get(endpoint)
        .set("Accept", "application/json")
        .set("Accept-Encoding", "identity")
        .set("User-Agent", "Agent-Screen/2.0");
    for (k, v) in params {
        req = req.query(k, v)
    }
    let resp = req.call().map_err(|e| {
        anyhow::anyhow!(match e {
            ureq::Error::Status(..) => "http_error",
            _ => "network_error",
        })
    })?;
    ensure!(resp.status() == 200, "http_error");
    ensure!(
        resp.header("Content-Type")
            .unwrap_or("")
            .contains("application/json")
            && ["", "identity"].contains(&resp.header("Content-Encoding").unwrap_or("")),
        "invalid_response"
    );
    ensure!(
        resp.header("Content-Length")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            <= LIMIT,
        "response_too_large"
    );
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("network_error"))?;
    ensure!(bytes.len() as u64 <= LIMIT, "response_too_large");
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid_response"))?;
    ensure!(v.is_object() && v["error"] != true, "invalid_response");
    Ok(v)
}
pub fn search(query: &str) -> Result<Vec<Value>> {
    let q = text(&json!(query), 100, false)?;
    if q.chars().count() < 2 {
        return Ok(vec![]);
    }
    let raw = request(
        "https://geocoding-api.open-meteo.com/v1/search",
        &[
            ("name", q),
            ("count", "10".into()),
            ("language", "zh".into()),
            ("format", "json".into()),
        ],
    )?;
    let mut rows = vec![];
    if let Some(values) = raw["results"].as_array() {
        for v in values.iter().take(10) {
            if let Ok(c) = city(v) {
                if !rows.iter().any(|x: &Value| x["id"] == c["id"]) {
                    rows.push(c)
                }
            }
        }
    } else if !raw["results"].is_null() {
        bail!("invalid_response")
    }
    Ok(rows)
}
fn condition(code: i64) -> &'static str {
    match code {
        0 => "晴",
        1 => "晴间多云",
        2 => "多云",
        3 => "阴",
        45 => "雾",
        48 => "雾凇",
        51 => "小毛毛雨",
        53 => "毛毛雨",
        55 => "强毛毛雨",
        56 => "冻毛毛雨",
        57 => "强冻毛毛雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        66 => "冻雨",
        67 => "强冻雨",
        71 => "小雪",
        73 => "中雪",
        75 => "大雪",
        77 => "雪粒",
        80 => "小阵雨",
        81 => "阵雨",
        82 => "强阵雨",
        85 => "阵雪",
        86 => "强阵雪",
        95 => "雷暴",
        96 => "雷暴伴冰雹",
        99 => "强雷暴伴冰雹",
        _ => "未知",
    }
}
fn forecast(c: &Value) -> Result<Value> {
    let raw=request("https://api.open-meteo.com/v1/forecast",&[("latitude",c["latitude"].to_string()),("longitude",c["longitude"].to_string()),("timezone",string(&c["timezone"]).into()),("current","temperature_2m,apparent_temperature,weather_code,cloud_cover,precipitation,rain,snowfall,wind_speed_10m,wind_direction_10m,is_day".into()),("daily","temperature_2m_max,temperature_2m_min,sunrise,sunset".into()),("forecast_days","1".into()),("timeformat","unixtime".into()),("temperature_unit","celsius".into()),("wind_speed_unit","kmh".into()),("precipitation_unit","mm".into())])?;
    let r = &raw["current"];
    let d = &raw["daily"];
    let code = num(&r["weather_code"], 0., 99., false)?.as_f64().unwrap();
    let day = num(&r["is_day"], 0., 1., false)?.as_f64().unwrap();
    ensure!(code.fract() == 0. && day.fract() == 0., "invalid_response");
    let mut current = json!({"temperature_c":num(&r["temperature_2m"],-100.,80.,false)?,"weather_code":code as i64,"condition":condition(code as i64),"is_day":day==1.,"interval_seconds":num(r.get("interval").unwrap_or(&json!(900)),1.,86400.,false)?});
    for (out, input, min, max) in [
        (
            "apparent_temperature_c",
            "apparent_temperature",
            -120.,
            100.,
        ),
        ("cloud_cover", "cloud_cover", 0., 100.),
        ("precipitation_mm", "precipitation", 0., 10000.),
        ("rain_mm", "rain", 0., 10000.),
        ("snowfall_cm", "snowfall", 0., 10000.),
        ("wind_speed_kmh", "wind_speed_10m", 0., 1000.),
        ("wind_direction_deg", "wind_direction_10m", 0., 360.),
    ] {
        current[out] = num(&r[input], min, max, true)?;
    }
    let day_start = num(&d["time"][0], 1., 4102444800., false)?
        .as_f64()
        .unwrap();
    Ok(
        json!({"updated_at":num(&r["time"],1.,4102444800.,false)?,"current":current,"daily":{"date":date(day_start,c),"sunrise":num(&d["sunrise"][0],0.,4102444800.,true)?,"sunset":num(&d["sunset"][0],0.,4102444800.,true)?,"temp_max_c":num(&d["temperature_2m_max"][0],-100.,80.,true)?,"temp_min_c":num(&d["temperature_2m_min"][0],-100.,80.,true)?}}),
    )
}
fn lock(root: &Path, c: &Value) -> Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let p = root.join("runtime/weather");
    fs::create_dir_all(&p)?;
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .open(p.join(format!("{}.lock", key(c))))?)
}
pub fn schedule(root: &Path, force: bool) -> Result<()> {
    let (c, err) = config(root);
    if err.is_some() || c["enabled"] != true {
        return Ok(());
    }
    let city = &c["city"];
    let l = lock(root, city)?;
    if l.try_lock_exclusive().is_err() {
        return Ok(());
    }
    let mut v = cache(root, city);
    let at = now();
    let deadline = number(&v["fetching_until"], 0.);
    let checked = number(&v["checked_at"], 0.);
    if deadline > at && deadline <= at + 50. {
        return Ok(());
    }
    if checked <= at
        && at - checked < if force { 30. } else { 900. }
        && date(checked, city) == date(at, city)
    {
        return Ok(());
    }
    let attempt = format!("{}-{}", std::process::id(), at);
    v["version"] = json!(1);
    v["city_key"] = json!(key(city));
    v["city"] = city.clone();
    v["checked_at"] = json!(at);
    v["fetching_until"] = json!(at + 45.);
    v["attempt_id"] = json!(attempt);
    write_json(cache_path(root, city), &v)?;
    let spawn = Command::new(std::env::current_exe()?)
        .arg("weather-fetch")
        .arg(key(city))
        .arg(&attempt)
        .env("AGENT_SCREEN_ROOT", root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawn {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(_) => {
            v["fetching_until"] = json!(0);
            v["error"] = json!("refresh_unavailable");
            write_json(cache_path(root, city), &v)?;
        }
    }
    Ok(())
}
pub fn fetch(root: &Path, k: &str, attempt: &str) -> Result<()> {
    let (c, e) = config(root);
    if e.is_some() || c["enabled"] != true || key(&c["city"]) != k {
        return Ok(());
    }
    let city = &c["city"];
    if cache(root, city)["attempt_id"] != attempt {
        return Ok(());
    }
    let result = forecast(city);
    let l = lock(root, city)?;
    l.lock_exclusive()?;
    let mut v = cache(root, city);
    if v["attempt_id"] != attempt {
        return Ok(());
    }
    v["fetching_until"] = json!(0);
    match result {
        Ok(data) => {
            v["data"] = data;
            v["fetched_at"] = json!(now());
            v["error"] = Value::Null;
        }
        Err(e) => {
            v["error"] = json!(e.to_string());
        }
    }
    write_json(cache_path(root, city), &v)
}
pub fn configure(root: &Path, v: &Value) -> Result<Value> {
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("invalid_settings"))?;
    ensure!(
        !obj.is_empty() && obj.keys().all(|k| k == "enabled" || k == "city"),
        "invalid_settings"
    );
    let (mut c, _) = config(root);
    if let Some(e) = obj.get("enabled") {
        ensure!(e.is_boolean(), "invalid_settings");
        c["enabled"] = e.clone()
    }
    if let Some(x) = obj.get("city") {
        c["city"] = city(x)?;
    }
    write_json(root.join("runtime/weather-settings.json"), &c)?;
    schedule(root, false)?;
    Ok(snapshot(root, now()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupt_config_never_enables_network() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("runtime")).unwrap();
        fs::write(d.path().join("runtime/weather-settings.json"), b"bad").unwrap();
        let s = snapshot(d.path(), 1794140000.);
        assert_eq!(s["enabled"], false);
        assert_eq!(s["error"], "invalid_settings");
    }
    #[test]
    fn city_checks_bounds() {
        assert!(
            city(&json!({"id":1,"name":"X","latitude":91,"longitude":0,"timezone":"UTC"})).is_err()
        );
        assert!(city(&default_city()).is_ok());
    }
    #[test]
    fn future_cache_is_unusable() {
        let d = tempfile::tempdir().unwrap();
        let c = default_city();
        write_json(cache_path(d.path(),&c),&json!({"version":1,"city_key":key(&c),"fetched_at":2000,"data":{"updated_at":2000,"current":{},"daily":{"date":date(1000.,&c)}}})).unwrap();
        assert_eq!(snapshot(d.path(), 1000.)["usable"], false);
    }
}
