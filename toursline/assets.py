"""Build resources once. Nothing from the user's collector is bundled."""
from pathlib import Path
import json
import sys
from preview import encode, ORDER
from identities import AGENTS, ALIASES
from PIL import Image

from wolf import idle, startled


def save_idle(target):
    wolf = idle()
    small = [(24,6),(25,6),(24,7),(24,8),(25,8)]
    big = [(26,2),(27,2),(28,2),(27,3),(26,4),(27,4),(28,4)]
    # The smaller Z lights first. Both go out briefly between breaths.
    levels = [0, 12, 32, 65, 110, 160, 202, 232, 249, 255,
              248, 227, 193, 150, 100, 56, 23, 6, 0, 0]
    frames = []
    for i, level in enumerate(levels):
        frame = wolf.copy()
        for points, b in [(small, level), (big, levels[i-2])]:
            for point in points:
                frame.putpixel(point, (b*65//255, b*152//255, b))
        frames.append(frame)
    frames[0].save(target, format="GIF", save_all=True, append_images=frames[1:],
                   duration=100, loop=0, disposal=2)


def build(dest):
    dest.mkdir(parents=True,exist_ok=True)
    agents = {key:key for key in AGENTS}
    agents.update({alias:key for alias,key in ALIASES.items() if key in AGENTS})
    agents['default'] = 'default'
    (dest/'agents.json').write_text(json.dumps(agents,sort_keys=True))
    for agent in sorted(set(agents.values())):
        for state in ORDER:
            ext,content=encode(state,agent)
            (dest/f'{state}-{agent}.{ext}').write_bytes(content)
    save_idle(dest/'idle.gif')
    startled().save(dest/'Tito.bmp')
    Image.new('RGB',(32,16)).save(dest/'dark.bmp')

if __name__=='__main__':
    build(Path(sys.argv[1]))
