"""Validate actual ASW/ASB1 upload and local playback with a native display and clock."""
import argparse
from pathlib import Path
import subprocess
import tempfile

from test_standby_clock import PREFIX, section

ROOT = Path(__file__).resolve().parent
TESTS = r'''
bool failNextTransitionAllocation=false;
unsigned transitionAllocationCalls=0;
size_t transitionAllocationSize=0;
void *operator new[](std::size_t size,const std::nothrow_t &) noexcept {
  ++transitionAllocationCalls;transitionAllocationSize=size;
  if(failNextTransitionAllocation){failNextTransitionAllocation=false;return nullptr;}
  try{return ::operator new[](size);}catch(...){return nullptr;}
}
std::vector<uint8_t> transitionPacket() {
  std::vector<uint8_t> bytes={'A','S','W','1',0,240,0,240};
  for(unsigned x=0;x<240;++x) {
    uint16_t top=x%2?0xF800:0x07E0,bottom=x%3?0xFFFF:0xFFE0;
    bytes.insert(bytes.end(),{0,6,60,uint8_t(top>>8),uint8_t(top),180,uint8_t(bottom>>8),uint8_t(bottom)});
  }
  return bytes;
}
std::vector<uint8_t> indexedPacket() {
  // FFE0 remains a raw escape; all other pixels use the three-entry palette.
  std::vector<uint8_t> bytes={'A','S','W','2',0,240,0,240,0,3,0xF8,0,7,0xE0,0xFF,0xFF};
  for(unsigned x=0;x<240;++x) {
    bytes.insert(bytes.end(),{0,uint8_t(x%3?4:6),60,uint8_t(x%2?0:1),180});
    if(x%3)bytes.push_back(2);
    else bytes.insert(bytes.end(),{255,0xFF,0xE0});
  }
  return bytes;
}
struct Bits {
  std::vector<uint8_t> bytes;
  size_t count=0;
  void put(unsigned value,unsigned width) {
    for(unsigned i=width;i>0;--i) {
      if(count%8==0)bytes.push_back(0);
      bytes.back()|=((value>>(i-1))&1)<<(7-count%8);++count;
    }
  }
  void run(unsigned length,unsigned index=0,unsigned raw=0) {
    if(length<=15)put(length-1,4);else{put(15,4);put(length,8);}
    if(index==0)put(0,1);
    else if(index<=16){put(2,2);put(index-1,4);}
    else{put(3,2);put(index,8);if(index==255)put(raw,16);}
  }
};
std::vector<uint8_t> packedPacket() {
  std::vector<uint8_t> bytes={'A','S','W','3',0,240,0,240,0,3,0xF8,0,7,0xE0,0xFF,0xFF};
  for(unsigned x=0;x<240;++x) {
    Bits column;column.run(60,x%2?0:1);column.run(180,x%3?2:255,0xFFE0);
    bytes.push_back(column.bytes.size()>>8);bytes.push_back(column.bytes.size());
    bytes.insert(bytes.end(),column.bytes.begin(),column.bytes.end());
  }
  return bytes;
}
std::vector<uint8_t> packedColumns(const std::vector<uint8_t> &column,unsigned paletteCount=1) {
  std::vector<uint8_t> bytes={'A','S','W','3',0,240,0,240,uint8_t(paletteCount>>8),uint8_t(paletteCount)};
  for(unsigned i=0;i<paletteCount;++i)bytes.insert(bytes.end(),{uint8_t(i>>8),uint8_t(i)});
  for(unsigned x=0;x<240;++x) {
    bytes.push_back(column.size()>>8);bytes.push_back(column.size());
    bytes.insert(bytes.end(),column.begin(),column.end());
  }
  return bytes;
}
uint16_t targetPixel(unsigned x,unsigned y) {
  return y<60?(x%2?0xF800:0x07E0):(x%3?0xFFFF:0xFFE0);
}
void resetState(bool needs=false) {
  preparedTransition.abort();transitionFinished=false;transitionAuthorized=false;
  server=Server{};server.headers["X-AgentScreen-Key"]=AUTH_KEY;
  server.headers["X-AgentScreen-Transition"]="from-right";
  display=Display{};std::fill(display.pixels.begin(),display.pixels.end(),0x001F);display.seedVisible();
  now=1000;requestExpired=false;requestStarted=0;lastHeartbeat=500;
  lastFrame=400;frameId=9;haveHeartbeat=true;needsFrame=needs;
  offlineDrawn=false;fallbackActive=false;standbyActive=false;clockDrawn=false;setupAp=false;
  recordSnapshots=false;snapshots.clear();
  ESP=FakeESP{};transitionAllocationCalls=0;transitionAllocationSize=0;
  simulatedColumnMicros=0;simulatedMicrosRemainder=0;recordDraws=false;drawSnapshots.clear();
}
void upload(const std::vector<uint8_t> &bytes,size_t chunk=7,bool aborted=false) {
  auto original=display.pixels, originalGram=display.gram;bool originalNeeds=needsFrame;
  unsigned originalWindows=display.windows, originalRegisters=display.registerWrites;
  unsigned originalOrigin=display.scrollOrigin();
  server.currentUpload.status=UPLOAD_FILE_START;uploadPreparedTransition();
  for(size_t at=0;at<bytes.size();at+=chunk) {
    server.currentUpload.status=UPLOAD_FILE_WRITE;
    server.currentUpload.buf=const_cast<uint8_t *>(bytes.data()+at);
    server.currentUpload.currentSize=std::min(chunk,bytes.size()-at);
    uploadPreparedTransition();
    assert(display.pixels==original && needsFrame==originalNeeds);
  }
  server.currentUpload.status=aborted?UPLOAD_FILE_ABORTED:UPLOAD_FILE_END;
  uploadPreparedTransition();
  assert(display.pixels==original && display.gram==originalGram && needsFrame==originalNeeds);
  assert(display.windows==originalWindows && display.registerWrites==originalRegisters && display.scrollOrigin()==originalOrigin);
}
void exactTarget() {
  for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
    assert(display.pixels[y*240+x]==targetPixel(x,y));
  assert(display.writes==0 && !preparedTransition.allocated());
}
void invalid(const std::vector<uint8_t> &bytes,bool needs=false) {
  resetState(needs);auto original=display.pixels;upload(bytes);
  acceptTransition();
  assert(server.code==400 && display.pixels==original && needsFrame==needs);
  assert(frameId==9 && lastFrame==400 && lastHeartbeat==500 && haveHeartbeat);
  assert(!preparedTransition.ready() && !preparedTransition.allocated() && display.windows==0);
}
std::vector<uint8_t> asr(uint16_t x,uint16_t y,uint16_t width,uint16_t height,uint16_t color) {
  std::vector<uint8_t> bytes={'A','S','R','2'};
  for(uint16_t word:{x,y,width,height,uint16_t(width*height),color}) {
    bytes.push_back(word>>8);bytes.push_back(word);
  }
  return bytes;
}
void ordinaryFrame(const std::vector<uint8_t> &bytes) {
  frame=FrameParser{};
  display.startWrite();
  for(size_t i=0;i<bytes.size();++i)consumeFrame(&bytes[i],1);
  display.endWrite();
  assert(frame.valid && !frame.runBytes && frame.pixels==frame.expectedPixels);
}
std::vector<uint8_t> bundle(const std::vector<uint8_t> &old,const std::vector<uint8_t> &next) {
  std::vector<uint8_t> bytes={'A','S','B','1',uint8_t(old.size()>>8),uint8_t(old.size()),
    uint8_t(next.size()>>8),uint8_t(next.size())};
  bytes.insert(bytes.end(),old.begin(),old.end());bytes.insert(bytes.end(),next.begin(),next.end());
  return bytes;
}
uint16_t sourcePixel(unsigned x,unsigned y) {
  return uint16_t(((x+3)%31)<<11)|(y<47?0x0010:y<171?0x03C0:0x07FF);
}
std::vector<uint8_t> sourcePacket(unsigned format) {
  std::vector<uint8_t> bytes={'A','S','W',uint8_t('0'+format),0,240,0,240};
  if(format!=1)bytes.insert(bytes.end(),{0,1,0x18,0x10});
  for(unsigned x=0;x<240;++x) {
    std::vector<uint8_t> column;Bits bits;
    unsigned y=0;
    for(unsigned run:{47,124,69}) {
      uint16_t color=sourcePixel(x,y);y+=run;
      if(format==3)bits.run(run,255,color);
      else {
        column.push_back(run);if(format==2)column.push_back(255);
        column.push_back(color>>8);column.push_back(color);
      }
    }
    if(format==3)column=bits.bytes;
    bytes.push_back(column.size()>>8);bytes.push_back(column.size());
    bytes.insert(bytes.end(),column.begin(),column.end());
  }
  return bytes;
}
void seedSource() {
  for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
    display.pixels[y*240+x]=sourcePixel(x,y);
  display.seedVisible();
}
std::vector<uint16_t> scaledSource(unsigned size) {
  std::vector<uint16_t> pixels(240*240,sourcePixel(0,0));
  unsigned margin=(240-size)/2;
  for(unsigned y=0;y<size;++y)for(unsigned x=0;x<size;++x) {
    unsigned sx=((2*x+1)*240)/(2*size),sy=((2*y+1)*240)/(2*size);
    pixels[(y+margin)*240+x+margin]=sourcePixel(sx,sy);
  }
  return pixels;
}
std::vector<uint8_t> sizedIndexedPacket(size_t length) {
  assert(length>=972 && length<=16384 && length%2==0);
  std::vector<uint8_t> bytes={'A','S','W','2',0,240,0,240,0,1,0,0};
  size_t extraRuns=(length-972)/2;
  for(unsigned x=0;x<240;++x) {
    unsigned runs=1+std::min<size_t>(239,extraRuns);extraRuns-=runs-1;
    bytes.push_back((2*runs)>>8);bytes.push_back(2*runs);
    for(unsigned run=0;run<runs;++run)bytes.insert(bytes.end(),{uint8_t(run+1==runs?241-runs:1),0});
  }
  assert(!extraRuns && bytes.size()==length);return bytes;
}
void rejectBundle(const std::vector<uint8_t> &bytes,int status=400,bool aborted=false) {
  auto original=display.pixels,gram=display.gram;
  bool needed=needsFrame,heartbeat=haveHeartbeat,fallback=fallbackActive,standby=standbyActive,clock=clockDrawn;
  uint32_t id=frameId,frameAt=lastFrame,heartbeatAt=lastHeartbeat;
  unsigned windows=display.windows,registers=display.registerWrites;
  upload(bytes,13,aborted);acceptTransition();
  assert(server.code==status && display.pixels==original && display.gram==gram);
  assert(display.windows==windows && display.registerWrites==registers && display.scrollOrigin()==0);
  assert(needsFrame==needed && haveHeartbeat==heartbeat && fallbackActive==fallback && standbyActive==standby && clockDrawn==clock);
  assert(frameId==id && lastFrame==frameAt && lastHeartbeat==heartbeatAt);
  assert(!preparedTransition.allocated() && !preparedTransition.ready());
}
size_t jsonUnsigned(const std::string &body,const char *name) {
  const std::string key=std::string("\"")+name+"\":";
  size_t at=body.find(key);assert(at!=std::string::npos);at+=key.size();
  assert(at<body.size() && body[at]>='0' && body[at]<='9');
  size_t value=0;
  while(at<body.size() && body[at]>='0' && body[at]<='9')value=value*10+body[at++]-'0';
  assert(at<body.size() && (body[at]==',' || body[at]=='}'));return value;
}
void testBundleLimits() {
  PreparedTransition fresh;
  assert(fresh.lastBundleLimitBytes()==0 && fresh.deviceShrinkMaxBytes()==24576);
  fresh.abort();assert(fresh.lastBundleLimitBytes()==0 && fresh.deviceShrinkMaxBytes()==24576);
  auto packet=bundle(sourcePacket(3),packedPacket());const size_t payload=packet.size()-8;
  // Exact-sized successful admission reports the current sample, not a fixed
  // 24KB capability. An actual zero sample is distinct from no sample yet.
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  ESP.freeHeap=payload+6144+32;ESP.maxBlock=payload+32;
  upload(packet);assert(preparedTransition.ready());
  assert(preparedTransition.lastBundleLimitBytes()==packet.size());
  assert(preparedTransition.deviceShrinkMaxBytes()==packet.size());
  preparedTransition.abort();assert(preparedTransition.lastBundleLimitBytes()==packet.size());
  // Heap and contiguous-space admission use the WRITE callback's eighth header
  // byte. Earlier ample status-time heap and later recovered heap cannot hide
  // the lower budget that actually rejected this request.
  for(bool lowHeap:{true,false}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
    const size_t previous=preparedTransition.lastBundleLimitBytes(),limit=packet.size()-1;
    const auto original=display.pixels;
    server.currentUpload.status=UPLOAD_FILE_START;uploadPreparedTransition();
    server.currentUpload.status=UPLOAD_FILE_WRITE;server.currentUpload.buf=packet.data();
    server.currentUpload.currentSize=7;uploadPreparedTransition();
    assert(preparedTransition.lastBundleLimitBytes()==previous && transitionAllocationCalls==0);
    if(lowHeap)ESP.freeHeap=payload-1+6144+32;else ESP.maxBlock=payload-1+32;
    server.currentUpload.buf=packet.data()+7;server.currentUpload.currentSize=1;uploadPreparedTransition();
    assert(preparedTransition.lastBundleLimitBytes()==limit && transitionAllocationCalls==0);
    ESP=FakeESP{};
    server.currentUpload.buf=packet.data()+8;server.currentUpload.currentSize=payload;uploadPreparedTransition();
    server.currentUpload.status=UPLOAD_FILE_END;uploadPreparedTransition();acceptTransition();
    assert(server.code==503 && jsonUnsigned(server.body,"device_shrink_max_bytes")==limit && limit<packet.size());
    assert(display.pixels==original && display.windows==0 && frameId==9 && !needsFrame);
    assert(lastHeartbeat==500 && lastFrame==400 && !preparedTransition.allocated());
    preparedTransition.abort();
    assert(preparedTransition.lastBundleLimitBytes()==limit && preparedTransition.deviceShrinkMaxBytes()==limit);
  }
  struct BudgetCase{size_t heap,block,limit;};
  for(const auto &budget:std::vector<BudgetCase>{{0,65536,0},{6175,65536,0},{6191,65536,0},
      {6192,65536,24},{65536,0,0},{65536,31,0},{65536,47,0},{65536,48,24}}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    ESP.freeHeap=budget.heap;ESP.maxBlock=budget.block;rejectBundle(packet,503);
    assert(jsonUnsigned(server.body,"device_shrink_max_bytes")==budget.limit && budget.limit<packet.size());
    assert(preparedTransition.lastBundleLimitBytes()==budget.limit && preparedTransition.deviceShrinkMaxBytes()==budget.limit);
    assert(transitionAllocationCalls==0);
  }
  // Sufficient arithmetic room does not guarantee malloc success: advertise
  // zero when the single allocation itself fails, including after cleanup.
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
  failNextTransitionAllocation=true;rejectBundle(packet,503);
  assert(transitionAllocationCalls==1 && jsonUnsigned(server.body,"device_shrink_max_bytes")==0);
  assert(preparedTransition.lastBundleLimitBytes()==0 && preparedTransition.deviceShrinkMaxBytes()==0);
  preparedTransition.abort();assert(preparedTransition.deviceShrinkMaxBytes()==0);
  // Later receive-time recovery replaces the remembered zero. SIZE_MAX also
  // proves saturation occurs before +8, so the wire limit cannot wrap around.
  for(size_t heap:{size_t(65536),SIZE_MAX}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    ESP.freeHeap=ESP.maxBlock=heap;upload(packet);
    assert(preparedTransition.ready() && preparedTransition.lastBundleLimitBytes()==24576);
    assert(preparedTransition.deviceShrinkMaxBytes()==24576);
    server.currentUpload.status=UPLOAD_FILE_ABORTED;uploadPreparedTransition();
    assert(!preparedTransition.allocated() && preparedTransition.lastBundleLimitBytes()==24576);
    assert(preparedTransition.deviceShrinkMaxBytes()==24576);
  }
  // A later payload-validation rejection still preserves that request's budget.
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  const size_t smallerLimit=packet.size()+100;ESP.freeHeap=smallerLimit-8+6144+32;
  auto corrupt=packet;corrupt.back()|=1;rejectBundle(corrupt);
  assert(preparedTransition.lastBundleLimitBytes()==smallerLimit && preparedTransition.deviceShrinkMaxBytes()==smallerLimit);
  resetState();
}
void testBundles() {
  auto old=sourcePacket(3),target=packedPacket(),packet=bundle(old,target);
  // Single-pixel RLE spans can disappear entirely under nearest sampling.
  // Verify every vertical rounding boundary independently of the span mapper.
  std::vector<uint8_t> fine={'A','S','W','2',0,240,0,240,0,2,0,0,0xFF,0xFF};
  for(unsigned x=0;x<240;++x) {
    unsigned runs=x==0?240:1;fine.push_back((runs*2)>>8);fine.push_back(runs*2);
    for(unsigned y=0;y<runs;++y)fine.insert(fine.end(),{uint8_t(runs==1?240:1),uint8_t(y%2)});
  }
  PreparedPage finePage;assert(finePage.validate(fine.data(),fine.size()));
  for(unsigned size:{240,238,236,230,224,214,204}) {
    Display sampled;finePage.drawScaled(sampled,size,[]{});unsigned margin=(240-size)/2;
    for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x) {
      uint16_t expected=0;
      if(x>=margin && x<margin+size && y>=margin && y<margin+size) {
        unsigned sx=((2*(x-margin)+1)*240)/(2*size),sy=((2*(y-margin)+1)*240)/(2*size);
        if(sx==0 && sy%2)expected=0xFFFF;
      }
      assert(sampled.pixels[y*240+x]==expected);
    }
  }
  // The fixed header is buffered without allocating a legacy 16KB cache.
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  server.currentUpload.status=UPLOAD_FILE_START;uploadPreparedTransition();
  assert(!preparedTransition.allocated() && transitionAllocationCalls==0);
  for(size_t at=0;at<8;++at) {
    server.currentUpload.status=UPLOAD_FILE_WRITE;server.currentUpload.buf=&packet[at];
    server.currentUpload.currentSize=1;uploadPreparedTransition();
    assert(display.windows==0 && transitionAllocationCalls==(at==7?1u:0u));
  }
  assert(transitionAllocationSize==old.size()+target.size());
  server.currentUpload.status=UPLOAD_FILE_ABORTED;uploadPreparedTransition();
  assert(!preparedTransition.allocated());
  // Both inner images retain ASW1/2/3 compatibility and split-safe validation.
  std::vector<std::vector<uint8_t>> targets={transitionPacket(),indexedPacket(),target};
  for(unsigned format=1;format<=3;++format)for(unsigned targetFormat=0;targetFormat<3;++targetFormat) {
    resetState();seedSource();server.headers["X-AgentScreen-Transition"]=format%2?"shrink-from-right":"shrink-from-left";
    auto source=sourcePacket(format),bytes=bundle(source,targets[targetFormat]);
    upload(bytes,format==targetFormat+1?1:13);assert(preparedTransition.ready());
    assert(transitionAllocationCalls==1 && transitionAllocationSize==source.size()+targets[targetFormat].size());
    uint32_t started=now;acceptTransition();
    assert(server.code==200 && frameId==10 && !needsFrame && lastFrame==now && lastHeartbeat==now);
    assert(uint32_t(now-started)>=580 && uint32_t(now-started)<700);
    assert(display.registerWrites==0 && display.scrollOrigin()==0);exactTarget();
  }
  // Complete frame snapshots prove the old picture is centered and sampled
  // locally; the final 204px frame is mandatory even when rendering is slow.
  for(const char *direction:{"shrink-from-right","shrink-from-left"}) {
    for(unsigned columnMicros:{0,300,1000}) {
      resetState();seedSource();server.headers["X-AgentScreen-Transition"]=direction;
      upload(packet,7);assert(preparedTransition.ready());
      simulatedColumnMicros=columnMicros;recordDraws=true;
      uint32_t started=now;
      preparedTransition.play(display,[]{return now;},[]{yield();});
      recordDraws=false;simulatedColumnMicros=0;
      unsigned exits=preparedTransition.exitFrames();
      assert(exits>=2 && exits<=6 && preparedTransition.exitMillis()>=220);
      assert(preparedTransition.wipeMillis()>=360);
      assert(uint32_t(now-started)>=preparedTransition.exitMillis()+preparedTransition.wipeMillis());
      assert(drawSnapshots.size()>=exits);
      std::vector<unsigned> observedSizes;
      for(const auto &sample:drawSnapshots) {
        for(unsigned size:{238,236,230,224,214,204})
          if(sample.second==scaledSource(size))observedSizes.push_back(size);
      }
      assert(observedSizes.size()==exits && observedSizes.front()==238 && observedSizes.back()==204);
      for(size_t i=1;i<observedSizes.size();++i)assert(observedSizes[i]<observedSizes[i-1]);
      if(!columnMicros)assert(exits==6 && observedSizes==std::vector<unsigned>({238,236,230,224,214,204}));
      else assert(exits<6);
      if(columnMicros==1000)assert(exits==2);
      assert(display.scrollOrigin()==0 && display.registerWrites==0);
      for(size_t i=240*240;i<display.gram.size();++i)assert(display.gram[i]==0);
      preparedTransition.abort();exactTarget();
    }
  }
  // Header bounds and every partial header/inner frame stay wholly invisible.
  for(size_t length:std::vector<size_t>{0,1,3,4,5,6,7,8,9,8+old.size()-1,8+old.size(),packet.size()-1}) {
    resetState();seedSource();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    rejectBundle(std::vector<uint8_t>(packet.begin(),packet.begin()+length));
  }
  for(unsigned field:{4,6})for(unsigned value:{0,1,16385,65535}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
    auto bad=packet;bad[field]=value>>8;bad[field+1]=value;rejectBundle(bad);
  }
  for(size_t at:std::vector<size_t>{0,3,8,11,12,13,8+old.size(),11+old.size()}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    auto bad=packet;bad[at]^=1;rejectBundle(bad);
  }
  for(bool corruptOld:{false,true}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
    auto bad=packet;bad[corruptOld?8+old.size()-1:packet.size()-1]|=1;rejectBundle(bad);
  }
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  auto trailing=packet;trailing.push_back(0);rejectBundle(trailing);
  // Exact bundle capacity is admitted only with both heap and contiguous room.
  auto maximum=bundle(sizedIndexedPacket(16384),sizedIndexedPacket(8184));
  assert(maximum.size()==24576);
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  ESP.freeHeap=24568+6144+32;ESP.maxBlock=24568+32;
  upload(maximum,2048);assert(preparedTransition.ready() && transitionAllocationCalls==1 && transitionAllocationSize==24568);
  preparedTransition.abort();
  for(unsigned shortage:{0,1}) {
    resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
    if(shortage==0)ESP.freeHeap=old.size()+target.size()+6144+31;
    else ESP.maxBlock=old.size()+target.size()+31;
    rejectBundle(packet,503);assert(transitionAllocationCalls==0);
  }
  resetState();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
  auto tooLarge=maximum;tooLarge[6]=0x1F;tooLarge[7]=0xF9;tooLarge.push_back(0);
  rejectBundle(tooLarge);assert(transitionAllocationCalls==0);
  for(unsigned failure=0;failure<4;++failure) {
    resetState();seedSource();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    if(failure==0)server.headers["X-AgentScreen-Key"]="bad";
    if(failure==1)server.currentUpload.name="other";
    if(failure==3)failNextTransitionAllocation=true;
    rejectBundle(packet,failure==0?401:failure==3?503:400,failure==2);
  }
  // Shrink is never permitted to replace a stale/offline source picture.
  for(unsigned unavailable=0;unavailable<6;++unavailable) {
    resetState();seedSource();server.headers["X-AgentScreen-Transition"]="shrink-from-left";
    if(unavailable==0)needsFrame=true;
    if(unavailable==1)fallbackActive=true;
    if(unavailable==2)standbyActive=true;
    if(unavailable==3)clockDrawn=true;
    if(unavailable==4)offlineDrawn=true;
    if(unavailable==5)setupAp=true;
    rejectBundle(packet,409);
  }
  for(uint32_t started:{0xFFFFFF00u,0xFFFFFFF0u}) {
    resetState();seedSource();server.headers["X-AgentScreen-Transition"]="shrink-from-right";
    upload(packet);now=started;acceptTransition();
    assert(server.code==200 && uint32_t(now-started)>=580 && uint32_t(now-started)<700);exactTarget();
  }
  // Existing directions cannot accidentally reinterpret a two-page bundle.
  for(const char *direction:{"from-left","from-right","static","shrink-left","SHRINK-FROM-LEFT","shrink-from-right "}) {
    resetState();server.headers["X-AgentScreen-Transition"]=direction;rejectBundle(packet);
  }
}
void previewBundle(const char *directory,const char *path,const char *expectedPath=nullptr) {
  std::ifstream input(path,std::ios::binary);
  std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(input)),std::istreambuf_iterator<char>());
  assert(bytes.size()>=8 && bytes.size()<=24576 && !memcmp(bytes.data(),"ASB1",4));
  size_t oldLength=(unsigned(bytes[4])<<8)|bytes[5],nextLength=(unsigned(bytes[6])<<8)|bytes[7];
  assert(bytes.size()==8+oldLength+nextLength);
  PreparedPage source,target;
  assert(source.validate(bytes.data()+8,oldLength));
  assert(target.validate(bytes.data()+8+oldLength,nextLength));
  Display oldDisplay,targetDisplay;
  source.drawScaled(oldDisplay,240,[]{});target.drawScaled(targetDisplay,240,[]{});
  if(expectedPath) {
    std::ifstream expectedInput(expectedPath,std::ios::binary);
    std::vector<uint8_t> expected((std::istreambuf_iterator<char>(expectedInput)),std::istreambuf_iterator<char>());
    assert(expected.size()==240*240*2);
    for(size_t i=0;i<targetDisplay.pixels.size();++i)
      assert(targetDisplay.pixels[i]==(unsigned(expected[2*i])<<8|expected[2*i+1]));
  }
  for(const char *direction:{"from-right","from-left"}) {
    resetState();display.pixels=oldDisplay.pixels;display.seedVisible();
    server.headers["X-AgentScreen-Transition"]=std::string("shrink-")+direction;
    upload(bytes,512);assert(preparedTransition.ready());
    snapshotStarted=now;recordSnapshots=recordDraws=true;acceptTransition();recordSnapshots=recordDraws=false;
    assert(server.code==200 && display.pixels==targetDisplay.pixels && !preparedTransition.allocated());
    assert(preparedTransition.exitFrames()==6 && drawSnapshots.size()>=6);
    std::cout<<direction<<": production_bundle_bytes="<<bytes.size()<<", exit_frames="
      <<unsigned(preparedTransition.exitFrames())<<", exit_ms="<<preparedTransition.exitMillis()
      <<", wipe_ms="<<preparedTransition.wipeMillis()<<"\n";
    unsigned index=0;
    for(const auto &sample:snapshots) {
      display.pixels=sample.second;
      std::string filename=std::string(directory)+"/"+direction+"-"+std::to_string(index++)+".ppm";
      display.save(filename.c_str());
    }
    for(unsigned frame=0;frame<6;++frame) {
      const unsigned size=std::vector<unsigned>({238,236,230,224,214,204})[frame],margin=(240-size)/2;
      const auto &pixels=drawSnapshots[frame].second;
      for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x) {
        uint16_t expected=oldDisplay.pixels[0];
        if(x>=margin && x<margin+size && y>=margin && y<margin+size) {
          unsigned sx=((2*(x-margin)+1)*240)/(2*size),sy=((2*(y-margin)+1)*240)/(2*size);
          expected=oldDisplay.pixels[sy*240+sx];
        }
        assert(pixels[y*240+x]==expected);
      }
      display.pixels=pixels;
      std::string filename=std::string(directory)+"/exit-"+direction+"-"+std::to_string(frame)+".ppm";
      display.save(filename.c_str());
    }
  }
}
int main(int argc,char **argv) {
  testBundleLimits();
  testBundles();
  if((argc==4 || argc==5) && std::string(argv[2])=="bundle")
    previewBundle(argv[1],argv[3],argc==5?argv[4]:nullptr);
  // Independent positions make the easing visibly different from linear;
  // monotonicity and timer saturation hold across every millisecond.
  uint16_t previousPosition=0;
  for(uint32_t ms=0;ms<=360;++ms) {
    uint16_t position=PreparedTransition::revealedColumns(ms);
    assert(position>=previousPosition && position<=240);previousPosition=position;
  }
  assert(PreparedTransition::revealedColumns(0)==0);
  assert(PreparedTransition::revealedColumns(72)==117);
  assert(PreparedTransition::revealedColumns(180)==210);
  assert(PreparedTransition::revealedColumns(288)==238);
  assert(PreparedTransition::revealedColumns(360)==240);
  assert(PreparedTransition::revealedColumns(UINT32_MAX)==240);
  resetState();
  auto untouched=display.pixels;
  display.initializeScroll();
  assert(display.registerWrites==2 && display.scrollOrigin()==0 && display.pixels==untouched);
  auto bytes=transitionPacket();
  auto indexed=indexedPacket();
  auto packed=packedPacket();
  // Every header/length/run split has identical validation and complete output.
  for(size_t chunk:{1,2,3,4,5,7,8,9,12,13,512,2048}) {
    resetState(true);upload(bytes,chunk);assert(preparedTransition.ready());
    uint32_t started=now;acceptTransition();
    assert(server.code==200 && frameId==10 && !needsFrame && lastFrame==now && lastHeartbeat==now);
    assert(uint32_t(now-started)>=360 && uint32_t(now-started)<=370);
    exactTarget();
    resetState(true);upload(packed,chunk);assert(preparedTransition.ready());
    started=now;acceptTransition();
    assert(server.code==200 && frameId==10 && !needsFrame && uint32_t(now-started)>=360);
    exactTarget();
    resetState(true);upload(indexed,chunk);assert(preparedTransition.ready());
    started=now;acceptTransition();
    assert(server.code==200 && frameId==10 && !needsFrame && uint32_t(now-started)>=360);
    exactTarget();
  }
  // Static ASW pages use the same complete-before-draw callback and exact
  // pixels, but have no animation-clock reads, highlight or timed waiting.
  for(const auto &data:std::vector<std::vector<uint8_t>>{bytes,indexed,packed}) {
    for(size_t chunk:{1,3,7,2048}) {
      resetState(true);server.headers["X-AgentScreen-Transition"]="static";
      upload(data,chunk);assert(preparedTransition.ready());
      uint32_t started=now;acceptTransition();
      assert(server.code==200 && frameId==10 && !needsFrame && lastFrame==now && lastHeartbeat==now);
      assert(now-started==15); // Only the fake clock's 15 cooperative yield ticks.
      assert(display.windows==240 && display.registerWrites==0 && display.scrollOrigin()==0);
      exactTarget();
    }
  }
  resetState();server.headers["X-AgentScreen-Transition"]="static";upload(packed);
  unsigned clockReads=0,yields=0;uint32_t frozen=now;
  preparedTransition.play(display,[&]{++clockReads;return now;},[&]{++yields;});
  assert(clockReads==0 && yields==15 && now==frozen && display.windows==240);
  preparedTransition.abort();exactTarget();
  for(unsigned failure=0;failure<4;++failure) {
    resetState(true);server.headers["X-AgentScreen-Transition"]="static";
    auto original=display.pixels,rawOriginal=display.gram;
    auto rejected=packed;
    if(failure==0)rejected.pop_back();
    if(failure==1)server.headers["X-AgentScreen-Key"]="bad";
    if(failure==3)failNextTransitionAllocation=true;
    upload(rejected,3,failure==2);acceptTransition();
    assert(server.code==(failure==1?401:failure==3?503:400));
    assert(display.pixels==original && display.gram==rawOriginal && display.windows==0 && display.registerWrites==0);
    assert(needsFrame && frameId==9 && lastFrame==400 && lastHeartbeat==500 && !preparedTransition.allocated());
  }
  // Full valid reception is still invisible; both directions use the local clock.
  for(const char *direction:{"from-right","from-left"}) {
    resetState();server.headers["X-AgentScreen-Transition"]=direction;upload(packed);
    snapshotStarted=now;recordSnapshots=true;acceptTransition();recordSnapshots=false;
    assert(server.code==200 && snapshots.size()==37);exactTarget();
    assert(display.scrollOrigin()==0 && display.origin==0 && display.registerWrites==0);
    assert(snapshots.front().first==1 && snapshots.back().first==361);
    for(auto color:snapshots.front().second)assert(color==0x001F);
    bool right=std::string(direction)=="from-right";
    for(const auto &sample:snapshots) {
      unsigned at=sample.first-1;
      const auto &pixels=sample.second;
      bool entering=at>=8;
      unsigned position=entering?PreparedTransition::revealedColumns((at/8)*8):0;
      for(unsigned advance=0;advance<240;++advance) {
        unsigned x=right?239-advance:advance;
        for(unsigned y=0;y<240;++y) {
          if(advance<position)assert(pixels[y*240+x]==targetPixel(x,y));
          else if(!entering || advance>=position+5)
            assert(pixels[y*240+x]==0x001F);
        }
      }
    }
    for(size_t i=1;i<snapshots.size();++i) {
      assert(snapshots[i].first-snapshots[i-1].first==10);
      for(unsigned x=0;x<240;++x) {
        if(snapshots[i-1].second[x]==targetPixel(x,0))assert(snapshots[i].second[x]==targetPixel(x,0));
      }
    }
    if(argc==2) {
      unsigned index=0;
      for(const auto &snapshot:snapshots) {
        display.pixels=snapshot.second;
        std::string path=std::string(argv[1])+"/"+direction+"-"+std::to_string(index++)+".ppm";
        display.save(path.c_str());
      }
    }
  }
  if(argc==6 || argc==7) {
    auto read=[](const char *path){std::ifstream input(path,std::ios::binary);
      return std::vector<uint8_t>((std::istreambuf_iterator<char>(input)),std::istreambuf_iterator<char>());};
    auto old=read(argv[2]),next=read(argv[3]),oldPacket=read(argv[4]),nextPacket=read(argv[5]);
    assert(old.size()==240*240*2 && next.size()==old.size());
    bool shrink=argc==7;
    for(bool right:{true,false}) {
      const char *direction=right?"from-right":"from-left";
      resetState();server.headers["X-AgentScreen-Transition"]=shrink?std::string("shrink-")+direction:direction;
      const auto &before=right?old:next;const auto &after=right?next:old;
      for(size_t i=0;i<display.pixels.size();++i)display.pixels[i]=uint16_t(before[2*i])<<8|before[2*i+1];
      display.seedVisible();
      auto payload=shrink?bundle(right?oldPacket:nextPacket,right?nextPacket:oldPacket):(right?nextPacket:oldPacket);
      upload(payload,512);assert(preparedTransition.ready());
      snapshotStarted=now;recordSnapshots=true;acceptTransition();recordSnapshots=false;
      assert(server.code==200 && !preparedTransition.allocated());
      if(shrink)std::cout<<direction<<": exit_frames="<<unsigned(preparedTransition.exitFrames())
        <<", exit_ms="<<preparedTransition.exitMillis()<<", wipe_ms="<<preparedTransition.wipeMillis()<<"\n";
      for(size_t i=0;i<display.pixels.size();++i)assert(display.pixels[i]==(uint16_t(after[2*i])<<8|after[2*i+1]));
      unsigned index=0;
      for(const auto &snapshot:snapshots) {
        display.pixels=snapshot.second;
        std::string path=std::string(argv[1])+"/"+direction+"-"+std::to_string(index++)+".ppm";
        display.save(path.c_str());
      }
    }
  }
  // Repeated prepared pages never scroll or touch hidden GRAM. Ordinary
  // full/dirty frames, clock and weather retain their existing coordinates.
  resetState();
  for(unsigned round=0;round<42;++round) {
    server.headers["X-AgentScreen-Transition"]=round%2?"from-left":"from-right";
    upload(round%3==0?bytes:round%3==1?indexed:packed,13);acceptTransition();exactTarget();
    assert(display.scrollOrigin()==0 && display.registerWrites==0);
    for(size_t i=240*240;i<display.gram.size();++i)assert(display.gram[i]==0);
    auto before=display.pixels, rawBefore=display.gram;
    unsigned originBefore=display.scrollOrigin(),registersBefore=display.registerWrites;
    auto malformed=packed;malformed.back()|=1; // Nonzero ASW3 tail padding.
    upload(malformed);acceptTransition();
    assert(server.code==400 && display.pixels==before && display.gram==rawBefore);
    assert(display.scrollOrigin()==originBefore && display.registerWrites==registersBefore);
    ordinaryFrame(asr(0,0,240,240,0x1234));
    for(auto pixel:display.pixels)assert(pixel==0x1234);
    ordinaryFrame(asr(17,19,101,211,0xCAFE));
    for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
      assert(display.pixels[y*240+x]==(x>=17&&x<118&&y>=19&&y<230?0xCAFE:0x1234));
    Display expected;
    drawStandbyDisplay(expected,true,29906639);
    drawStandbyDisplay(display,true,29906639);
    assert(display.pixels==expected.pixels && display.scrollOrigin()==originBefore);
    auto weather=asr(0,152,240,88,0xF800);
    standbyWeather.begin(7);standbyWeather.consume(weather.data(),weather.size());
    assert(standbyWeather.finish());
    standbyWeather.draw(display);standbyWeather.draw(expected);
    assert(display.pixels==expected.pixels && display.writes==0);
    drawOffline();
    for(auto pixel:display.pixels)assert(pixel==0);
    // A complete prepared page is permitted to restore from needs_frame.
  }
  // Splits at non-16-aligned origins and split positions inside one RLE run.
  for(unsigned origin:{1,15,79,80,81,159,239,240,303,319}) {
    resetState();display.scrollDownBy(320-origin);
    display.fillScreen(0x0001);
    ordinaryFrame(asr(3,7,234,231,0xBEEF));
    for(unsigned y=0;y<240;++y)for(unsigned x=0;x<240;++x)
      assert(display.pixels[y*240+x]==(x>=3&&x<237&&y>=7&&y<238?0xBEEF:1));
  }
  // Bad geometry/magic, truncated length/run/columns and trailing bytes never draw.
  for(size_t index:{0,3,4,5,6,7}){auto bad=bytes;bad[index]^=1;invalid(bad);}
  for(size_t length:std::vector<size_t>{0,1,7,8,9,10,11,12,bytes.size()-1})
    invalid(std::vector<uint8_t>(bytes.begin(),bytes.begin()+length),true);
  auto bad=bytes;bad.push_back(0);invalid(bad);
  for(uint16_t length:{0,1,2,4,719,721,65535}) {
    bad=bytes;bad[8]=length>>8;bad[9]=length;invalid(bad);
  }
  for(uint8_t run:{0,59,61,241,255}){bad=bytes;bad[10]=run;invalid(bad);}
  bad=bytes;bad.resize(PreparedTransition::CAPACITY+1,0);invalid(bad);
  // ASW2 palette metadata, palette indices and raw escape bounds are all strict.
  for(uint16_t count:{0,256,65535}) {
    bad=indexed;bad[8]=count>>8;bad[9]=count;invalid(bad);
  }
  for(size_t length:std::vector<size_t>{8,9,10,11,15,16,17,18,19,21,22,23,indexed.size()-1})
    invalid(std::vector<uint8_t>(indexed.begin(),indexed.begin()+length));
  for(uint8_t index:{3,254}){bad=indexed;bad[19]=index;invalid(bad);}
  // First column's escape has only zero/one color byte within its declared column.
  for(uint8_t length:{4,5}){bad=indexed;bad[17]=length;invalid(bad);}
  bad=indexed;bad[17]=1;invalid(bad); // Missing first index.
  for(uint8_t run:{0,59,61,241,255}){bad=indexed;bad[18]=run;invalid(bad);}
  bad=indexed;bad.push_back(0);invalid(bad);
  bad=indexed;bad.resize(PreparedTransition::CAPACITY+1,0);invalid(bad);
  // The full 255-entry palette reserves 255 exclusively for literal RGB565.
  std::vector<uint8_t> many={'A','S','W','2',0,240,0,240,0,255};
  for(unsigned color=0;color<255;++color)many.insert(many.end(),{uint8_t(color>>8),uint8_t(color)});
  for(int x=0;x<240;++x)many.insert(many.end(),{0,2,240,254});
  resetState();upload(many);assert(preparedTransition.ready());acceptTransition();
  assert(server.code==200);for(auto color:display.pixels)assert(color==254);
  // Mixed tuple sizes can occupy the exact ASW2 capacity without allocation growth.
  std::vector<uint8_t> indexedMaximum={'A','S','W','2',0,240,0,240,0,1,0,0};
  for(int x=0;x<240;++x) {
    int runs=x<32?240:x==32?59:1;
    indexedMaximum.push_back((runs*2)>>8);indexedMaximum.push_back(runs*2);
    for(int i=0;i<runs;++i)indexedMaximum.insert(indexedMaximum.end(),{uint8_t(i+1==runs?241-runs:1),0});
  }
  assert(indexedMaximum.size()==PreparedTransition::CAPACITY);
  resetState();upload(indexedMaximum);assert(preparedTransition.ready());preparedTransition.abort();
  indexedMaximum.push_back(0);invalid(indexedMaximum);
  // ASW3 run-prefix edges, long/short palette codes and raw RGB565 all round-trip.
  for(unsigned run:{1,15,16,239,240}) {
    Bits c;c.run(run);if(run<240)c.run(240-run);
    resetState();upload(packedColumns(c.bytes));assert(preparedTransition.ready());acceptTransition();
    assert(server.code==200);for(auto color:display.pixels)assert(color==0);
  }
  for(unsigned index:{0,1,16,17,254,255}) {
    Bits c;c.run(240,index,0xABCD);
    resetState();upload(packedColumns(c.bytes,255));assert(preparedTransition.ready());acceptTransition();
    assert(server.code==200);for(auto color:display.pixels)assert(color==(index==255?0xABCD:index));
  }
  for(unsigned run:{0,15,241,255}) {
    Bits c;c.put(15,4);c.put(run,8);c.put(0,1);invalid(packedColumns(c.bytes));
  }
  Bits overflow;overflow.run(16);overflow.run(225);invalid(packedColumns(overflow.bytes));
  Bits underflow;underflow.run(239);invalid(packedColumns(underflow.bytes));
  for(unsigned index:{0,16}) {
    Bits c;c.put(15,4);c.put(240,8);c.put(3,2);c.put(index,8);
    invalid(packedColumns(c.bytes,255)); // Reject noncanonical long palette codes.
  }
  for(unsigned index:{1,16,17,254}) {
    Bits c;c.run(240,index);invalid(packedColumns(c.bytes));
  }
  Bits raw;raw.run(240,255,0xABCD);
  for(size_t length=0;length<raw.bytes.size();++length)
    invalid(packedColumns(std::vector<uint8_t>(raw.bytes.begin(),raw.bytes.begin()+length)));
  auto wrongPadding=raw.bytes;wrongPadding.back()|=1;invalid(packedColumns(wrongPadding));
  auto extraByte=raw.bytes;extraByte.push_back(0);invalid(packedColumns(extraByte));
  bad=packed;bad[8]=0;bad[9]=0;invalid(bad);
  bad=packed;bad[8]=1;bad[9]=0;invalid(bad);
  bad=packed;bad.pop_back();invalid(bad);
  bad=packed;bad.push_back(0);invalid(bad);
  // Exact upper bound (16382 is the largest ASW1 byte count <=16384) succeeds.
  std::vector<uint8_t> maximum={'A','S','W','1',0,240,0,240};
  for(int x=0;x<240;++x) {
    int runs=x<21?240:x==21?40:1;
    maximum.push_back((runs*3)>>8);maximum.push_back(runs*3);
    for(int i=0;i<runs;++i) maximum.insert(maximum.end(),{uint8_t(i+1==runs?241-runs:1),0,0});
  }
  assert(maximum.size()==PreparedTransition::CAPACITY-2);
  resetState();upload(maximum);assert(preparedTransition.ready());preparedTransition.abort();
  maximum.insert(maximum.end(),{0,0,0});invalid(maximum);
  // Unauthorized, wrong multipart field, bad direction, timeout and abort retain original state.
  for(const char *direction:{"","right","from-right ","FROM-LEFT","STATIC","static "}) {
    resetState();server.headers["X-AgentScreen-Transition"]=direction;upload(bytes);acceptTransition();
    assert(server.code==400 && display.windows==0 && !preparedTransition.allocated());
  }
  resetState();server.currentUpload.name="other";upload(bytes);acceptTransition();
  assert(server.code==400 && display.windows==0 && !preparedTransition.allocated());
  resetState();server.headers["X-AgentScreen-Key"]="bad";upload(bytes);acceptTransition();
  assert(server.code==401 && display.windows==0 && !preparedTransition.allocated());
  resetState(true);upload(bytes,7,true);acceptTransition();
  assert(server.code==400 && display.windows==0 && needsFrame && frameId==9 && !preparedTransition.allocated());
  resetState();upload(bytes);requestExpired=true;acceptTransition();
  assert(server.code==401 && display.windows==0 && !preparedTransition.allocated());
  resetState(true);failNextTransitionAllocation=true;upload(bytes);acceptTransition();
  assert(server.code==503 && display.windows==0 && needsFrame && frameId==9 && !preparedTransition.allocated());
  // A complete page restores host state from standby and handles timer wrap.
  for(uint32_t started:{0xFFFFFF00u,0xFFFFFFF0u}) {
    resetState(true);upload(bytes);fallbackActive=standbyActive=clockDrawn=true;
    now=started;acceptTransition();
    assert(server.code==200 && !fallbackActive && !standbyActive && !clockDrawn && !needsFrame);
    assert(uint32_t(now-started)==361); // Rollover early and late in the wipe.
    exactTarget();
  }
  std::cout<<"ASW1/ASW2/ASW3 + ASB1 actual callbacks passed: complete-before-draw, one exact bundle allocation, heap/contiguous admission, strict inner validation, 6 centered nearest-sampled shrink frames, slow-render skips, both directions, no scroll/hidden GRAM writes, final exact pixels, capacity/auth/abort/stale-source rejection, timer wrap and legacy static/frame/standby recovery\n";
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preview-dir", type=Path, help="Export both directions from actual C++ display output")
    parser.add_argument("--sanitize", action="store_true", help="Run the native parser with address/undefined sanitizers")
    parser.add_argument("--from-image", type=Path, help="240px public fixture before the right-to-left transition")
    parser.add_argument("--to-image", type=Path, help="240px public fixture after the right-to-left transition")
    parser.add_argument("--from-packet", type=Path, help="Use a production ASW packet for --from-image")
    parser.add_argument("--to-packet", type=Path, help="Use a production ASW packet for --to-image")
    parser.add_argument("--shrink", action="store_true", help="Preview ASB1 device-local shrink before the wipe")
    parser.add_argument("--bundle", type=Path, help="Preview an exact production ASB1 bundle, decoding its supplied old page")
    parser.add_argument("--target-image", type=Path, help="Independently compare --bundle target pixels with this public 240px PNG")
    args = parser.parse_args()
    if bool(args.from_image) != bool(args.to_image) or (args.from_image and not args.preview_dir):
        parser.error("Use --from-image and --to-image together with --preview-dir")
    if (args.from_packet or args.to_packet) and not args.from_image:
        parser.error("Production packets require the corresponding source image fixtures")
    if args.shrink and not args.from_image:
        parser.error("--shrink requires --from-image and --to-image fixtures")
    if args.bundle and (not args.preview_dir or args.from_image or args.shrink):
        parser.error("Use --bundle with --preview-dir, separately from source-image options")
    if args.target_image and not args.bundle:
        parser.error("--target-image requires --bundle")
    source = (ROOT / "src/main.cpp").read_text()
    globals_and_auth = section(source, "static constexpr uint32_t HEARTBEAT_MS", "static void jsonState()")
    uploads = section(source, "static void consumeFrame(", "static void startSetupAp()")
    endpoint = section(source, '  server.on("/api/transition", HTTP_POST, [] {', '  server.on("/api/heartbeat"')
    endpoint = endpoint.replace('  server.on("/api/transition", HTTP_POST, [] {', "void acceptTransition() {")
    endpoint = endpoint.removesuffix("  }, uploadPreparedTransition);\n") + "}\n"
    prefix = PREFIX.replace("struct Panel {", """
extern uint32_t now;
unsigned simulatedColumnMicros=0,simulatedMicrosRemainder=0;
bool recordDraws=false;
std::vector<std::pair<uint32_t,std::vector<uint16_t>>> drawSnapshots;
struct Panel {
""").replace("void endWrite(){ assert(writes); --writes; }", """
void endWrite(){ assert(writes); --writes;if(!writes && recordDraws)drawSnapshots.emplace_back(now,pixels); }
""").replace("++windows; windowX=x;", """
simulatedMicrosRemainder+=simulatedColumnMicros;
now+=simulatedMicrosRemainder/1000;simulatedMicrosRemainder%=1000;
++windows; windowX=x;
""").replace("void yield(){}", """
bool recordSnapshots=false; uint32_t snapshotStarted=0;
std::vector<std::pair<uint32_t,std::vector<uint16_t>>> snapshots;
void yield(){++now;if(recordSnapshots && uint32_t(now-snapshotStarted)%10==1)
  snapshots.emplace_back(uint32_t(now-snapshotStarted),display.pixels);}
""")
    cpp = prefix + globals_and_auth + uploads + endpoint + TESTS
    with tempfile.TemporaryDirectory(prefix="agent-screen-transition-test-") as temp:
        work = Path(temp)
        (work / "test.cpp").write_text(cpp)
        subprocess.run(["c++", "-std=c++11", "-Wall", "-Wextra", "-Wno-unused-variable", "-Wno-unused-function"]
                       + (["-fsanitize=address,undefined", "-fno-omit-frame-pointer"] if args.sanitize else []) + [
                        "-I", str(ROOT / "src"), "-o", str(work / "test"), str(work / "test.cpp")], check=True)
        command = [str(work / "test")] + ([str(work)] if args.preview_dir else [])
        if args.bundle:
            command += ["bundle", str(args.bundle)]
            if args.target_image:
                from PIL import Image
                import struct
                target_image = Image.open(args.target_image).convert("RGB")
                if target_image.size != (240, 240):
                    parser.error("Target fixture must be exactly 240×240")
                target_colors = [(r >> 3) << 11 | (g >> 2) << 5 | b >> 3 for r, g, b in target_image.getdata()]
                target_path = work / "target.rgb565"
                target_path.write_bytes(struct.pack(">" + "H" * len(target_colors), *target_colors))
                command.append(str(target_path))
        if args.from_image:
            from collections import Counter
            from PIL import Image
            import struct

            for name, source_image, source_packet in (("old", args.from_image, args.from_packet),
                                                      ("next", args.to_image, args.to_packet)):
                image = Image.open(source_image).convert("RGB")
                if image.size != (240, 240):
                    parser.error("Fixtures must be exactly 240×240")
                colors = [(r >> 3) << 11 | (g >> 2) << 5 | b >> 3 for r, g, b in image.getdata()]
                palette = [color for color, _ in sorted(Counter(colors).items(), key=lambda row: (-row[1], row[0]))[:255]]
                indices = {color: index for index, color in enumerate(palette)}
                packet = bytearray(b"ASW3" + struct.pack(">HHH", 240, 240, len(palette)))
                packet.extend(struct.pack(">" + "H" * len(palette), *palette))
                for x in range(240):
                    bits = []
                    def put(value, count):
                        bits.extend((value >> bit) & 1 for bit in range(count - 1, -1, -1))
                    y = 0
                    while y < 240:
                        color = colors[y * 240 + x]
                        run = 1
                        while y + run < 240 and colors[(y + run) * 240 + x] == color:
                            run += 1
                        index = indices.get(color, 255)
                        if run <= 15:
                            put(run - 1, 4)
                        else:
                            put(15, 4)
                            put(run, 8)
                        if index == 0:
                            put(0, 1)
                        elif index <= 16:
                            put(2, 2)
                            put(index - 1, 4)
                        else:
                            put(3, 2)
                            put(index, 8)
                            if index == 255:
                                put(color, 16)
                        y += run
                    bits.extend([0] * (-len(bits) % 8))
                    column = bytearray(sum(bits[at + bit] << (7 - bit) for bit in range(8))
                                       for at in range(0, len(bits), 8))
                    packet.extend(struct.pack(">H", len(column)))
                    packet.extend(column)
                if source_packet:
                    packet = source_packet.read_bytes()
                if len(packet) > 16384:
                    parser.error(f"{source_image.name} exceeds the lossless 16KB cache ({len(packet)} bytes)")
                (work / f"{name}.asw").write_bytes(packet)
                (work / f"{name}.rgb565").write_bytes(struct.pack(">" + "H" * len(colors), *colors))
                print(f"{source_image.name}: {packet[:4].decode('ascii')} {len(packet)} bytes"
                      + (" (production packet)" if source_packet else ""))
            command += [str(work / "old.rgb565"), str(work / "next.rgb565"), str(work / "old.asw"), str(work / "next.asw")]
            if args.shrink:
                command.append("shrink")
        subprocess.run(command, check=True)
        if args.preview_dir:
            from PIL import Image
            args.preview_dir.mkdir(parents=True, exist_ok=True)
            for direction in ("from-right", "from-left"):
                paths = sorted(work.glob(f"{direction}-*.ppm"), key=lambda path: int(path.stem.rsplit("-", 1)[1]))
                frames = [Image.open(path).copy() for path in paths]
                destination = args.preview_dir / f"transition-{direction}.gif"
                # Actual native 10ms snapshots, then a final hold.
                sampled = frames
                sampled[0].save(destination, save_all=True, append_images=sampled[1:],
                                duration=[10] * (len(sampled) - 1) + [900], loop=0)
                strip = Image.new("RGB", (240 * 6 + 8 * 5, 240), (14, 16, 15))
                for index in range(6):
                    strip.paste(frames[round([0, 0.14, 0.28, 0.44, 0.64, 1][index] * (len(frames) - 1))], (index * 248, 0))
                strip.save(args.preview_dir / f"transition-{direction}-strip.png")
                exit_paths = sorted(work.glob(f"exit-{direction}-*.ppm"), key=lambda path: int(path.stem.rsplit("-", 1)[1]))
                if exit_paths:
                    exit_strip = Image.new("RGB", (240 * 6 + 8 * 5, 240), (14, 16, 15))
                    for index, path in enumerate(exit_paths):
                        with Image.open(path) as frame:
                            exit_strip.paste(frame, (index * 248, 0))
                    exit_strip.save(args.preview_dir / f"exit-{direction}-strip.png")
                print(f"Native transition preview: {destination}")


if __name__ == "__main__":
    main()
