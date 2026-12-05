"""Offline Sun/Moon ephemerides for the configured city, never device location.

Meeus/SunCalc algorithms adapted from SunCalc commit
aca7c1cbff4b40820c2c42579ea57d24a6f08be9 (2026-11-05):
https://github.com/mourner/suncalc/blob/aca7c1cbff4b40820c2c42579ea57d24a6f08be9/index.js
Copyright (c) 2026, Volodymyr Agafonkin. BSD-2-Clause; full notice in
licenses/suncalc-BSD-2-Clause.txt. No network, process, settings or file I/O.

Inputs are Unix UTC seconds and geographic degrees, east longitude positive.
All returned angles are degrees. Azimuth is clockwise from north: N=0, E=90,
S=180, W=270. Positions are approximate apparent topocentric positions (the Sun
uses negligible-parallax geocentric coordinates). Refraction is a standard
atmosphere model; local weather/terrain can shift observed rise/set times.
Supported dates: 1900 through 2150, the source delta-T model's intended range.
"""

from datetime import datetime, timedelta, timezone
from functools import lru_cache
import math
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError


RAD = math.pi / 180
TAU = math.tau
J2000_UNIX = 946728000.0
EARTH_RADIUS_KM = 6378.14
SOURCE = "SunCalc/Meeus"
SOURCE_REVISION = "aca7c1cbff4b40820c2c42579ea57d24a6f08be9"


def _number(value, label):
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ValueError("Invalid " + label)
    return float(value)


def _inputs(timestamp, latitude, longitude):
    timestamp = _number(timestamp, "timestamp")
    latitude, longitude = _number(latitude, "latitude"), _number(longitude, "longitude")
    if not -90 <= latitude <= 90 or not -180 <= longitude <= 180:
        raise ValueError("Coordinates outside geographic range")
    try:
        year = datetime.fromtimestamp(timestamp, timezone.utc).year
    except (OverflowError, OSError, ValueError):
        raise ValueError("Timestamp outside supported range") from None
    if not 1900 <= year <= 2150:
        raise ValueError("Astronomy supports dates from 1900 through 2150")
    return timestamp, latitude, longitude


def _asin(value):
    return math.asin(max(-1.0, min(1.0, value)))


def _acos(value):
    return math.acos(max(-1.0, min(1.0, value)))


def _days(timestamp):
    return (timestamp - J2000_UNIX) / 86400


def _tt_days(days):
    """Espenak & Meeus delta-T polynomial, TT minus UT in seconds."""
    year = 2000 + days / 365.2425
    if year < 1920:
        t = year - 1900
        delta = -2.79 + t * (1.494119 + t * (-.0598939 + t * (.0061966 - t * .000197)))
    elif year < 1941:
        t = year - 1920
        delta = 21.20 + t * (.84493 + t * (-.076100 + t * .0020936))
    elif year < 1961:
        t = year - 1950
        delta = 29.07 + t * (.407 + t * (-1 / 233 + t / 2547))
    elif year < 1986:
        t = year - 1975
        delta = 45.45 + t * (1.067 + t * (-1 / 260 - t / 718))
    elif year < 2005:
        t = year - 2000
        delta = 63.86 + t * (.3345 + t * (-.060374 + t * (.0017275 + t * (.000651814 + t * .00002373599))))
    elif year < 2050:
        t = year - 2000
        delta = 62.92 + t * (.32217 + t * .005589)
    else:
        t = (year - 1820) / 100
        delta = -20 + 32 * t * t - .5628 * (2150 - year)
    return days + delta / 86400


def _sun_coords(days):
    t = days / 36525
    mean_longitude = RAD * (280.46646 + t * (36000.76983 + t * .0003032))
    anomaly = RAD * (357.52911 + t * (35999.05029 - t * .0001537))
    sine, cosine = math.sin(anomaly), math.cos(anomaly)
    centre = RAD * ((1.914602 - t * (.004817 + t * .000014)) * sine +
                    (.019993 - .000101 * t) * 2 * sine * cosine +
                    .000289 * sine * (3 - 4 * sine * sine))
    node = RAD * (125.04 - 1934.136 * t)
    longitude = mean_longitude + centre - RAD * (.00569 + .00478 * math.sin(node))
    obliquity = RAD * (23.439291 - t * (.0130042 + t * (.00000016 - t * .000000504))) + RAD * .00256 * math.cos(node)
    return (math.atan2(math.cos(obliquity) * math.sin(longitude), math.cos(longitude)),
            _asin(math.sin(obliquity) * math.sin(longitude)), longitude)


