# HTTP listener recovery after Wi-Fi setup

The regular firmware started its HTTP server once during setup, but did not
restart it after an interface change. Arduino 3.1.2 documents that services must
be brought up again after Wi-Fi interfaces return. The corrected source retains
an `onStationModeGotIP` handler; the callback only sets a flag, and the main loop
restarts the listener after any active request has finished. Opening the setup AP
and closing it after a successful join also restart the listener. This covers
initial setup, the connection caused by persisting SDK credentials, and later
network reconnections.

`python3 build_network_fix.py` builds the regular `ultra` environment with the
4MB/2MB layout, without the legacy-filesystem recovery macro. It writes only
`dist/networkfix-ultra.bin`, `.bin.gz` and `networkfix-manifest.json`; the deployed
image and its original manifest remain unchanged. The candidate uses the same
private key and does not mount or format a filesystem.

`python3 test_wifi_lifecycle.py` compiles the actual application lifecycle code
against native Wi-Fi/server fakes. It checks deferred listener restart, AP start
and shutdown, successful credential persistence ordering, a second GotIP event,
ordinary reconnection, and no repeated restarts in stable loops. These tests and
the existing frame-protocol tests pass. They do not emulate the radio or establish
that the physical device has saved valid credentials.

## Existing deployed firmware

Its successful join path calls `WiFi.persistent(true)` immediately before
`WiFi.begin(ssid,password)`, then disables persistence. In Arduino 3.1.2 this uses
`wifi_station_set_config` when the stored default differs, saving SDK credentials.
On reboot, its `WiFi.mode(WIFI_STA)` and argument-free `WiFi.begin()` connect using
the SDK configuration. The two linker layouts use the same end-of-flash SDK
sectors, so changing filesystem size does not move this configuration.

If the original image has genuinely joined and saved the network, a power restart
is a reasonable way to recreate its HTTP listener. That is not a remedy for an
unsubmitted form or unsuccessful network join. Confirm a displayed LAN address or
device MAC on the LAN first; after restarting, rediscover the address rather than
assuming it remains `.151`. No device restart or credential read was performed
while preparing this fix.

Sources:

- [Arduino Wi-Fi lifecycle requirements](https://arduino-esp8266.readthedocs.io/en/3.1.2/esp8266wifi/generic-class.html#on-event)
- [SDK persistence and argument-free connection implementation](https://github.com/esp8266/Arduino/blob/3.1.2/libraries/ESP8266WiFi/src/ESP8266WiFiSTA.cpp#L180)
- [WiFiServer listener creation](https://github.com/esp8266/Arduino/blob/3.1.2/libraries/ESP8266WiFi/src/WiFiServer.cpp#L49)
