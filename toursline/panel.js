// Web Bluetooth for the embedded EasyLED view, limited to this panel's two characteristics.
(() => {
  'use strict';
  if (location.origin !== 'https://easyled.tongxingxian.com' || window.top !== window) return;
  const call = (op, value = '') => window.webkit.messageHandlers.panel.postMessage({op, value});
  const name = '__SCREEN__';
  const uuid = n => '0000'+n+'-0000-1000-8000-00805f9b34fb';
  const matches = (v, n) => [n,uuid(n),'0x'+n].includes(v.toString(16).toLowerCase());
  const device = Object.assign(new EventTarget(), {name, id:name});
  const service = {uuid:uuid('fff0'),device,isPrimary:true};
  const check = ok => { if (!ok) throw new DOMException('Unsupported display request','NotSupportedError'); };
  const input = Object.assign(new EventTarget(), {uuid:uuid('fff1'),service,properties:{notify:true},
    async startNotifications(){return input;}, async stopNotifications(){return input;}});
  async function write(source) {
    check(device.gatt.connected);
    const bytes = ArrayBuffer.isView(source) ? new Uint8Array(source.buffer,source.byteOffset,source.byteLength) : new Uint8Array(source);
    check(bytes.length>0 && bytes.length<=512);
    await call('tx',btoa(String.fromCharCode(...bytes)));
  }
  const output = Object.assign(new EventTarget(), {uuid:uuid('fff2'),service,properties:{writeWithoutResponse:true},
    writeValue:write, writeValueWithoutResponse:write});
  service.getCharacteristics = async () => [input,output];
  service.getCharacteristic = async id => {
    check(matches(id,'fff1') || matches(id,'fff2'));
    return matches(id,'fff1') ? input : output;
  };
  device.gatt = {device,connected:false,
    async connect(){this.connected=true;return this;},
    disconnect(){this.connected=false;device.dispatchEvent(new Event('gattserverdisconnected'));},
    async getPrimaryServices(){return [service];},
    async getPrimaryService(id){check(matches(id,'fff0'));return service;}
  };
  const bluetooth=Object.assign(new EventTarget(),{
    async getAvailability(){return true;},async getDevices(){return [device];},
    async requestDevice(){return device;}
  });
  Object.defineProperty(navigator,'bluetooth',{value:bluetooth});
  window.panelReceive = base64 => {
    input.value=new DataView(Uint8Array.from(atob(base64),c=>c.charCodeAt(0)).buffer);
    const event=new Event('characteristicvaluechanged');
    input.dispatchEvent(event);input.oncharacteristicvaluechanged?.(event);
  };
  const clean = s => (s || '').replace(/\s/g,'');
  const content = () => clean(document.body?.innerText);
  const button = title => Array.from(document.querySelectorAll('button')).find(b=>clean(b.innerText)===title && !b.disabled);
  const wait = async (fn, ms=15000) => {
    const end = Date.now()+ms;
    while(Date.now()<end) {
      const result=fn();
      if(result) return result;
      await new Promise(resolve=>setTimeout(resolve,125));
    }
    throw new Error('timeout');
  };
  const valid = () => content().includes('已连接'+name) && /32[xX×]16/.test(content());
  const select = () => document.querySelector('input[type=file]');
  const run = async () => {
    let reason='connect';
    try {
      const start=await wait(()=>valid() || button('连接显示屏'));
      if(start!==true) start.click();
      await wait(valid,20000);
      reason='image-page';
      if(!select()) (await wait(()=>document.querySelector('a[href$="/templates/device/image-upload"]'))).click();
      await wait(()=>valid() && select() && button('发送到LED'));
      await call('ready');
    } catch { await call('fail',reason); }
  };
  window.panelDisplay = async (payload, ext, serial) => {
    let reason='prepare';
    try {
      check(valid() && select() && ['gif','bmp'].includes(ext));
      const data=Uint8Array.from(atob(payload),c=>c.charCodeAt(0));
      const transfer=new DataTransfer();
      const fileName='Screen-'+serial+'.'+ext;
      transfer.items.add(new File([data],fileName,{type:'image/'+ext}));
      const picker=select();
      picker.files=transfer.files;
      check(picker.files.length===1 && picker.files[0].name===fileName && picker.files[0].size===data.length);
      picker.dispatchEvent(new Event('change',{bubbles:true}));
      reason='validate';
      // Some pickers clear the underlying FileList once the validated preview loads.
      await wait(()=>{
        const msg=content();
        if(/校验失败|图片无效|格式错误/.test(msg)) throw Error('invalid');
        return valid() && msg.includes(fileName) && /校验通过|可以发送|校验成功/.test(msg)
          && !/已发送|发送成功/.test(msg) && button('发送到LED');
      });
      reason='receipt';
      const send=button('发送到LED');
      let moving=false;
      const obs=new MutationObserver(()=>{if(/发送中|正在发送/.test(content())) moving=true;});
      obs.observe(document.body,{childList:true,subtree:true,characterData:true});
      try {
        send.click();
        await wait(()=>{
          const msg=content();
          if(!valid() || /发送失败|已取消|连接失败/.test(msg)) throw Error('failed');
          if(/发送中|正在发送/.test(msg)) moving=true;
          return (moving || !/校验通过/.test(msg)) && msg.includes(fileName) && /已发送|发送成功/.test(msg) && button('发送到LED');
        },90000);
      } finally {obs.disconnect();}
      await call('sent',serial);
    } catch {await call('fail',reason);}
  };
  window.addEventListener('DOMContentLoaded',run,{once:true});
})();
