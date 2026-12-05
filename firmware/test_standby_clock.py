"""Run actual firmware lifecycle/clock code natively; render its real primitives."""
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent


def section(source, start, end):
    first = source.index(start)
    return source[first:source.index(end, first)]


PREFIX = r'''
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <functional>
#include <iostream>
#include <map>
#include <string>
#include <vector>
#include "standby_clock.h"
#include "standby_display.h"
#include "standby_weather.h"
#include "prepared_transition.h"
#include "scroll_display.h"
class String : public std::string {
 public:
  using std::string::string;
  using std::string::operator=;
  String() = default;
  String(uint32_t n) : std::string(std::to_string(n)) {}
};
using WiFiEventHandler = std::function<void()>;
enum { UPLOAD_FILE_START, UPLOAD_FILE_WRITE, UPLOAD_FILE_END, UPLOAD_FILE_ABORTED };
struct HTTPUpload {
  String name="frame";
  int status=UPLOAD_FILE_START;
  uint8_t *buf=nullptr;
  size_t currentSize=0;
};
struct Server {
  std::map<std::string, String> headers;
  int code=0;
  std::string body;
  HTTPUpload currentUpload;
  String header(const char *name) { return headers[name]; }
  void send(int status, const char *, const std::string &data) { code=status; body=data; }
  HTTPUpload &upload() { return currentUpload; }
} server;
struct FakeESP {
  size_t freeHeap=65536, maxBlock=65536;
  size_t getFreeHeap(){return freeHeap;}
  size_t getMaxFreeBlockSize(){return maxBlock;}
} ESP;
struct Panel {
  std::vector<uint16_t> pixels=std::vector<uint16_t>(240*240);
  std::vector<uint16_t> gram=std::vector<uint16_t>(240*320);
  unsigned fills=0, windows=0, writes=0, registerWrites=0;
  uint16_t origin=0;
  uint8_t command=0;
  std::vector<uint8_t> parameters;
  size_t cursor=0;
  int windowX=0, windowY=0, windowWidth=240, windowHeight=240;
  void startWrite(){ ++writes; }
  void endWrite(){ assert(writes); --writes; }
  void writecommand(uint8_t c){ assert(c==0x33 || c==0x37);command=c;parameters.clear();++registerWrites; }
  void writedata(uint8_t data){
    parameters.push_back(data);
    if(command==0x33 && parameters.size()==6)
      assert(parameters==std::vector<uint8_t>({0,0,1,64,0,0}));
    if(command==0x37 && parameters.size()==2){
      origin=uint16_t(parameters[0])<<8|parameters[1];assert(origin<320);
      for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
        pixels[y*240+x]=gram[((origin+y)%320)*240+x];
    }
  }
  void seedVisible(){
    for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
      gram[((origin+y)%320)*240+x]=pixels[y*240+x];
  }
  void setAddrWindow(int x,int y,int width,int height) {
    assert(x>=0 && y>=0 && width>0 && height>0 && x+width<=240 && y+height<=320);
    ++windows; windowX=x; windowY=y; windowWidth=width; windowHeight=height; cursor=0;
  }
  void pushColor(uint16_t color,uint32_t length) {
    assert(cursor+length<=unsigned(windowWidth*windowHeight));
    for(unsigned i=0;i<length;++i,++cursor) {
      unsigned row=windowY+cursor/windowWidth, column=windowX+cursor%windowWidth;
      gram[row*240+column]=color;
      unsigned visible=(row+320-origin)%320;
      if(visible<240)pixels[visible*240+column]=color;
    }
  }
  void fillScreen(uint16_t color){ ++fills; std::fill(pixels.begin(),pixels.end(),color); }
  void fillRoundRect(int x,int y,int width,int height,int radius,uint16_t color) {
    assert(x>=0 && y>=0 && width>0 && height>0 && x+width<=240 && y+height<=240);
    for(int yy=y;yy<y+height;++yy) for(int xx=x;xx<x+width;++xx) {
      double cx=std::max(double(x+radius),std::min(xx+0.5,double(x+width-radius)));
      double cy=std::max(double(y+radius),std::min(yy+0.5,double(y+height-radius)));
      double dx=xx+0.5-cx,dy=yy+0.5-cy;
      if(dx*dx+dy*dy<=radius*radius) pixels[yy*240+xx]=color;
    }
  }
  void save(const char *path) {
    std::ofstream out(path,std::ios::binary); out<<"P6\n240 240\n255\n";
    for(auto c:pixels) {
      unsigned char rgb[]={static_cast<unsigned char>(((c>>11)&31)*255/31),
        static_cast<unsigned char>(((c>>5)&63)*255/63),
        static_cast<unsigned char>((c&31)*255/31)};
      out.write(reinterpret_cast<char *>(rgb),3);
    }
  }
};
struct Display : ScrollDisplay<Panel> {
  void fillScreen(uint32_t color){ ++fills; ScrollDisplay<Panel>::fillScreen(color); }
};
Display display;
const uint16_t OFFLINE_RLE[]={57600,0};
const size_t OFFLINE_WORDS=2;
const char AUTH_KEY[]="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
uint16_t pgm_read_word(const uint16_t *p){ return *p; }
uint32_t now=0;
uint32_t millis(){ return now; }
void yield(){}
void jsonState(){ server.send(200,"application/json","{}"); }
'''