def _nutation(t):
    node = RAD * (125.04452 - 1934.136261 * t)
    sun_longitude = RAD * (280.4665 + 36000.7698 * t)
    moon_longitude = RAD * (218.3165 + 481267.8813 * t)
    correction = (-17.20 * math.sin(node) - 1.32 * math.sin(2 * sun_longitude) -
                  .23 * math.sin(2 * moon_longitude) + .21 * math.sin(2 * node)) / 3600
    obliquity_correction = (9.20 * math.cos(node) + .57 * math.cos(2 * sun_longitude) +
                            .10 * math.cos(2 * moon_longitude) - .09 * math.cos(2 * node)) / 3600
    obliquity = 23.439291 - t * (.0130042 + t * (.00000016 - t * .000000504))
    return correction, RAD * (obliquity + obliquity_correction)


def _moon_coords(days):
    t = days / 36525
    longitude = 218.3164477 + t * (481267.88123421 + t * (-.0015786 + t * (1 / 538841 - t / 65194000)))
    elongation = 297.8501921 + t * (445267.1114034 + t * (-.0018819 + t * (1 / 545868 - t / 113065000)))
    sun_anomaly = 357.5291092 + t * (35999.0502909 + t * (-.0001536 + t / 24490000))
    moon_anomaly = 134.9633964 + t * (477198.8675055 + t * (.0087414 + t * (1 / 69699 - t / 14712000)))
    distance_argument = 93.2720950 + t * (483202.0175233 + t * (-.0036539 + t * (-1 / 3526000 + t / 863310000)))
    a1, a2, a3 = 119.75 + 131.849 * t, 53.09 + 479264.290 * t, 313.45 + 481266.484 * t
    eccentricity = 1 - t * (.002516 + t * .0000074)
    dr, mr, mpr, fr = [RAD * value for value in (elongation, sun_anomaly, moon_anomaly, distance_argument)]
    sl = sr = sb = 0.0
    for d, m, mp, f, longitude_coefficient, distance_coefficient in _MOON_LONGITUDE:
        argument = d * dr + m * mr + mp * mpr + f * fr
        factor = eccentricity ** abs(m)
        sl += longitude_coefficient * factor * math.sin(argument)
        sr += distance_coefficient * factor * math.cos(argument)
    for d, m, mp, f, coefficient in _MOON_LATITUDE:
        argument = d * dr + m * mr + mp * mpr + f * fr
        sb += coefficient * eccentricity ** abs(m) * math.sin(argument)
    a1r, lpr = RAD * a1, RAD * longitude
    sl += 3958 * math.sin(a1r) + 1962 * math.sin(lpr - fr) + 318 * math.sin(RAD * a2)
    sb += (-2235 * math.sin(lpr) + 382 * math.sin(RAD * a3) + 175 * math.sin(a1r - fr) +
           175 * math.sin(a1r + fr) + 127 * math.sin(lpr - mpr) - 115 * math.sin(lpr + mpr))
    nutation, obliquity = _nutation(t)
    l, b = RAD * (longitude + sl / 1e6 + nutation), RAD * sb / 1e6
    return (math.atan2(math.sin(l) * math.cos(obliquity) - math.tan(b) * math.sin(obliquity), math.cos(l)),
            _asin(math.sin(b) * math.cos(obliquity) + math.cos(b) * math.sin(obliquity) * math.sin(l)),
            385000.56 + sr / 1000, l)


def _sidereal_time(days, longitude_west):
    return RAD * (280.46061837 + 360.98564736629 * days) - longitude_west


def _altitude(hour_angle, latitude, declination):
    return _asin(math.sin(latitude) * math.sin(declination) +
                 math.cos(latitude) * math.cos(declination) * math.cos(hour_angle))


