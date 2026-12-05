"""Exercise the real bounded cache and authenticated firmware upload callbacks."""
from pathlib import Path
import argparse
import datetime
import subprocess
import tempfile

from test_standby_clock import PREFIX, section

ROOT = Path(__file__).resolve().parent
TESTS = r'''
std::vector<uint8_t> panel(uint16_t count=21120) {
  std::vector<uint8_t> bytes={'A','S','R','2',0,0,0,152,0,240,0,88};
  bytes.push_back(count>>8);bytes.push_back(count&255);
  bytes.push_back(0xF8);bytes.push_back(0);
  return bytes;
}
void upload(const std::vector<uint8_t>& data,size_t chunk=7,bool aborted=false) {
  server.currentUpload.status=UPLOAD_FILE_START;uploadStandbyWeather();
  for(size_t at=0;at<data.size();at+=chunk){
    server.currentUpload.status=UPLOAD_FILE_WRITE;
    server.currentUpload.buf=const_cast<uint8_t*>(data.data()+at);
    server.currentUpload.currentSize=std::min(chunk,data.size()-at);
    uploadStandbyWeather();
  }
  server.currentUpload.status=aborted?UPLOAD_FILE_ABORTED:UPLOAD_FILE_END;
  uploadStandbyWeather();acceptWeather();
}
int main(int argc,char **argv){
  uint32_t id=7;
  for(auto value:{"","-1","+1","1x"," 1","4294967296","10000000000"})
    assert(!standbyWeatherId(value,id));
  assert(standbyWeatherId("4294967295",id)&&id==UINT32_MAX);
  assert(standbyWeatherId("0",id)&&id==0);
  server.headers["X-AgentScreen-Key"]=AUTH_KEY;
  server.headers["X-AgentScreen-Weather-Id"]="1234";
  auto data=panel();
  for(size_t chunk:{1,2,3,4,7,12,13,2048}){
    display=Display{};needsFrame=false;haveHeartbeat=true;lastHeartbeat=123;
    upload(data,chunk);
    assert(server.code==200 && standbyWeather.ready() && standbyWeather.id()==1234);
    assert(display.windows==0 && !needsFrame && haveHeartbeat && lastHeartbeat==123);
    standbyWeather.draw(display);
    assert(display.windows==1 && display.writes==0);
    for(size_t i=0;i<display.pixels.size();++i)
      assert(display.pixels[i]==(i<240*152?0:0xF800));
  }
  // Unauthorized clients/IDs cannot erase a previously accepted cache or redraw it.
  server.headers["X-AgentScreen-Key"]="wrong";clockDrawn=true;
  upload(data);assert(server.code==401 && standbyWeather.ready() && clockDrawn);
  server.headers["X-AgentScreen-Key"]=AUTH_KEY;
  server.headers["X-AgentScreen-Weather-Id"]="bad";
  upload(data);assert(server.code==400 && standbyWeather.ready() && clockDrawn);
  server.headers["X-AgentScreen-Weather-Id"]="4321";
  for(size_t byte:{0,4,6,8,10}){
    auto wrong=data;wrong[byte]^=1;upload(wrong);
    assert(server.code==400 && !standbyWeather.ready());
  }
  for(uint16_t count:{0,21119,21121}){
    upload(panel(count));assert(server.code==400 && !standbyWeather.ready());
  }
  auto truncated=data;truncated.pop_back();upload(truncated);
  assert(server.code==400 && !standbyWeather.ready());
  auto trailing=data;trailing.push_back(0);upload(trailing);
  assert(server.code==400 && !standbyWeather.ready());
  upload(data,4,true);assert(server.code==400 && !standbyWeather.ready());
  // At-capacity valid RLE succeeds; a single extra run is rejected without overflow.
  std::vector<uint8_t> maximum(data.begin(),data.begin()+12);
  for(int i=0;i<3068;++i)maximum.insert(maximum.end(),{0,1,0,0});
  const int remaining=21120-3068;
  maximum.insert(maximum.end(),{uint8_t(remaining>>8),uint8_t(remaining&255),0,0});
  assert(maximum.size()==StandbyWeather::CAPACITY);
  upload(maximum,2048);assert(server.code==200 && standbyWeather.ready());
  maximum.insert(maximum.end(),{0,1,0,0});upload(maximum,2048);
  assert(server.code==400 && !standbyWeather.ready());
  upload(data);assert(server.code==200 && standbyWeather.ready() && standbyWeather.id()==4321);
  if(argc==4){
    std::ifstream input(argv[1],std::ios::binary);
    std::vector<uint8_t> artwork((std::istreambuf_iterator<char>(input)),std::istreambuf_iterator<char>());
    upload(artwork);assert(server.code==200 && standbyWeather.ready());
    drawStandbyDisplay(display,true,std::stoul(argv[3]));
    standbyWeather.draw(display);display.save(argv[2]);
  }
  std::cout<<"Actual standby weather: authenticated streamed uploads, chunking, geometry, run bounds, capacity, abort and recovery passed\n";
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--panel", type=Path, help="Host-rendered 240x240 weather image")
    parser.add_argument("--preview", type=Path, help="Save combined native clock and cached panel")
    args = parser.parse_args()
    if bool(args.panel) != bool(args.preview):
        parser.error("--panel and --preview are required together")
    source = (ROOT / "src/main.cpp").read_text()
    globals_and_auth = section(source, "static constexpr uint32_t HEARTBEAT_MS", "static void jsonState()")
    uploads = section(source, "static void consumeFrame(", "static void startSetupAp()")
    endpoint = section(source, '  server.on("/api/standby-weather", HTTP_POST, [] {', '  server.on("/api/frame"')
    endpoint = endpoint.replace('  server.on("/api/standby-weather", HTTP_POST, [] {', "void acceptWeather() {")
    endpoint = endpoint.removesuffix("  }, uploadStandbyWeather);\n") + "}\n"
    cpp = PREFIX + '\n#include "standby_weather.h"\n' + globals_and_auth + uploads + endpoint + TESTS
    with tempfile.TemporaryDirectory(prefix="agent-screen-weather-test-") as temp:
        work = Path(temp)
        (work / "test.cpp").write_text(cpp)
        subprocess.run(["c++", "-std=c++11", "-Wall", "-Wextra", "-Wno-unused-variable", "-Wno-unused-function",
                        "-I", str(ROOT / "src"), "-o", str(work / "test"), str(work / "test.cpp")], check=True)
        command = [str(work / "test")]
        if args.panel:
            from encode_frame import encode_frame
            (work / "panel.rle").write_bytes(encode_frame(args.panel, (0, 152, 240, 88)))
            now = datetime.datetime.now().astimezone()
            minute = int((now.timestamp() + now.utcoffset().total_seconds()) // 60)
            command += [str(work / "panel.rle"), str(work / "preview.ppm"), str(minute)]
        subprocess.run(command, check=True)
        if args.preview:
            from PIL import Image
            Image.open(work / "preview.ppm").save(args.preview)
            print(f"Native clock and cached weather preview: {args.preview}")


if __name__ == "__main__":
    main()
