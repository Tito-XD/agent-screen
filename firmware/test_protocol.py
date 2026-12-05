"""Validate the actual firmware decoder and round-trip independent RGB565 fixtures."""
from pathlib import Path
import struct
import subprocess
import tempfile

from PIL import Image
from encode_frame import encode_frame

ROOT = Path(__file__).resolve().parent
CPP_TEMPLATE = r'''#include <cstdint>
#include <cstddef>
#include <cstring>
#include <vector>
#include <cassert>
#include <iostream>
using std::size_t;
bool needsFrame = true;
struct Display {
 std::vector<uint16_t> pixels; unsigned windows=0;
 void setAddrWindow(uint16_t,uint16_t,uint16_t,uint16_t) { ++windows; }
 void pushColor(uint16_t color,uint16_t length) { pixels.insert(pixels.end(),length,color); }
} display;
/* ACTUAL_PARSER *//* ACTUAL_CONSUMER */
std::vector<uint8_t> data(uint16_t x,uint16_t y,uint16_t w,uint16_t h,uint16_t run) {
 std::vector<uint8_t> b={'A','S','R','2'};
 for (auto v:{x,y,w,h,run,uint16_t(0xF800)}) { b.push_back(v>>8);b.push_back(v&255); }
 return b;
}
bool decode(std::vector<uint8_t> b,bool needs=true,size_t chunk=1) {
 frame=FrameParser{}; display=Display{}; needsFrame=needs;
 for(size_t i=0;i<b.size();i+=chunk) consumeFrame(b.data()+i,std::min(chunk,b.size()-i));
 return frame.valid && frame.headerBytes==12 && !frame.runBytes && frame.pixels==frame.expectedPixels;
}
int main(){
 for(size_t chunk:{1,2,3,4,7,11,12,13,16,2048}) {
  assert(decode(data(0,0,240,240,57600),true,chunk));
  assert(display.pixels.size()==57600 && display.pixels.front()==0xF800);
 }
 assert(decode(data(17,19,80,45,3600),false));
 assert(!decode(data(17,19,80,45,3600),true));
 assert(!decode(data(239,0,2,1,2),false));
 assert(!decode(data(0,239,1,2,2),false));
 assert(!decode(data(65535,0,1,1,1),false));
 assert(!decode(data(0,0,0,240,1),false));
 assert(!decode(data(0,0,240,0,1),false));
 assert(!decode(data(0,0,240,240,0)));
 assert(!decode(data(0,0,240,240,57601)));
 assert(!decode(data(0,0,240,240,57599)));
 auto b=data(0,0,240,240,57600); b[0]='B';assert(!decode(b));
 b=data(0,0,240,240,57600); b.pop_back();assert(!decode(b));
 b=data(0,0,240,240,57600); b.push_back(0);assert(!decode(b));
 b=data(0,0,240,240,57600);b.resize(11);assert(!decode(b));
 std::cout<<"ASR2 C++ decoder: 10 chunk boundaries and 13 malformed/patch cases passed\n";
}
'''

def main():
    source = (ROOT / "src/main.cpp").read_text()
    start = source.index("struct FrameParser {")
    parser = source[start:source.index("static bool authorizedRequest()", start)]
    start = source.index("static void consumeFrame(")
    consumer = source[start:source.index("static void uploadFrame()", start)]
    cpp = CPP_TEMPLATE.replace("/* ACTUAL_PARSER */", parser).replace("/* ACTUAL_CONSUMER */", consumer)
    with tempfile.TemporaryDirectory(prefix="agent-screen-test-") as temp:
        path = Path(temp)
        (path / "decoder.cpp").write_text(cpp)
        subprocess.run(["c++", "-std=c++11", "-Wall", "-Wextra", "-o", str(path / "decoder"), str(path / "decoder.cpp")], check=True)
        subprocess.run([str(path / "decoder")], check=True)
    # Deterministic images keep this check runnable without private device previews.
    with tempfile.TemporaryDirectory(prefix="agent-screen-images-") as temp:
        for kind in range(3):
            path = Path(temp) / f"fixture-{kind}.png"
            image = Image.new("RGB", (240, 240))
            if kind == 0:
                image.paste((20, 30, 40), (0, 0, 240, 240))
            elif kind == 1:
                image.putdata([(x % 256, y % 256, (x + y) % 256)
                               for y in range(240) for x in range(240)])
            else:
                image.putdata([(255, 255, 255) if (x // 8 + y // 8) % 2 else (0, 0, 0)
                               for y in range(240) for x in range(240)])
            image.save(path)
            for rect in (None, (12, 17, 80, 45)):
                data = encode_frame(path, rect)
                assert data[:4] == b"ASR2"
                x, y, w, h = struct.unpack(">4H", data[4:12])
                decoded = []
                for count, color in struct.iter_unpack(">HH", data[12:]):
                    assert count
                    decoded.extend([color] * count)
                cropped = image.crop((x, y, x+w, y+h))
                expected = [((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
                            for r, g, b in cropped.getdata()]
                assert decoded == expected
    print("Six synthetic-image full/patch RGB565 round trips passed")

if __name__ == "__main__":
    main()