def _azimuth(hour_angle, latitude, declination):
    south_angle = math.atan2(math.sin(hour_angle), math.cos(hour_angle) * math.sin(latitude) -
                             math.tan(declination) * math.cos(latitude))
    return (south_angle / RAD + 540) % 360


def _refraction(height):
    height = max(0.0, height)
    return .0002967 / math.tan(height + .00312536 / (height + .08901179))


def sun_position(timestamp, latitude, longitude):
    timestamp, latitude, longitude = _inputs(timestamp, latitude, longitude)
    days, phi, lw = _days(timestamp), latitude * RAD, -longitude * RAD
    ra, dec, _ = _sun_coords(_tt_days(days))
    hour_angle = _sidereal_time(days, lw) - ra
    geometric = _altitude(hour_angle, phi, dec)
    return {"azimuth_deg": _azimuth(hour_angle, phi, dec),
            "altitude_deg": (geometric + _refraction(geometric)) / RAD,
            "geometric_altitude_deg": geometric / RAD,
            "above_horizon": geometric / RAD >= -.833}


def moon_position(timestamp, latitude, longitude):
    timestamp, latitude, longitude = _inputs(timestamp, latitude, longitude)
    days, phi, lw = _days(timestamp), latitude * RAD, -longitude * RAD
    ra, dec, distance, _ = _moon_coords(_tt_days(days))
    hour_angle = _sidereal_time(days, lw) - ra
    geocentric = _altitude(hour_angle, phi, dec)
    topocentric = geocentric - _asin(EARTH_RADIUS_KM / distance * math.cos(geocentric))
    apparent = (topocentric + _refraction(topocentric)) / RAD
    parallactic = math.atan2(math.sin(hour_angle), math.tan(phi) * math.cos(dec) - math.sin(dec) * math.cos(hour_angle)) / RAD
    semidiameter = .2725 * _asin(EARTH_RADIUS_KM / distance) / RAD
    return {"azimuth_deg": _azimuth(hour_angle, phi, dec), "altitude_deg": apparent,
            "geometric_altitude_deg": topocentric / RAD, "distance_km": distance,
            "parallactic_angle_deg": parallactic,
            "above_horizon": apparent + semidiameter + .09 >= 0}


def moon_illumination(timestamp):
    timestamp, _, _ = _inputs(timestamp, 0, 0)
    days = _tt_days(_days(timestamp))
    sra, sdec, slon = _sun_coords(days)
    mra, mdec, distance, mlon = _moon_coords(days)
    separation = _acos(math.sin(sdec) * math.sin(mdec) + math.cos(sdec) * math.cos(mdec) * math.cos(sra - mra))
    incidence = math.atan2(149598000 * math.sin(separation), distance - 149598000 * math.cos(separation))
    angle = math.atan2(math.cos(sdec) * math.sin(sra - mra),
                       math.sin(sdec) * math.cos(mdec) - math.cos(sdec) * math.sin(mdec) * math.cos(sra - mra))
    phase = ((mlon - slon) / TAU) % 1
    # Keep exact named events to a narrow visual window (~9 hours each side),
    # rather than calling a visible waning crescent a "new moon" two days early.
    if phase < .0125 or phase > .9875:
        name = "新月"
    elif abs(phase - .25) <= .0125:
        name = "上弦月"
    elif abs(phase - .5) <= .0125:
        name = "满月"
    elif abs(phase - .75) <= .0125:
        name = "下弦月"
    else:
        name = "蛾眉月" if phase < .25 else "盈凸月" if phase < .5 else "亏凸月" if phase < .75 else "残月"
    return {"phase": phase, "phase_name": name,
            "illuminated_fraction": (1 + math.cos(incidence)) / 2,
            "illumination_angle_deg": angle / RAD, "waxing": phase < .5}


def _wrap_pi(angle):
    # JavaScript Math.round differs from Python round at half-integers.
    return angle - TAU * math.floor(angle / TAU + .5)


def _solar_transit(days, lw):
    for _ in range(3):
        hour_angle = _wrap_pi(_sidereal_time(days, lw) - _sun_coords(_tt_days(days))[0])
        days -= hour_angle / TAU
    return days


