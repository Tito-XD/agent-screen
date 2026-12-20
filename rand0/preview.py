"""Render synthetic frames offline. Does not read sessions or open a connection."""
from datetime import datetime
from pathlib import Path
from PIL import Image
from panel import render


def examples():
    pages = [
        {"source": "codex", "title": "让口袋先知显示 Agent 任务", "state": "working",
         "detail": "核对按键事件，合并双键短按，再检查墨水屏的刷新间隔。", "minutes": 12},
        {"source": "claude", "title": "给阅读页加夜间模式", "state": "approval",
         "detail": "允许安装本地依赖吗？", "minutes": 2},
        {"source": "cursor", "title": "检查周报导出格式", "state": "done",
         "detail": "计划进度 3/3", "minutes": 25},
    ]
    view = {"status": "live", "pages": pages}
    yield render(view)
    yield render(view, expanded=True)
    yield render(view, 1)
    yield render(view, 2)
    yield render({"status": "idle", "completed": 6, "today_seconds": 6480},
                 now=datetime(2026, 12, 16, 20, 35))


if __name__ == "__main__":
    frames = list(examples())
    board = Image.new("L", (212 * len(frames) + 12, 224), 212)
    for i, frame in enumerate(frames):
        board.paste(frame, (12 + 212 * i, 12))
    folder = Path(__file__).resolve().parents[1] / "artifacts" / "rand0"
    folder.mkdir(parents=True, exist_ok=True)
    board.resize((board.width*2, board.height*2), Image.Resampling.NEAREST).save(folder / "preview.png")
