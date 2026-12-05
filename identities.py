"""Agent display names and icon colors, separate from execution state.

Colors follow the original Lobe Icons SVGs (linked in README.md). Monochrome
icons use their white foreground on our dark background. Multicolor icons use
one of their original colors. Unverified identities keep a neutral foreground.
"""
import re

NEUTRAL = "#D8D8D2"
AGENTS = {
    "codex": ("Codex", "#978FF8"),
    "claude": ("Claude Code", "#D97757"),
    "gemini": ("Gemini CLI", "#3186FF"),
    "cursor": ("Cursor", "#FFFFFF"),
    "opencode": ("OpenCode", "#FFFFFF"),
    "kiro": ("Kiro", "#9046FF"),
    "qwen": ("Qwen Code", "#6F69F7"),
    "qoder": ("Qoder CLI", "#2ADB5C"),
    "droid": ("Factory Droid", NEUTRAL),
    "zcode": ("ZCode", "#FFFFFF"),
    "copilot": ("GitHub Copilot", "#FFFFFF"),
    "windsurf": ("Windsurf", "#FFFFFF"),
    "codebuddy": ("CodeBuddy", "#2EA99D"),
    "junie": ("Junie", "#47E054"),
    "antigravity": ("Antigravity", "#3186FF"),
    "grok": ("Grok", "#FFFFFF"),
    "cline": ("Cline", "#FFFFFF"),
    "auggie": ("Augment Auggie", NEUTRAL),
    "kimi": ("Kimi Code", "#1783FF"),
    "vibe": ("Mistral Vibe", "#FF8205"),
    "hermes": ("Hermes Agent", "#FFFFFF"),
    "pi": ("pi", "#FFFFFF"),
    "goose": ("goose", "#FFFFFF"),
    "openclaw": ("OpenClaw", "#FF4D4D"),
    "amp": ("Amp", "#F34E3F"),
    "workbuddy": ("WorkBuddy", "#0DC8A6"),
    "mimo": ("MiMo", "#FFFFFF"),
    "zed": ("Zed", "#FFFFFF"),
    "nowledge": ("Nowledge Mem", "#92BCF4"),
}
ALIASES = {
    "openaicodex": "codex", "codexcli": "codex",
    "claudecode": "claude", "geminicli": "gemini",
    "kiroide": "kiro", "kirocli": "kiro", "qwencode": "qwen",
    "qodercli": "qoder", "factory": "droid", "factorydroid": "droid",
    "githubcopilot": "copilot", "githubcopilotcli": "copilot", "copilotcli": "copilot",
    "juniecli": "junie", "grokbuild": "grok", "augment": "auggie", "augmentauggie": "auggie",
    "kimicode": "kimi", "mistral": "vibe", "mistralvibe": "vibe", "hermesagent": "hermes",
}


def canonical_source(source):
    key = re.sub(r"[^a-z0-9]", "", str(source or "").lower())
    return ALIASES.get(key, key)


def identity(source):
    label = " ".join(str(source or "Agent Screen").split()) or "Agent Screen"
    return AGENTS.get(canonical_source(label), (label[:32], NEUTRAL))
