//! Offline Sun/Moon ephemerides. SunCalc/Meeus, pinned source revision below.
//! Copyright (c) 2026 Volodymyr Agafonkin, BSD-2-Clause.
//! See licenses/suncalc-BSD-2-Clause.txt in the Agent Screen distribution.
//! All timestamps are UTC seconds; angles degrees, east longitude positive.
use anyhow::{bail, Result};
use chrono::{Datelike, NaiveDate, Offset, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};
const RAD: f64 = std::f64::consts::PI / 180.;
const TAU: f64 = std::f64::consts::TAU;
const J2000: f64 = 946728000.;
const EARTH_RADIUS: f64 = 6378.14;
const REVISION: &str = "aca7c1cbff4b40820c2c42579ea57d24a6f08be9";
fn inputs(timestamp: f64, latitude: f64, longitude: f64) -> Result<()> {
    if !timestamp.is_finite()
        || !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        bail!("Invalid astronomy coordinates or timestamp");
    }
    let year = Utc
        .timestamp_opt(timestamp as i64, 0)
        .single()
        .map(|d| d.year())
        .unwrap_or(0);
    if !(1900..=2150).contains(&year) {
        bail!("Astronomy supports dates from 1900 through 2150");
    }
    Ok(())
}
fn asin(v: f64) -> f64 {
    v.clamp(-1., 1.).asin()
}
fn acos(v: f64) -> f64 {
    v.clamp(-1., 1.).acos()
}
fn days(t: f64) -> f64 {
    (t - J2000) / 86400.
}
fn tt_days(days: f64) -> f64 {
    let y = 2000. + days / 365.2425;
    let delta = if y < 1920. {
        let t = y - 1900.;
        -2.79 + t * (1.494119 + t * (-0.0598939 + t * (0.0061966 - t * 0.000197)))
    } else if y < 1941. {
        let t = y - 1920.;
        21.20 + t * (0.84493 + t * (-0.076100 + t * 0.0020936))
    } else if y < 1961. {
        let t = y - 1950.;
        29.07 + t * (0.407 + t * (-1. / 233. + t / 2547.))
    } else if y < 1986. {
        let t = y - 1975.;
        45.45 + t * (1.067 + t * (-1. / 260. - t / 718.))
    } else if y < 2005. {
        let t = y - 2000.;
        63.86
            + t * (0.3345
                + t * (-0.060374 + t * (0.0017275 + t * (0.000651814 + t * 0.00002373599))))
    } else if y < 2050. {
        let t = y - 2000.;
        62.92 + t * (0.32217 + t * 0.005589)
    } else {
        let t = (y - 1820.) / 100.;
        -20. + 32. * t * t - 0.5628 * (2150. - y)
    };
    days + delta / 86400.
}
fn sun_coords(days: f64) -> (f64, f64, f64) {
    let t = days / 36525.;
    let mean = RAD * (280.46646 + t * (36000.76983 + t * 0.0003032));
    let anomaly = RAD * (357.52911 + t * (35999.05029 - t * 0.0001537));
    let (s, c) = anomaly.sin_cos();
    let centre = RAD
        * ((1.914602 - t * (0.004817 + t * 0.000014)) * s
            + (0.019993 - 0.000101 * t) * 2. * s * c
            + 0.000289 * s * (3. - 4. * s * s));
    let node = RAD * (125.04 - 1934.136 * t);
    let lon = mean + centre - RAD * (0.00569 + 0.00478 * node.sin());
    let ob = RAD * (23.439291 - t * (0.0130042 + t * (0.00000016 - t * 0.000000504)))
        + RAD * 0.00256 * node.cos();
    (
        (ob.cos() * lon.sin()).atan2(lon.cos()),
        asin(ob.sin() * lon.sin()),
        lon,
    )
}
fn nutation(t: f64) -> (f64, f64) {
    let node = RAD * (125.04452 - 1934.136261 * t);
    let sun = RAD * (280.4665 + 36000.7698 * t);
    let moon = RAD * (218.3165 + 481267.8813 * t);
    let correction = (-17.20 * node.sin() - 1.32 * (2. * sun).sin() - 0.23 * (2. * moon).sin()
        + 0.21 * (2. * node).sin())
        / 3600.;
    let obcorr = (9.20 * node.cos() + 0.57 * (2. * sun).cos() + 0.10 * (2. * moon).cos()
        - 0.09 * (2. * node).cos())
        / 3600.;
    let ob = 23.439291 - t * (0.0130042 + t * (0.00000016 - t * 0.000000504));
    (correction, RAD * (ob + obcorr))
}
fn moon_coords(days: f64) -> (f64, f64, f64, f64) {
    let t = days / 36525.;
    let longitude =
        218.3164477 + t * (481267.88123421 + t * (-0.0015786 + t * (1. / 538841. - t / 65194000.)));
    let elongation =
        297.8501921 + t * (445267.1114034 + t * (-0.0018819 + t * (1. / 545868. - t / 113065000.)));
    let sun_anomaly = 357.5291092 + t * (35999.0502909 + t * (-0.0001536 + t / 24490000.));
    let moon_anomaly =
        134.9633964 + t * (477198.8675055 + t * (0.0087414 + t * (1. / 69699. - t / 14712000.)));
    let distance_argument = 93.2720950
        + t * (483202.0175233 + t * (-0.0036539 + t * (-1. / 3526000. + t / 863310000.)));
    let (a1, a2, a3) = (
        119.75 + 131.849 * t,
        53.09 + 479264.290 * t,
        313.45 + 481266.484 * t,
    );
    let eccentricity = 1. - t * (0.002516 + t * 0.0000074);
    let (dr, mr, mpr, fr) = (
        RAD * elongation,
        RAD * sun_anomaly,
        RAD * moon_anomaly,
        RAD * distance_argument,
    );
    let (mut sl, mut sr, mut sb) = (0., 0., 0.);
    for [d, m, mp, f, lc, dc] in MOON_LONGITUDE {
        let arg = d as f64 * dr + m as f64 * mr + mp as f64 * mpr + f as f64 * fr;
        let factor = eccentricity.powi(m.abs());
        sl += lc as f64 * factor * arg.sin();
        sr += dc as f64 * factor * arg.cos();
    }
    for [d, m, mp, f, c] in MOON_LATITUDE {
        let arg = d as f64 * dr + m as f64 * mr + mp as f64 * mpr + f as f64 * fr;
        sb += c as f64 * eccentricity.powi(m.abs()) * arg.sin();
    }
    let (a1r, lpr) = (RAD * a1, RAD * longitude);
    sl += 3958. * a1r.sin() + 1962. * (lpr - fr).sin() + 318. * (RAD * a2).sin();
    sb += -2235. * lpr.sin()
        + 382. * (RAD * a3).sin()
        + 175. * (a1r - fr).sin()
        + 175. * (a1r + fr).sin()
        + 127. * (lpr - mpr).sin()
        - 115. * (lpr + mpr).sin();
    let (nut, ob) = nutation(t);
    let (l, b) = (RAD * (longitude + sl / 1e6 + nut), RAD * sb / 1e6);
    (
        (l.sin() * ob.cos() - b.tan() * ob.sin()).atan2(l.cos()),
        asin(b.sin() * ob.cos() + b.cos() * ob.sin() * l.sin()),
        385000.56 + sr / 1000.,
        l,
    )
}
fn sidereal(days: f64, lw: f64) -> f64 {
    RAD * (280.46061837 + 360.98564736629 * days) - lw
}
fn altitude(ha: f64, lat: f64, dec: f64) -> f64 {
    asin(lat.sin() * dec.sin() + lat.cos() * dec.cos() * ha.cos())
}
fn azimuth(ha: f64, lat: f64, dec: f64) -> f64 {
    (ha.sin().atan2(ha.cos() * lat.sin() - dec.tan() * lat.cos()) / RAD + 540.).rem_euclid(360.)
}
fn refraction(height: f64) -> f64 {
    let h = height.max(0.);
    0.0002967 / (h + 0.00312536 / (h + 0.08901179)).tan()
}
pub fn sun_position(timestamp: f64, latitude: f64, longitude: f64) -> Result<Value> {
    inputs(timestamp, latitude, longitude)?;
    let (d, phi, lw) = (days(timestamp), latitude * RAD, -longitude * RAD);
    let (ra, dec, _) = sun_coords(tt_days(d));
    let ha = sidereal(d, lw) - ra;
    let geometric = altitude(ha, phi, dec);
    Ok(
        json!({"azimuth_deg":azimuth(ha,phi,dec),"altitude_deg":(geometric+refraction(geometric))/RAD,"geometric_altitude_deg":geometric/RAD,"above_horizon":geometric/RAD>=-0.833}),
    )
}
pub fn moon_position(timestamp: f64, latitude: f64, longitude: f64) -> Result<Value> {
    inputs(timestamp, latitude, longitude)?;
    let (d, phi, lw) = (days(timestamp), latitude * RAD, -longitude * RAD);
    let (ra, dec, distance, _) = moon_coords(tt_days(d));
    let ha = sidereal(d, lw) - ra;
    let geo = altitude(ha, phi, dec);
    let topo = geo - asin(EARTH_RADIUS / distance * geo.cos());
    let apparent = (topo + refraction(topo)) / RAD;
    let parallactic = ha.sin().atan2(phi.tan() * dec.cos() - dec.sin() * ha.cos()) / RAD;
    let semi = 0.2725 * asin(EARTH_RADIUS / distance) / RAD;
    Ok(
        json!({"azimuth_deg":azimuth(ha,phi,dec),"altitude_deg":apparent,"geometric_altitude_deg":topo/RAD,"distance_km":distance,"parallactic_angle_deg":parallactic,"above_horizon":apparent+semi+0.09>=0.}),
    )
}
pub fn moon_illumination(timestamp: f64) -> Result<Value> {
    inputs(timestamp, 0., 0.)?;
    let d = tt_days(days(timestamp));
    let (sra, sdec, slon) = sun_coords(d);
    let (mra, mdec, distance, mlon) = moon_coords(d);
    let separation = acos(sdec.sin() * mdec.sin() + sdec.cos() * mdec.cos() * (sra - mra).cos());
    let incidence = (149598000. * separation.sin()).atan2(distance - 149598000. * separation.cos());
    let angle = (sdec.cos() * (sra - mra).sin())
        .atan2(sdec.sin() * mdec.cos() - sdec.cos() * mdec.sin() * (sra - mra).cos());
    let phase = ((mlon - slon) / TAU).rem_euclid(1.);
    let name = if phase < 0.0125 || phase > 0.9875 {
        "新月"
    } else if (phase - 0.25).abs() <= 0.0125 {
        "上弦月"
    } else if (phase - 0.5).abs() <= 0.0125 {
        "满月"
    } else if (phase - 0.75).abs() <= 0.0125 {
        "下弦月"
    } else if phase < 0.25 {
        "蛾眉月"
    } else if phase < 0.5 {
        "盈凸月"
    } else if phase < 0.75 {
        "亏凸月"
    } else {
        "残月"
    };
    Ok(
        json!({"phase":phase,"phase_name":name,"illuminated_fraction":(1.+incidence.cos())/2.,"illumination_angle_deg":angle/RAD,"waxing":phase<0.5}),
    )
}
fn wrap_pi(angle: f64) -> f64 {
    angle - TAU * (angle / TAU + 0.5).floor()
}
fn solar_transit(mut days: f64, lw: f64) -> f64 {
    for _ in 0..3 {
        let ha = wrap_pi(sidereal(days, lw) - sun_coords(tt_days(days)).0);
        days -= ha / TAU;
    }
    days
}
#[allow(clippy::too_many_arguments)]
fn crossing(
    target: f64,
    mut a: f64,
    mut b: f64,
    sine_a: f64,
    sine_b: f64,
    transit: f64,
    lw: f64,
    phi: f64,
    declination: f64,
) -> Option<f64> {
    let sine = target.sin();
    let rising = sine_a < sine_b;
    if (sine_a - sine) * (sine_b - sine) > 0. {
        return None;
    }
    let denominator = phi.cos() * declination.cos();
    let cosine = if denominator.abs() > 1e-15 {
        (sine - phi.sin() * declination.sin()) / denominator
    } else {
        0.
    };
    let ha = acos(cosine);
    let mut d = transit + if rising { -ha } else { ha } / TAU;
    for _ in 0..80 {
        let (ra, dec, _) = sun_coords(tt_days(d));
        let ha = sidereal(d, lw) - ra;
        let k = phi.cos() * dec.cos();
        let value = phi.sin() * dec.sin() + k * ha.cos() - sine;
        if (value < 0.) == rising {
            a = d;
        } else {
            b = d;
        }
        let slope = TAU * k * ha.sin();
        let step = if slope.abs() > 1e-15 {
            value / slope
        } else {
            f64::INFINITY
        };
        if a < d + step && d + step < b {
            d += step;
            if step.abs() < 1e-5 {
                return Some(J2000 + d * 86400.);
            }
        } else {
            d = (a + b) / 2.;
            if b - a < 1e-8 {
                return Some(J2000 + d * 86400.);
            }
        }
    }
    None
}
fn local_stamp(zone: Tz, date: NaiveDate, hour: u32) -> Result<f64> {
    let local = date
        .and_hms_opt(hour, 0, 0)
        .ok_or_else(|| anyhow::anyhow!("Invalid civil date"))?;
    if let Some(date) = zone.from_local_datetime(&local).earliest() {
        return Ok(date.timestamp() as f64);
    }
    // Match ZoneInfo's default fold=0 for civil midnights skipped by DST.
    for hours in 1..=48 {
        let previous = local - chrono::Duration::hours(hours);
        if let Some(date) = zone.from_local_datetime(&previous).earliest() {
            return Ok(
                (local.and_utc().timestamp() - date.offset().fix().local_minus_utc() as i64) as f64,
            );
        }
    }
    bail!("Civil date boundary unavailable")
}
fn times_for_date(date: NaiveDate, latitude: f64, longitude: f64, zone: Tz) -> Result<Value> {
    let start = local_stamp(zone, date, 0)?;
    let end = local_stamp(
        zone,
        date.succ_opt()
            .ok_or_else(|| anyhow::anyhow!("Invalid civil date"))?,
        0,
    )?;
    let noon = local_stamp(zone, date, 12)?;
    let (phi, lw) = (latitude * RAD, -longitude * RAD);
    let offset = 0.0009 + lw / TAU;
    let primary = solar_transit((days(noon) - offset + 0.5).floor() + offset, lw);
    let mut candidates: [Vec<f64>; 5] = Default::default();
    let mut extrema = vec![start, end];
    for shift in [-1., 0., 1.] {
        let transit = solar_transit(primary + shift, lw);
        let dec = sun_coords(tt_days(transit)).1;
        let noon_sine = (phi - dec).cos();
        let before = -(phi + sun_coords(tt_days(transit - 0.5)).1).cos();
        let after = -(phi + sun_coords(tt_days(transit + 0.5)).1).cos();
        candidates[0].push(J2000 + transit * 86400.);
        for point in [transit - 0.5, transit, transit + 0.5] {
            extrema.push(J2000 + point * 86400.);
        }
        for (degrees, rise, set) in [(-0.833, 1, 2), (-6., 3, 4)] {
            if let Some(t) = crossing(
                degrees * RAD,
                transit - 0.5,
                transit,
                before,
                noon_sine,
                transit,
                lw,
                phi,
                dec,
            ) {
                candidates[rise].push(t);
            }
            if let Some(t) = crossing(
                degrees * RAD,
                transit,
                transit + 0.5,
                noon_sine,
                after,
                transit,
                lw,
                phi,
                dec,
            ) {
                candidates[set].push(t);
            }
        }
    }
    let mut result = json!({"date":date.to_string()});
    for (i, field) in ["solar_noon", "sunrise", "sunset", "dawn", "dusk"]
        .iter()
        .enumerate()
    {
        result[*field] = json!(candidates[i]
            .iter()
            .filter(|v| start <= **v && **v < end)
            .min_by(|a, b| (**a - noon).abs().total_cmp(&(**b - noon).abs())));
    }
    let absent = result["sunrise"].is_null() && result["sunset"].is_null();
    let threshold = (-0.833 * RAD).sin();
    let heights: Vec<_> = extrema
        .into_iter()
        .filter(|t| start <= *t && *t <= end)
        .map(|t| {
            let d = days(t);
            let (ra, dec, _) = sun_coords(tt_days(d));
            altitude(sidereal(d, lw) - ra, phi, dec).sin()
        })
        .collect();
    result["polar_day"] =
        json!(absent && heights.iter().copied().fold(f64::INFINITY, f64::min) > threshold);
    result["polar_night"] =
        json!(absent && heights.iter().copied().fold(f64::NEG_INFINITY, f64::max) < threshold);
    Ok(result)
}
static SUN_CACHE: OnceLock<Mutex<VecDeque<(String, Value)>>> = OnceLock::new();
pub fn sun_times(timestamp: f64, latitude: f64, longitude: f64, tz: &str) -> Result<Value> {
    inputs(timestamp, latitude, longitude)?;
    if tz.len() > 128 {
        bail!("Invalid time zone");
    }
    let zone: Tz = tz
        .parse()
        .map_err(|_| anyhow::anyhow!("Unknown time zone"))?;
    let date = Utc
        .timestamp_opt(timestamp as i64, 0)
        .single()
        .unwrap()
        .with_timezone(&zone)
        .date_naive();
    let key = format!(
        "{date}:{:016x}:{:016x}:{tz}",
        latitude.to_bits(),
        longitude.to_bits()
    );
    let cache = SUN_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Ok(mut values) = cache.lock() {
        if let Some(i) = values.iter().position(|(k, _)| k == &key) {
            let pair = values.remove(i).unwrap();
            let value = pair.1.clone();
            values.push_back(pair);
            return Ok(value);
        }
    }
    let value = times_for_date(date, latitude, longitude, zone)?;
    if let Ok(mut values) = cache.lock() {
        values.push_back((key, value.clone()));
        while values.len() > 128 {
            values.pop_front();
        }
    }
    Ok(value)
}
pub fn sky_state(timestamp: f64, latitude: f64, longitude: f64, tz: &str) -> Result<Value> {
    inputs(timestamp, latitude, longitude)?;
    let mut sun = sun_position(timestamp, latitude, longitude)?;
    for (k, v) in sun_times(timestamp, latitude, longitude, tz)?
        .as_object()
        .unwrap()
    {
        sun[k] = v.clone();
    }
    let mut moon = moon_position(timestamp, latitude, longitude)?;
    for (k, v) in moon_illumination(timestamp)?.as_object().unwrap() {
        moon[k] = v.clone();
    }
    let tilt = (moon["illumination_angle_deg"].as_f64().unwrap()
        - moon["parallactic_angle_deg"].as_f64().unwrap()
        + 180.)
        .rem_euclid(360.)
        - 180.;
    moon["bright_limb_tilt_deg"] = json!(tilt);
    let h = sun["geometric_altitude_deg"].as_f64().unwrap();
    let band = if h >= -0.833 {
        "day"
    } else if h >= -6. {
        "civil_twilight"
    } else if h >= -12. {
        "nautical_twilight"
    } else if h >= -18. {
        "astronomical_twilight"
    } else {
        "night"
    };
    Ok(
        json!({"timestamp":timestamp,"latitude":latitude,"longitude":longitude,"timezone":tz,"source":"SunCalc/Meeus","source_revision":REVISION,"day_band":band,"sun":sun,"moon":moon}),
    )
}

