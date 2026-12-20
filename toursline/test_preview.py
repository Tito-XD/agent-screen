import json
from pathlib import Path
from tempfile import TemporaryDirectory
from io import BytesIO
import time
import unittest
from PIL import Image, ImageSequence
from preview import select, encode, update


class PreviewTests(unittest.TestCase):
    def setUp(self):
        self.now = time.time()
        self.view = dict(now=self.now, source_fresh=True, mode="work",
                         presence=dict(available=True, locked=False, away=False),
                         pages=[dict(source="codex", state="working", title="sensitive")])
        self.cache = dict(version=1, view=self.view)

    def test_tito(self):
        from wolf import startled, idle, FUR
        awake = startled()
        self.assertEqual(awake.size,(32,16))
        data = BytesIO()
        awake.save(data, format='BMP')
        self.assertEqual(int.from_bytes(data.getvalue()[28:30],"little"), 24)
        self.assertEqual(awake.getpixel((13,4)),FUR['c'])
        self.assertEqual(idle().getpixel((16,4)),tuple(round(v*.66) for v in FUR['c']))
        self.assertEqual(awake.getpixel((29,9)),(255,59,37))
        self.assertEqual(awake.getpixel((24,9)),(255,184,40))

    def test_sleep(self):
        from assets import save_idle, idle
        with TemporaryDirectory() as root:
            path = Path(root)/"idle.gif"
            save_idle(path)
            with Image.open(path) as gif:
                self.assertEqual((gif.n_frames,gif.info["loop"]), (20,0))
                frames = [f.convert("RGB") for f in ImageSequence.Iterator(gif)]
                for f in frames:
                    self.assertEqual(f.info["duration"],100)
                    self.assertEqual(f.crop((0,0,24,16)).tobytes(),idle().crop((0,0,24,16)).tobytes())
                small = [f.getpixel((24,6))[2] for f in frames]
                big = [f.getpixel((26,2))[2] for f in frames]
                self.assertEqual((min(small), max(small)),(0,255))
                self.assertEqual(big,small[-2:]+small[:-2])

    def test_animations(self):
        for scene, count in [("working", 40), ("approval", 30), ("question",30), ("waiting",30)]:
            ext, content = encode(scene, "codex")
            self.assertEqual(ext, "gif")
            with Image.open(BytesIO(content)) as image:
                self.assertEqual((image.n_frames, image.info["loop"]), (count, 0))
                for f in ImageSequence.Iterator(image):
                    self.assertEqual((f.size, f.info["duration"]), ((32,16), 80))
                    self.assertEqual(sum(c != (0,0,0) for c in f.convert("RGB").crop((0,0,13,16)).getdata()), 137)

    def test_monospace(self):
        from lettering import ROWS, lettering
        self.assertEqual(set(ROWS),set("ABCDEFGHIJKLMNOPQRSTUVWXYZ?"))
        self.assertEqual(len(set(ROWS.values())),len(ROWS))
        for ch in ROWS:
            width, dots = lettering(ch)
            self.assertEqual(width,3)
            self.assertEqual({x for x,y in dots},set(range(3)))
            self.assertEqual({y for x,y in dots}, {0,1,2,4} if ch == "?" else set(range(5)))
        for word in ("RUN","ERR","ASK","OK?","WAIT","DONE","MIMO","KIMI","AGENT",
                     "CODEX","GEMINI","WINDSURF","NOWLEDGE","MWNMWN"):
            width, dots = lettering(word)
            self.assertEqual(width,4*len(word)-1)
            self.assertFalse(any(x%4 == 3 for x,y in dots))
            for i,ch in enumerate(word):
                part = {(x-4*i,y) for x,y in dots if x//4 == i}
                self.assertEqual(part,set(lettering(ch)[1]))

    def test_square_edges(self):
        from lettering import lettering
        ring = {(x,y) for x in range(3) for y in range(5) if x in (0,2) or y in (0,4)}
        self.assertEqual(set(lettering('O')[1]),ring)
        self.assertEqual(set(lettering('C')[1]),ring - {(2,1),(2,2),(2,3)})
        self.assertEqual(set(lettering('D')[1]),ring - {(2,0),(2,4)})
        for ch in 'ACEFGJOPQRS':
            self.assertTrue(all((x,0) in lettering(ch)[1] for x in range(3)),ch)
        for ch in 'CEGJOSU':
            self.assertTrue(all((x,4) in lettering(ch)[1] for x in range(3)),ch)

    def test_legends(self):
        from lettering import STATUS, lettering
        for state, (caption, ink) in STATUS.items():
            with Image.open(BytesIO(encode(state,"codex")[1])) as im:
                for f in ImageSequence.Iterator(im):
                    rgb = f.convert("RGB")
                    for top, text, color in [(2,"CODEX",(204,217,242)),(9,caption,ink)]:
                        width, points = lettering(text)
                        lit = {(x+(19-width)//2,y) for x,y in points}
                        self.assertEqual({(x,y) for y in range(5) for x in range(19)
                                          if rgb.getpixel((13+x,top+y)) == color},lit)

    def test_long_names_and_shared_colors(self):
        captions=[]
        for agent in ("cursor","copilot","codex","workbuddy"):
            with Image.open(BytesIO(encode("working",agent)[1])) as im:
                frames=[f.convert("RGB") for f in ImageSequence.Iterator(im)]
                title = {f.crop((13,2,32,7)).tobytes() for f in frames}
                self.assertEqual(len(title)==1,agent=="codex")
                self.assertEqual(len({f.crop((13,9,32,14)).tobytes() for f in frames}),1)
                captions.append(title)
        self.assertNotEqual(captions[0],captions[1])
        self.view["pages"][0]["source"]="secret_unknown"
        self.assertEqual(select(self.cache,self.now),("working","default"))

    def test_terminal(self):
        for scene in ("done","error"):
            ext, content = encode(scene, "codex")
            self.assertEqual((ext, int.from_bytes(content[28:30], "little")), ("bmp",24))
            self.assertEqual(Image.open(BytesIO(content)).size,(32,16))

    def test_priority_and_freshness(self):
        self.assertEqual(select(self.cache,self.now), ("working","codex"))
        self.view["pages"].append(dict(source="claude",state="approval"))
        self.assertEqual(select(self.cache,self.now), ("approval","claude"))
        self.assertIsNone(select(self.cache,self.now+16))
        for patch in [dict(source_fresh=False),dict(paused=True),dict(display_hold=True),
                      dict(presence=dict(available=True,locked=True,away=False)),dict(mode="idle")]:
            self.assertIsNone(select(dict(version=1,view={**self.view, **patch}),self.now))

    def test_dedup_and_hold(self):
        with TemporaryDirectory() as root:
            cache, output = Path(root)/"cache", Path(root)/"preview"
            cache.write_text(json.dumps(self.cache))
            update(cache,output)
            file = output / "current.gif"
            self.assertNotIn(b"sensitive", file.read_bytes())
            old = file.stat().st_ino
            update(cache,output)
            self.assertEqual(file.stat().st_ino, old)
            self.view["pages"][0]["state"]="done"
            cache.write_text(json.dumps(self.cache))
            update(cache,output)
            self.assertEqual(list(output.iterdir()), [output/"current.bmp"])
            cache.write_text("{")
            update(cache,output)
            self.assertFalse(list(output.iterdir()))