TESTS = r'''
void reset() {
  now=0; lastHeartbeat=0; lastFrame=0; haveHeartbeat=false; needsFrame=true;
  offlineDrawn=false; standbyClock=StandbyClock{}; fallbackActive=true;
  standbyActive=false; clockDrawn=false; fallbackStarted=0; clockMinute=0;
  clockWasSynced=false; setupAp=false; requestExpired=false; frameId=0;
  frame=FrameParser{}; display=Display{}; server=Server{};
  server.headers["X-AgentScreen-Key"]=AUTH_KEY;
}
void heartbeat(const char *epoch="1794398400",const char *offset="28800") {
  server.headers["X-AgentScreen-Time"]=epoch;
  server.headers["X-AgentScreen-UTC-Offset"]=offset;
  acceptHeartbeat();
}
std::vector<uint8_t> packet(bool full) {
  std::vector<uint8_t> out={'A','S','R','2'};
  for(uint16_t v:{uint16_t(0),uint16_t(0),uint16_t(full?240:8),
                  uint16_t(full?240:8),uint16_t(full?57600:64),uint16_t(0xFFFF)}) {
    out.push_back(v>>8);out.push_back(v&255);
  }
  return out;
}
void sendFrame(bool full,bool truncated=false) {
  auto bytes=packet(full);
  if(truncated) bytes.pop_back();
  server.currentUpload.status=UPLOAD_FILE_START;uploadFrame();
  server.currentUpload.status=UPLOAD_FILE_WRITE;
  server.currentUpload.buf=bytes.data();server.currentUpload.currentSize=bytes.size();uploadFrame();
  server.currentUpload.status=UPLOAD_FILE_END;uploadFrame();
  acceptFrame();
}
int main(int argc,char **argv) {
  // Native holdover: subsecond remainders, local offsets, midnight and millis rollover.
  StandbyClock c;
  c.tick(1000);assert(!c.valid());
  assert(c.sync("1704124799","28800",1000)); // 2024-01-01 23:59:59 UTC+8.
  uint32_t before=c.localMinute();assert(before%1440==1439);
  c.tick(1500);assert(c.localMinute()==before);
  c.tick(1999);assert(c.localMinute()==before);
  c.tick(2000);assert(c.localMinute()==before+1 && c.localMinute()%1440==0);
  assert(c.sync("1704124799","-18000",0));assert(c.localMinute()%1440==659);
  assert(c.sync("1704124799","28800",0xFFFFFF00u));
  c.tick(0x000002E7u);assert(c.localMinute()==before);
  c.tick(0x000002E8u);assert(c.localMinute()==before+1);
  uint32_t valid=c.localMinute();
  for(const char *bad:{"","-","+1704124799"," 1704124799","1704124799 ","1704124799x",
                       "1e9","1704067199","4102444800","99999999999999999999"}) {
    assert(!c.sync(bad,"28800",123));assert(c.valid() && c.localMinute()==valid);
  }
  for(const char *bad:{"","-","+1","50401","-50401","1.0","28800x"}) {
    assert(!c.sync("1704124799",bad,123));assert(c.localMinute()==valid);
  }
  assert(c.sync("1704067200","-50400",0));
  assert(c.sync("4102444799","50400",0));

  // Real callback authentication, legacy heartbeat compatibility and invalid headers.
  reset();server.headers["X-AgentScreen-Key"]="bad";heartbeat();
  assert(server.code==401 && !standbyClock.valid() && !haveHeartbeat);
  server.headers["X-AgentScreen-Key"]=AUTH_KEY;
  heartbeat("","");assert(server.code==200 && haveHeartbeat && !standbyClock.valid());
  now=100;heartbeat();assert(server.code==200 && standbyClock.valid() && lastHeartbeat==100);
  now=200;heartbeat("bad","28800");assert(server.code==400 && lastHeartbeat==100);
  heartbeat("1794398400","");assert(server.code==400 && lastHeartbeat==100);
  requestExpired=true;heartbeat();assert(server.code==401 && lastHeartbeat==100);

  // Exact timeout boundaries, local redraw cadence and reconnection full-frame requirement.
  reset();heartbeat();sendFrame(true);
  assert(server.code==200 && !needsFrame && !fallbackActive && frameId==1);
  now=19999;tickHeartbeat();assert(haveHeartbeat && !offlineDrawn && !clockDrawn);
  now=20000;tickHeartbeat();assert(!haveHeartbeat && offlineDrawn && needsFrame);
  now=59999;tickHeartbeat();assert(offlineDrawn && !clockDrawn);
  now=60000;tickHeartbeat();assert(clockDrawn && standbyActive && !offlineDrawn && needsFrame);
  auto fills=display.fills;
  now=61000;tickHeartbeat();assert(display.fills==fills);
  now=120000;tickHeartbeat();assert(display.fills==fills+1);
  heartbeat();tickHeartbeat();assert(haveHeartbeat && clockDrawn && needsFrame);
  now=124000;heartbeat();tickHeartbeat();assert(clockDrawn && needsFrame);
  sendFrame(false);assert(server.code==400 && fallbackActive && needsFrame);
  tickHeartbeat();assert(clockDrawn && needsFrame);
  sendFrame(true,true);assert(server.code==400 && needsFrame);
  tickHeartbeat();assert(clockDrawn);
  sendFrame(true);assert(server.code==200 && !clockDrawn && !standbyActive && !fallbackActive && !needsFrame);
  now+=19999;tickHeartbeat();assert(haveHeartbeat && !clockDrawn);
  now+=1;tickHeartbeat();assert(offlineDrawn && needsFrame);
  now+=40000;tickHeartbeat();assert(clockDrawn && standbyActive);

  // Continuous keepalives before a complete frame cannot indefinitely postpone fallback.
  reset();heartbeat();sendFrame(true);
  now=20000;tickHeartbeat();assert(offlineDrawn);
  for(now=24000;now<=60000;now+=4000){heartbeat();tickHeartbeat();}
  assert(clockDrawn && needsFrame && standbyActive);

  // Cold boot never invents wall time; setup instructions retain priority.
  reset();now=60000;tickHeartbeat();assert(clockDrawn && !standbyClock.valid());
  Display expected;drawStandbyDisplay(expected,false,0);assert(display.pixels==expected.pixels);
  reset();setupAp=true;now=60000;tickHeartbeat();assert(!clockDrawn && display.fills==0);
  setupAp=false;tickHeartbeat();assert(clockDrawn);

  // Outage begins near wrap, and a whole wrap during standby never revives the lost-link page.
  reset();now=0xFFFFFF00u;heartbeat();sendFrame(true);
  now+=20000;tickHeartbeat();assert(offlineDrawn);
  now+=40000;tickHeartbeat();assert(clockDrawn);
  now=lastHeartbeat+1000;tickHeartbeat();assert(clockDrawn && !offlineDrawn);

  // Check real calendar rollovers rather than a text fixture generated by the renderer.
  char date[40];
  assert(standbyFormatDate(28928159,date,sizeof(date)));assert(std::string(date)=="12月31日 周二");
  assert(standbyFormatDate(28928160,date,sizeof(date)));assert(std::string(date)=="1月1日 周三");
  assert(standbyFormatDate(28487519,date,sizeof(date)));assert(std::string(date)=="2月29日 周四");
  assert(standbyFormatDate(28487520,date,sizeof(date)));assert(std::string(date)=="3月1日 周五");
  // Exercise all real times: every round-dot clock fits the 208px content width.
  for(uint32_t minute=0;minute<1440;++minute) {
    char label[6];snprintf(label,sizeof(label),"%02u:%02u",unsigned(minute/60),unsigned(minute%60));
    assert(standbyTextWidth(STANDBY_TIME,label)<=208);
    drawStandbyDisplay(display,true,29905920+minute);
    assert(display.writes==0);
    // The firmware clock/date leave the weather region untouched.
    for(size_t i=152*240;i<display.pixels.size();++i) assert(display.pixels[i]==STANDBY_BACKGROUND);
  }
  if(argc>1){drawStandbyDisplay(display,true,29905920+12*60+34);display.save(argv[1]);}
  std::cout<<"Actual firmware standby: clock/timezone/rollover, authenticated sync, 20s/60s deadlines, "
              "reconnect/full-frame, failed uploads, cold boot/setup, redraw and 1440 clock renders passed\n";
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preview", type=Path, help="Optionally save the native 240px clock rendering as PNG")
    args = parser.parse_args()
    source = (ROOT / "src/main.cpp").read_text()
    globals_and_auth = section(source, "static constexpr uint32_t HEARTBEAT_MS", "static void jsonState()")
    decoder_and_upload = section(source, "static void consumeFrame(", "static void startSetupAp()")
    heartbeat = section(source, '  server.on("/api/heartbeat", HTTP_POST, [] {', '  server.on("/api/settings"')
    heartbeat = heartbeat.replace('  server.on("/api/heartbeat", HTTP_POST, [] {', "void acceptHeartbeat() {")
    heartbeat = heartbeat.removesuffix("  });\n") + "}\n"
    frame = section(source, '  server.on("/api/frame", HTTP_POST, [] {', '  server.on("/wifi"')
    frame = frame.replace('  server.on("/api/frame", HTTP_POST, [] {', "void acceptFrame() {")
    frame = frame.removesuffix("  }, uploadFrame);\n") + "}\n"
    cpp = PREFIX + globals_and_auth + decoder_and_upload + heartbeat + frame + TESTS
    with tempfile.TemporaryDirectory(prefix="agent-screen-standby-test-") as temp:
        work = Path(temp)
        (work / "test.cpp").write_text(cpp)
        subprocess.run(["c++", "-std=c++11", "-Wall", "-Wextra", "-Wno-unused-variable",
                        "-I", str(ROOT / "src"), "-o", str(work / "test"), str(work / "test.cpp")], check=True)
        subprocess.run([str(work / "test")] + ([str(work / "clock.ppm")] if args.preview else []), check=True)
        if args.preview:
            from PIL import Image

            Image.open(work / "clock.ppm").save(args.preview)
            print(f"Native display primitive preview: {args.preview}")


if __name__ == "__main__":
    main()
