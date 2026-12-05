#pragma once
#include <ESP8266WiFi.h>
#include <lwip/tcp.h>
#include <include/ClientContext.h>

// Arduino 3.1.2 multipart parsing yields while waiting for bytes without a
// timeout. The recurrent deadline must abort that TCP connection without the
// public WiFiClient::abort() flush wait (which can itself yield).
class DeadlineClient : public WiFiClient {
 public:
  DeadlineClient() = default;
  DeadlineClient(const WiFiClient &client) : WiFiClient(client) {}
  void abortImmediately() { if (_client) _client->abort(); }
};

class DeadlineServer : public WiFiServer {
 public:
  using WiFiServer::WiFiServer;
  using ClientType = DeadlineClient;
  DeadlineClient accept() { return DeadlineClient(WiFiServer::accept()); }
};