def _sun_crossing(target, a, b, sine_a, sine_b, transit, lw, phi, declination):
    """Bracketed Meeus hour-angle solve, including near-grazing polar cases."""
    target_sine = math.sin(target)
    rising = sine_a < sine_b
    if (sine_a - target_sine) * (sine_b - target_sine) > 0:
        return None
    denominator = math.cos(phi) * math.cos(declination)
    cosine = (target_sine - math.sin(phi) * math.sin(declination)) / denominator if abs(denominator) > 1e-15 else 0
    hour_angle = _acos(cosine)
    days = transit + (-hour_angle if rising else hour_angle) / TAU
    for _ in range(80):
        ra, dec, _ = _sun_coords(_tt_days(days))
        hour_angle = _sidereal_time(days, lw) - ra
        k = math.cos(phi) * math.cos(dec)
        value = math.sin(phi) * math.sin(dec) + k * math.cos(hour_angle) - target_sine
        if (value < 0) == rising:
            a = days
        else:
            b = days
        slope = TAU * k * math.sin(hour_angle)
        step = value / slope if abs(slope) > 1e-15 else math.inf
        if a < days + step < b:
            days += step
            if abs(step) < 1e-5:
                return J2000_UNIX + days * 86400
        else:
            days = (a + b) / 2
            if b - a < 1e-8:
                return J2000_UNIX + days * 86400
    return None


@lru_cache(maxsize=128)
def _sun_times_for_date(date, latitude, longitude, timezone_name):
    zone = ZoneInfo(timezone_name)
    civil_date = datetime.fromisoformat(date)
    start = civil_date.replace(tzinfo=zone).timestamp()
    end = (civil_date + timedelta(days=1)).replace(tzinfo=zone).timestamp()
    local_noon = civil_date.replace(hour=12, tzinfo=zone).timestamp()
    phi, lw = latitude * RAD, -longitude * RAD
    offset = .0009 + lw / TAU
    primary_transit = _solar_transit(math.floor(_days(local_noon) - offset + .5) + offset, lw)
    candidates = {key: [] for key in ("solar_noon", "sunrise", "sunset", "dawn", "dusk")}
    # A solar-noon-centred day is not necessarily the configured civil day.
    # Retain only actual instants in its local-midnight window, including DST.
    extrema = [start, end]
    for shift in (-1, 0, 1):
        transit = _solar_transit(primary_transit + shift, lw)
        declination = _sun_coords(_tt_days(transit))[1]
        noon_sine = math.cos(phi - declination)
        nadir_before = -math.cos(phi + _sun_coords(_tt_days(transit - .5))[1])
        nadir_after = -math.cos(phi + _sun_coords(_tt_days(transit + .5))[1])
        candidates["solar_noon"].append(J2000_UNIX + transit * 86400)
        extrema.extend(J2000_UNIX + point * 86400 for point in (transit - .5, transit, transit + .5))
        for degrees, rise, setting in ((-.833, "sunrise", "sunset"), (-6, "dawn", "dusk")):
            angle = degrees * RAD
            candidates[rise].append(_sun_crossing(angle, transit - .5, transit, nadir_before, noon_sine, transit, lw, phi, declination))
            candidates[setting].append(_sun_crossing(angle, transit, transit + .5, noon_sine, nadir_after, transit, lw, phi, declination))
    result = {"date": date}
    for field, values in candidates.items():
        inside = [value for value in values if value is not None and start <= value < end]
        result[field] = min(inside, key=lambda value: abs(value - local_noon)) if inside else None
    absent = result["sunrise"] is None and result["sunset"] is None
    threshold = math.sin(-.833 * RAD)
    heights = []
    for instant in extrema:
        if start <= instant <= end:
            days = _days(instant)
            ra, dec, _ = _sun_coords(_tt_days(days))
            heights.append(math.sin(_altitude(_sidereal_time(days, lw) - ra, phi, dec)))
    result["polar_day"] = absent and min(heights) > threshold
    result["polar_night"] = absent and max(heights) < threshold
    return result


