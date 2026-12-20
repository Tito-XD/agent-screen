// Exercise our Web Bluetooth adapter against an isolated fixture. No network or hardware.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const {File} = require('node:buffer');
const gif = fs.readFileSync(process.argv[2]);
async function test() {
  const reports = [];
  let run, clicks = 0;
  const page = {innerText:'已连接 TL0000000000 32 × 16'};
  const send = {innerText:'发送到 LED',click(){
    clicks++;
    page.innerText = page.innerText.replace('校验通过','GIF已发送');
  }};
  const picker = {dispatchEvent(){
    page.innerText='已连接 TL0000000000 32 × 16 '+this.files[0].name+' 校验通过';
    this.files=[];
  }};
  const context = {navigator:{}, location:{origin:'https://easyled.tongxingxian.com'},
    window:{addEventListener(_event,fn){run=fn;},
            webkit:{messageHandlers:{panel:{postMessage:async m=>reports.push(m)}}}},
    document:{body:page,querySelector:()=>picker,querySelectorAll:()=>[send]},
    DataTransfer:class {files=[];items={add:f=>this.files.push(f)}},
    MutationObserver:class {observe(){} disconnect(){}},
    EventTarget,Event,DOMException,File,btoa,atob,setTimeout};
  context.window.top=context.window;
  vm.runInNewContext(fs.readFileSync('panel.js','utf8').replace('__SCREEN__','TL0000000000'),context);
  await run();
  assert.equal(reports.at(-1).op,'ready');
  const gatt=await (await context.navigator.bluetooth.requestDevice()).gatt.connect();
  const service=await gatt.getPrimaryService(0xfff0);
  await assert.rejects(()=>gatt.getPrimaryService(0xffee));
  const out=await service.getCharacteristic('FFF2');
  await out.writeValueWithoutResponse(Uint8Array.of(0,1,2,3).subarray(1,3));
  assert.equal(reports.at(-1).value,'AQI=');
  const input=await service.getCharacteristic('0000fff1-0000-1000-8000-00805f9b34fb');
  let data;
  input.addEventListener('characteristicvaluechanged',ev=>data=ev.target.value.getUint16(0));
  context.window.panelReceive('AQI=');
  assert.equal(data,258);
  await context.window.panelDisplay(gif.toString('base64'),'gif',7);
  assert.equal(clicks,1);assert.equal(reports.at(-1).op,'sent');assert.equal(reports.at(-1).value,7);
  page.innerText='已连接 TL0000000001 32 × 16';
  await context.window.panelDisplay(gif.toString('base64'),'gif',8);
  assert.equal(clicks,1);assert.equal(reports.at(-1).op,'fail');
  console.log('PASS · bridge, UUIDs, notification, file reset, receipt, wrong-device rejection');
}
test().catch(err=>{ console.error(err); process.exitCode=1; });