// Full Meeus tables 47.A/47.B, losslessly transcribed from the pinned source.
const MOON_LONGITUDE: [[i32; 6]; 60] = [
    [0, 0, 1, 0, 6288774, -20905355],
    [2, 0, -1, 0, 1274027, -3699111],
    [2, 0, 0, 0, 658314, -2955968],
    [0, 0, 2, 0, 213618, -569925],
    [0, 1, 0, 0, -185116, 48888],
    [0, 0, 0, 2, -114332, -3149],
    [2, 0, -2, 0, 58793, 246158],
    [2, -1, -1, 0, 57066, -152138],
    [2, 0, 1, 0, 53322, -170733],
    [2, -1, 0, 0, 45758, -204586],
    [0, 1, -1, 0, -40923, -129620],
    [1, 0, 0, 0, -34720, 108743],
    [0, 1, 1, 0, -30383, 104755],
    [2, 0, 0, -2, 15327, 10321],
    [0, 0, 1, 2, -12528, 0],
    [0, 0, 1, -2, 10980, 79661],
    [4, 0, -1, 0, 10675, -34782],
    [0, 0, 3, 0, 10034, -23210],
    [4, 0, -2, 0, 8548, -21636],
    [2, 1, -1, 0, -7888, 24208],
    [2, 1, 0, 0, -6766, 30824],
    [1, 0, -1, 0, -5163, -8379],
    [1, 1, 0, 0, 4987, -16675],
    [2, -1, 1, 0, 4036, -12831],
    [2, 0, 2, 0, 3994, -10445],
    [4, 0, 0, 0, 3861, -11650],
    [2, 0, -3, 0, 3665, 14403],
    [0, 1, -2, 0, -2689, -7003],
    [2, 0, -1, 2, -2602, 0],
    [2, -1, -2, 0, 2390, 10056],
    [1, 0, 1, 0, -2348, 6322],
    [2, -2, 0, 0, 2236, -9884],
    [0, 1, 2, 0, -2120, 5751],
    [0, 2, 0, 0, -2069, 0],
    [2, -2, -1, 0, 2048, -4950],
    [2, 0, 1, -2, -1773, 4130],
    [2, 0, 0, 2, -1595, 0],
    [4, -1, -1, 0, 1215, -3958],
    [0, 0, 2, 2, -1110, 0],
    [3, 0, -1, 0, -892, 3258],
    [2, 1, 1, 0, -810, 2616],
    [4, -1, -2, 0, 759, -1897],
    [0, 2, -1, 0, -713, -2117],
    [2, 2, -1, 0, -700, 2354],
    [2, 1, -2, 0, 691, 0],
    [2, -1, 0, -2, 596, 0],
    [4, 0, 1, 0, 549, -1423],
    [0, 0, 4, 0, 537, -1117],
    [4, -1, 0, 0, 520, -1571],
    [1, 0, -2, 0, -487, -1739],
    [2, 1, 0, -2, -399, 0],
    [0, 0, 2, -2, -381, -4421],
    [1, 1, 1, 0, 351, 0],
    [3, 0, -2, 0, -340, 0],
    [4, 0, -3, 0, 330, 0],
    [2, -1, 2, 0, 327, 0],
    [0, 2, 1, 0, -323, 1165],
    [1, 1, -1, 0, 299, 0],
    [2, 0, 3, 0, 294, 0],
    [2, 0, -1, -2, 0, 8752],
];
const MOON_LATITUDE: [[i32; 5]; 60] = [
    [0, 0, 0, 1, 5128122],
    [0, 0, 1, 1, 280602],
    [0, 0, 1, -1, 277693],
    [2, 0, 0, -1, 173237],
    [2, 0, -1, 1, 55413],
    [2, 0, -1, -1, 46271],
    [2, 0, 0, 1, 32573],
    [0, 0, 2, 1, 17198],
    [2, 0, 1, -1, 9266],
    [0, 0, 2, -1, 8822],
    [2, -1, 0, -1, 8216],
    [2, 0, -2, -1, 4324],
    [2, 0, 1, 1, 4200],
    [2, 1, 0, -1, -3359],
    [2, -1, -1, 1, 2463],
    [2, -1, 0, 1, 2211],
    [2, -1, -1, -1, 2065],
    [0, 1, -1, -1, -1870],
    [4, 0, -1, -1, 1828],
    [0, 1, 0, 1, -1794],
    [0, 0, 0, 3, -1749],
    [0, 1, -1, 1, -1565],
    [1, 0, 0, 1, -1491],
    [0, 1, 1, 1, -1475],
    [0, 1, 1, -1, -1410],
    [0, 1, 0, -1, -1344],
    [1, 0, 0, -1, -1335],
    [0, 0, 3, 1, 1107],
    [4, 0, 0, -1, 1021],
    [4, 0, -1, 1, 833],
    [0, 0, 1, -3, 777],
    [4, 0, -2, 1, 671],
    [2, 0, 0, -3, 607],
    [2, 0, 2, -1, 596],
    [2, -1, 1, -1, 491],
    [2, 0, -2, 1, -451],
    [0, 0, 3, -1, 439],
    [2, 0, 2, 1, 422],
    [2, 0, -3, -1, 421],
    [2, 1, -1, 1, -366],
    [2, 1, 0, 1, -351],
    [4, 0, 0, 1, 331],
    [2, -1, 1, 1, 315],
    [2, -2, 0, -1, 302],
    [0, 0, 1, 3, -283],
    [2, 1, 1, -1, -229],
    [1, 1, 0, -1, 223],
    [1, 1, 0, 1, 223],
    [0, 1, -2, -1, -220],
    [2, 1, -1, -1, -220],
    [1, 0, 1, 1, -185],
    [2, -1, -2, -1, 181],
    [0, 1, 2, 1, -177],
    [4, 0, -2, -1, 176],
    [4, -1, -1, -1, 166],
    [1, 0, 1, -1, -164],
    [4, 0, 1, -1, 132],
    [1, 0, -1, -1, -119],
    [4, -1, 0, -1, 115],
    [2, -2, 0, 1, 107],
];

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(s: &str) -> f64 {
        let normalized = if s.len() == 17 && s.ends_with('Z') {
            format!("{}:00Z", &s[..16])
        } else {
            s.to_owned()
        };
        chrono::DateTime::parse_from_rfc3339(&normalized)
            .unwrap()
            .timestamp() as f64
    }
    fn n(v: &Value, k: &str) -> f64 {
        v[k].as_f64().unwrap()
    }
    fn reference() -> Value {
        serde_json::from_str(include_str!("../../fixtures/astronomy-reference.json")).unwrap()
    }
    fn separation(a: f64, b: f64, c: f64, d: f64) -> f64 {
        let (a, b, c, d) = (a * RAD, b * RAD, c * RAD, d * RAD);
        acos(b.sin() * d.sin() + b.cos() * d.cos() * (a - c).cos()) / RAD
    }
    #[test]
    fn jpl_all_64_positions_and_lunar_geometry() {
        let r = reference();
        assert_eq!(r["positions"].as_array().unwrap().len(), 64);
        for v in r["positions"].as_array().unwrap() {
            let t = stamp(v["timestamp"].as_str().unwrap());
            let actual = if v["body"] == "sun" {
                sun_position(t, n(v, "latitude"), n(v, "longitude"))
            } else {
                moon_position(t, n(v, "latitude"), n(v, "longitude"))
            }
            .unwrap();
            let error = separation(
                n(&actual, "azimuth_deg"),
                n(&actual, "altitude_deg"),
                n(v, "azimuth"),
                n(v, "altitude"),
            );
            assert!(error < 0.25, "JPL position error {error}: {v}");
        }
        for v in r["moon_geo"].as_array().unwrap() {
            let t = stamp(v["timestamp"].as_str().unwrap());
            assert!(
                (n(&moon_illumination(t).unwrap(), "illuminated_fraction") - n(v, "fraction"))
                    .abs()
                    < 0.005
            );
            assert!(
                (n(&moon_position(t, 0., 0.).unwrap(), "distance_km") - n(v, "distance")).abs()
                    < 100.
            );
        }
    }
    #[test]
    fn usno_rise_set_one_minute_and_named_phases_two_minutes() {
        let r = reference();
        for v in r["solar_times"].as_array().unwrap() {
            let t = stamp(&format!("{}T12:00:00Z", v["date"].as_str().unwrap()));
            let actual = sun_times(t, n(v, "latitude"), n(v, "longitude"), "UTC").unwrap();
            let field = v["field"].as_str().unwrap();
            let error = (n(&actual, field) - stamp(v["timestamp"].as_str().unwrap())).abs();
            assert!(error < 60., "USNO crossing error {error}: {v}");
        }
        for v in r["moon_phases"].as_array().unwrap() {
            let expected = stamp(v[0].as_str().unwrap());
            let target = v[1].as_f64().unwrap();
            let (mut a, mut b) = (expected - 12. * 3600., expected + 12. * 3600.);
            while b - a > 0.5 {
                let midpoint = (a + b) / 2.;
                let signed = (n(&moon_illumination(midpoint).unwrap(), "phase") - target + 0.5)
                    .rem_euclid(1.)
                    - 0.5;
                if signed < 0. {
                    a = midpoint;
                } else {
                    b = midpoint;
                }
            }
            assert!(((a + b) / 2. - expected).abs() < 120.);
        }
    }
    #[test]
    fn civil_date_and_dst_boundaries_are_stable() {
        for (date, lat, lon, tz) in [
            ("2026-11-07", 30.6, 114.3, "Asia/Shanghai"),
            ("2026-03-29", 51.5, -0.1, "Europe/London"),
            ("2026-11-01", 40.7, -74., "America/New_York"),
            ("2018-11-04", -23.55, -46.63, "America/Sao_Paulo"),
        ] {
            let zone: Tz = tz.parse().unwrap();
            let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap();
            let first = sun_times(local_stamp(zone, date, 0).unwrap(), lat, lon, tz).unwrap();
            let last = sun_times(
                local_stamp(zone, date, 23).unwrap() + 59. * 60.,
                lat,
                lon,
                tz,
            )
            .unwrap();
            assert_eq!(first, last);
            for field in ["sunrise", "sunset", "dawn", "dusk", "solar_noon"] {
                if let Some(event) = first[field].as_f64() {
                    assert_eq!(
                        Utc.timestamp_opt(event as i64, 0)
                            .single()
                            .unwrap()
                            .with_timezone(&zone)
                            .date_naive(),
                        date
                    );
                }
            }
        }
    }
    #[test]
    fn polar_events_are_null_and_finite() {
        for lat in [78.22334, 90., -90.] {
            for (date, summer) in [("2026-06-21", true), ("2026-12-21", false)] {
                let state =
                    sky_state(stamp(&format!("{date}T12:00:00Z")), lat, 15.64689, "UTC").unwrap();
                let sun = &state["sun"];
                assert!(sun["sunrise"].is_null());
                assert!(sun["sunset"].is_null());
                assert_eq!(sun["polar_day"], summer == (lat > 0.));
                assert_ne!(sun["polar_day"], sun["polar_night"]);
            }
        }
    }
    #[test]
    fn bright_limb_and_waning_crescent_preserve_approved_orientation() {
        let state = sky_state(stamp("2026-10-18T12:00:00Z"), 30.6, 114.3, "Asia/Shanghai").unwrap();
        let moon = &state["moon"];
        assert_eq!(moon["above_horizon"], true);
        assert_eq!(moon["phase_name"], "上弦月");
        assert!((n(moon, "bright_limb_tilt_deg") + 125.28521716849343).abs() < 1e-6);
        let phase = moon_illumination(stamp("2026-11-07T12:00:00Z")).unwrap();
        assert_eq!(phase["phase_name"], "残月");
        assert!((0.02..0.05).contains(&n(&phase, "illuminated_fraction")));
    }
    #[test]
    fn invalid_inputs_never_produce_nan_state() {
        let t = stamp("2026-11-07T12:00:00Z");
        for (lat, lon) in [(91., 10.), (10., 181.), (f64::INFINITY, 1.), (1., f64::NAN)] {
            assert!(sky_state(t, lat, lon, "UTC").is_err());
        }
        for t in [f64::INFINITY, f64::NAN, 1e50] {
            assert!(sky_state(t, 30.6, 114.3, "UTC").is_err());
        }
        assert!(sky_state(t, 30.6, 114.3, "Unknown/City").is_err());
    }
}
