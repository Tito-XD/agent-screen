"""Validated local display preferences shared by the bridge and its window."""
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent
SETTINGS_PATH = ROOT / "runtime" / "settings.json"
DEFAULTS = {"font_size": 76, "brightness": 191, "show_title": True,
            "animation": True, "dot_pattern": "breathe", "color_mode": "agent", "custom_color": "#FFFFFF",
            "work_theme": "classic", "idle_theme": "clock"}
DOT_PATTERNS = ("breathe", "ripple", "wave", "weave", "orbit")
WORK_THEMES = ("classic",)
IDLE_THEMES = ("clock", "system", "sky", "pet")
RETIRED_WORK_THEMES = ("fireflies", "weather", "sand", "pushbox")
RETIRED_IDLE_THEMES = ("lava", "matrix", "garden", "aquarium")


def validate(values):
    if not isinstance(values, dict) or set(values) - set(DEFAULTS):
        raise ValueError("设置格式无效")
    result = dict(DEFAULTS)
    result.update(values)
    for key, low, high in (("font_size", 60, 82), ("brightness", 1, 255)):
        value = result[key]
        if type(value) is not int or not low <= value <= high:
            raise ValueError("{} 必须在 {}–{} 之间".format(key, low, high))
    for key in ("show_title", "animation"):
        if type(result[key]) is not bool:
            raise ValueError(key + " 必须是开关值")
    if result["dot_pattern"] not in DOT_PATTERNS:
        raise ValueError("点阵动画无效")
    if result["color_mode"] not in ("agent", "custom"):
        raise ValueError("颜色模式无效")
    # Migrate retired themes without resetting the user's other preferences.
    if result["work_theme"] in RETIRED_WORK_THEMES:
        result["work_theme"] = DEFAULTS["work_theme"]
    if result["idle_theme"] in RETIRED_IDLE_THEMES:
        result["idle_theme"] = DEFAULTS["idle_theme"]
    if result["work_theme"] not in WORK_THEMES or result["idle_theme"] not in IDLE_THEMES:
        raise ValueError("主题无效")
    if not isinstance(result["custom_color"], str) or not re.fullmatch(r"#[0-9a-fA-F]{6}", result["custom_color"]):
        raise ValueError("颜色必须为 #RRGGBB")
    result["custom_color"] = result["custom_color"].upper()
    return result


def load_settings():
    if not SETTINGS_PATH.exists():
        return dict(DEFAULTS)
    values = json.loads(SETTINGS_PATH.read_text())
    # Recover an old or externally edited animation choice without discarding
    # the remaining preferences. New writes still pass strict validation.
    if isinstance(values, dict) and values.get("dot_pattern") not in DOT_PATTERNS:
        values["dot_pattern"] = DEFAULTS["dot_pattern"]
    return validate(values)


def save_settings(values):
    settings = validate(values)
    SETTINGS_PATH.parent.mkdir(parents=True, exist_ok=True)
    temporary = SETTINGS_PATH.with_suffix(".tmp")
    temporary.write_text(json.dumps(settings, ensure_ascii=False, indent=2))
    temporary.replace(SETTINGS_PATH)
    return settings


def render_signature(settings):
    return (settings["font_size"], settings["show_title"], settings["animation"],
            settings.get("dot_pattern", DEFAULTS["dot_pattern"]),
            settings["color_mode"], settings["custom_color"] if settings["color_mode"] == "custom" else "",
            settings["work_theme"], settings["idle_theme"])