def sun_times(timestamp, latitude, longitude, timezone_name="UTC"):
    """Rise/set instants for the configured location's civil date, in Unix UTC."""
    timestamp, latitude, longitude = _inputs(timestamp, latitude, longitude)
    if not isinstance(timezone_name, str) or len(timezone_name) > 128:
        raise ValueError("Invalid time zone")
    try:
        zone = ZoneInfo(timezone_name)
    except (ZoneInfoNotFoundError, ValueError):
        raise ValueError("Unknown time zone") from None
    date = datetime.fromtimestamp(timestamp, zone).date().isoformat()
    return dict(_sun_times_for_date(date, latitude, longitude, timezone_name))


def sky_state(timestamp, latitude, longitude, timezone_name="UTC"):
    """JSON-safe state for the city; no device sensors or observations implied.

    ``bright_limb_tilt_deg`` is position angle minus parallactic angle: zero is
    toward the zenith, positive is toward celestial east. In a north-up horizon
    illustration with east left/west right and coordinates (u=right, v=up), use
    the planar light direction (-sin(tilt), cos(tilt)), not (sin, cos).
    """
    timestamp, latitude, longitude = _inputs(timestamp, latitude, longitude)
    sun = sun_position(timestamp, latitude, longitude)
    sun.update(sun_times(timestamp, latitude, longitude, timezone_name))
    moon = moon_position(timestamp, latitude, longitude)
    moon.update(moon_illumination(timestamp))
    moon["bright_limb_tilt_deg"] = (moon["illumination_angle_deg"] - moon["parallactic_angle_deg"] + 180) % 360 - 180
    height = sun["geometric_altitude_deg"]
    band = ("day" if height >= -.833 else "civil_twilight" if height >= -6 else
            "nautical_twilight" if height >= -12 else "astronomical_twilight" if height >= -18 else "night")
    return {"timestamp": timestamp, "latitude": latitude, "longitude": longitude,
            "timezone": timezone_name, "source": SOURCE, "source_revision": SOURCE_REVISION,
            "day_band": band, "sun": sun, "moon": moon}


