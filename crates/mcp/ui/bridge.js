// MCP Apps View bridge (spec 2026-01-26).
// JSON-RPC 2.0 over postMessage to the host that embeds this view.
(function () {
  "use strict";
  var PROTOCOL_VERSION = "2026-01-26";
  var pending = new Map();
  var listeners = new Map();
  var nextId = 1;

  function post(message) {
    window.parent.postMessage(message, "*");
  }

  function request(method, params) {
    var id = nextId++;
    return new Promise(function (resolve, reject) {
      pending.set(id, { resolve: resolve, reject: reject });
      post({ jsonrpc: "2.0", id: id, method: method, params: params });
    });
  }

  function notify(method, params) {
    post({ jsonrpc: "2.0", method: method, params: params });
  }

  function on(method, handler) {
    var list = listeners.get(method) || [];
    list.push(handler);
    listeners.set(method, list);
  }

  window.addEventListener("message", function (event) {
    var message = event.data;
    if (!message || message.jsonrpc !== "2.0") return;
    if (message.id !== undefined && pending.has(message.id)) {
      var entry = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) {
        var error = new Error(message.error.message || "Host error");
        error.code = message.error.code;
        error.data = message.error.data;
        entry.reject(error);
      } else {
        entry.resolve(message.result);
      }
      return;
    }
    if (typeof message.method === "string") {
      var handlers = listeners.get(message.method) || [];
      handlers.forEach(function (handler) {
        handler(message.params, message);
      });
    }
  });

  function connect(appInfo) {
    return request("ui/initialize", {
      appInfo: appInfo || { name: "zubug-finding-review-view", version: "0.1.0" },
      appCapabilities: {
        tools: {},
        availableDisplayModes: ["inline", "fullscreen"]
      },
      protocolVersion: PROTOCOL_VERSION
    }).then(function (result) {
      notify("ui/notifications/initialized");
      return result;
    });
  }

  window.mcpApp = { connect: connect, request: request, notify: notify, on: on, post: post };
})();