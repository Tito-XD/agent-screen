"""Exercise actual application Wi-Fi lifecycle code with native SDK/server fakes."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parent
source = (root / "src/main.cpp").read_text()
globals_start = source.index("static constexpr uint32_t HEARTBEAT_MS")
globals_end = source.index("struct FrameParser", globals_start)
ap_start = source.index("static void startSetupAp()")
ap_end = source.index("static void setupPage()", ap_start)
network_start = source.index("  stationGotIpHandler = WiFi.onStationModeGotIP")
network_end = source.index("  connectStarted = millis();", network_start) + len("  connectStarted = millis();")
loop_start = source.index("void loop() {")

prefix = r'''
#include <cassert>
#include <cstdint>
#include <functional>
#include <sstream>
#include <string>
#include <iostream>
#include "standby_clock.h"
#include "standby_weather.h"
#include "prepared_transition.h"
const int HEX=16, WIFI_STA=1, WIFI_AP_STA=3, WIFI_NONE_SLEEP=0, WL_CONNECTED=3;
const int TFT_BLACK=0, TFT_WHITE=0xffff;
class String: public std::string {
 public:
 using std::string::string; using std::string::operator=;
 String() = default;
 String(uint32_t n,int) { std::ostringstream out;out<<std::hex<<n;assign(out.str()); }
};
struct WiFiEventStationModeGotIP {};
using WiFiEventHandler=std::function<void(const WiFiEventStationModeGotIP&)>;
struct FakeIP { String toString() { return String("192.168.31.50"); } };
struct FakeWiFi {
 bool persistentFlag=false, connected=false, ap=false;
 bool savedWithPersistence=false; int begins=0; String storedSsid;
 WiFiEventHandler onStationModeGotIP(WiFiEventHandler h) { return h; }
 void persistent(bool flag) { persistentFlag=flag; }
 void mode(int m) { if(m==WIFI_STA)ap=false; }
 void setAutoReconnect(bool) {}
 void setSleepMode(int) {}
 void begin() { ++begins; }
 void begin(const char *ssid,const char *) {
  ++begins;
  if(persistentFlag) { storedSsid=ssid; savedWithPersistence=true; }
 }
 int status() { return connected ? WL_CONNECTED : 0; }
 void softAP(const char *,const char *) { ap=true; }
 void softAPdisconnect(bool) { ap=false; }
 FakeIP localIP() { return {}; }
} WiFi;
struct FakeServer { int starts=0; void begin(){++starts;} void handleClient(){} } server;
struct FakeDisplay {
 void resetScroll(){}
 void fillScreen(int){} void setTextColor(int,int=0){} void setTextSize(int){}
 void setCursor(int,int){} template<typename T>void println(const T&){}
} display;
struct FakeESP {
  uint32_t getChipId(){return 0x2581fc;}
  size_t getFreeHeap(){return 65536;}
  size_t getMaxFreeBlockSize(){return 65536;}
} ESP;
uint32_t now=0;
uint32_t millis(){return now;} void yield(){} void tickHeartbeat(){}
'''
tests = r'''
int main() {
 initializeNetwork();
 assert(WiFi.begins==1 && !WiFi.persistentFlag);
 // The retained GotIP callback defers restart until the main loop.
 WiFi.connected=true;
 stationGotIpHandler(WiFiEventStationModeGotIP{});
 assert(server.starts==0);
 loop(); assert(server.starts==1);
 for(int i=0;i<5;++i)loop(); assert(server.starts==1);

 // First setup AP opens a listener, then a successful manual join saves SDK
 // credentials under persistence and restarts the listener after closing AP.
 setupAp=false; startSetupAp(); assert(server.starts==2 && WiFi.ap);
 connectingNew=true; pendingSsid="fixture-network"; pendingPassword="fixture-password";
 loop();
 assert(WiFi.savedWithPersistence && WiFi.storedSsid=="fixture-network");
 assert(!WiFi.persistentFlag && pendingSsid.empty() && pendingPassword.empty());
 assert(!setupAp && !WiFi.ap && !connectingNew && server.starts==3);

 // A second GotIP during SDK saving and later ordinary reconnect both recover.
 stationGotIpHandler(WiFiEventStationModeGotIP{}); loop(); assert(server.starts==4);
 WiFi.connected=false; loop(); assert(server.starts==4);
 WiFi.connected=true; stationGotIpHandler(WiFiEventStationModeGotIP{});
 loop(); assert(server.starts==5);
 for(int i=0;i<5;++i)loop(); assert(server.starts==5);
 std::cout<<"Actual Wi-Fi lifecycle: deferred GotIP, AP start/stop, SDK-save ordering, reconnect and stable-loop tests passed\n";
}
'''
cpp = (prefix + source[globals_start:globals_end] + source[ap_start:ap_end]
       + "void initializeNetwork() {\n" + source[network_start:network_end] + "\n}\n"
       + source[loop_start:] + tests)
with tempfile.TemporaryDirectory(prefix="agent-screen-wifi-test-") as temp:
    work = Path(temp)
    (work / "test.cpp").write_text(cpp)
    subprocess.run(["c++", "-std=c++11", "-I", str(root / "src"), "-o", str(work / "test"), str(work / "test.cpp")], check=True)
    subprocess.run([str(work / "test")], check=True)