# Full Meeus tables 47.A/47.B, transcribed from the pinned SunCalc source above.
# Columns: D, M, M', F, longitude (1e-6 deg), distance (1e-3 km).
_MOON_LONGITUDE = (
    (0, 0, 1, 0, 6288774, -20905355),
    (2, 0, -1, 0, 1274027, -3699111),
    (2, 0, 0, 0, 658314, -2955968),
    (0, 0, 2, 0, 213618, -569925),
    (0, 1, 0, 0, -185116, 48888),
    (0, 0, 0, 2, -114332, -3149),
    (2, 0, -2, 0, 58793, 246158),
    (2, -1, -1, 0, 57066, -152138),
    (2, 0, 1, 0, 53322, -170733),
    (2, -1, 0, 0, 45758, -204586),
    (0, 1, -1, 0, -40923, -129620),
    (1, 0, 0, 0, -34720, 108743),
    (0, 1, 1, 0, -30383, 104755),
    (2, 0, 0, -2, 15327, 10321),
    (0, 0, 1, 2, -12528, 0),
    (0, 0, 1, -2, 10980, 79661),
    (4, 0, -1, 0, 10675, -34782),
    (0, 0, 3, 0, 10034, -23210),
    (4, 0, -2, 0, 8548, -21636),
    (2, 1, -1, 0, -7888, 24208),
    (2, 1, 0, 0, -6766, 30824),
    (1, 0, -1, 0, -5163, -8379),
    (1, 1, 0, 0, 4987, -16675),
    (2, -1, 1, 0, 4036, -12831),
    (2, 0, 2, 0, 3994, -10445),
    (4, 0, 0, 0, 3861, -11650),
    (2, 0, -3, 0, 3665, 14403),
    (0, 1, -2, 0, -2689, -7003),
    (2, 0, -1, 2, -2602, 0),
    (2, -1, -2, 0, 2390, 10056),
    (1, 0, 1, 0, -2348, 6322),
    (2, -2, 0, 0, 2236, -9884),
    (0, 1, 2, 0, -2120, 5751),
    (0, 2, 0, 0, -2069, 0),
    (2, -2, -1, 0, 2048, -4950),
    (2, 0, 1, -2, -1773, 4130),
    (2, 0, 0, 2, -1595, 0),
    (4, -1, -1, 0, 1215, -3958),
    (0, 0, 2, 2, -1110, 0),
    (3, 0, -1, 0, -892, 3258),
    (2, 1, 1, 0, -810, 2616),
    (4, -1, -2, 0, 759, -1897),
    (0, 2, -1, 0, -713, -2117),
    (2, 2, -1, 0, -700, 2354),
    (2, 1, -2, 0, 691, 0),
    (2, -1, 0, -2, 596, 0),
    (4, 0, 1, 0, 549, -1423),
    (0, 0, 4, 0, 537, -1117),
    (4, -1, 0, 0, 520, -1571),
    (1, 0, -2, 0, -487, -1739),
    (2, 1, 0, -2, -399, 0),
    (0, 0, 2, -2, -381, -4421),
    (1, 1, 1, 0, 351, 0),
    (3, 0, -2, 0, -340, 0),
    (4, 0, -3, 0, 330, 0),
    (2, -1, 2, 0, 327, 0),
    (0, 2, 1, 0, -323, 1165),
    (1, 1, -1, 0, 299, 0),
    (2, 0, 3, 0, 294, 0),
    (2, 0, -1, -2, 0, 8752),
)
# Columns: D, M, M', F, latitude (1e-6 deg).
_MOON_LATITUDE = (
    (0, 0, 0, 1, 5128122),
    (0, 0, 1, 1, 280602),
    (0, 0, 1, -1, 277693),
    (2, 0, 0, -1, 173237),
    (2, 0, -1, 1, 55413),
    (2, 0, -1, -1, 46271),
    (2, 0, 0, 1, 32573),
    (0, 0, 2, 1, 17198),
    (2, 0, 1, -1, 9266),
    (0, 0, 2, -1, 8822),
    (2, -1, 0, -1, 8216),
    (2, 0, -2, -1, 4324),
    (2, 0, 1, 1, 4200),
    (2, 1, 0, -1, -3359),
    (2, -1, -1, 1, 2463),
    (2, -1, 0, 1, 2211),
    (2, -1, -1, -1, 2065),
    (0, 1, -1, -1, -1870),
    (4, 0, -1, -1, 1828),
    (0, 1, 0, 1, -1794),
    (0, 0, 0, 3, -1749),
    (0, 1, -1, 1, -1565),
    (1, 0, 0, 1, -1491),
    (0, 1, 1, 1, -1475),
    (0, 1, 1, -1, -1410),
    (0, 1, 0, -1, -1344),
    (1, 0, 0, -1, -1335),
    (0, 0, 3, 1, 1107),
    (4, 0, 0, -1, 1021),
    (4, 0, -1, 1, 833),
    (0, 0, 1, -3, 777),
    (4, 0, -2, 1, 671),
    (2, 0, 0, -3, 607),
    (2, 0, 2, -1, 596),
    (2, -1, 1, -1, 491),
    (2, 0, -2, 1, -451),
    (0, 0, 3, -1, 439),
    (2, 0, 2, 1, 422),
    (2, 0, -3, -1, 421),
    (2, 1, -1, 1, -366),
    (2, 1, 0, 1, -351),
    (4, 0, 0, 1, 331),
    (2, -1, 1, 1, 315),
    (2, -2, 0, -1, 302),
    (0, 0, 1, 3, -283),
    (2, 1, 1, -1, -229),
    (1, 1, 0, -1, 223),
    (1, 1, 0, 1, 223),
    (0, 1, -2, -1, -220),
    (2, 1, -1, -1, -220),
    (1, 0, 1, 1, -185),
    (2, -1, -2, -1, 181),
    (0, 1, 2, 1, -177),
    (4, 0, -2, -1, 176),
    (4, -1, -1, -1, 166),
    (1, 0, 1, -1, -164),
    (4, 0, 1, -1, 132),
    (1, 0, -1, -1, -119),
    (4, -1, 0, -1, 115),
    (2, -2, 0, 1, 107),
)
