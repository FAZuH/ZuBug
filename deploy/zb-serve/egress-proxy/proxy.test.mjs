import test from "node:test"
import assert from "node:assert/strict"
import http from "node:http"
import net from "node:net"
import {
  connectToChecked,
  createProxyServer,
  formatIPv6Hex,
  isDenied,
  isDeniedAddress,
  parseIPv6Gateways,
  splitHostPort,
} from "./proxy.mjs"

test("denies private, CGNAT, loopback, link-local, unspecified, multicast and IPv6 equivalents", () => {
  const denied = [
    "10.0.0.1",
    "172.16.0.1",
    "172.31.255.255",
    "192.168.0.1",
    "100.64.0.1",
    "100.127.255.255",
    "127.0.0.1",
    "169.254.169.254",
    "0.0.0.0",
    "224.0.0.1",
    "255.255.255.255",
    "::",
    "::1",
    "fc00::1",
    "fd00::1",
    "fe80::1",
    "ff02::1",
    "::ffff:10.0.0.1",
    "::ffff:127.0.0.1",
    "::ffff:192.168.1.1",
    "::ffff:0:10.0.0.1",
    "::ffff:0:203.0.113.10",
    "64:ff9b::10.0.0.1",
    "64:ff9b:1::10.0.0.1",
    "64:ff9b:1::203.0.113.10",
    "2001::10.0.0.1",
    "2001::203.0.113.10",
    "2001:2::1",
    "2001:20::1",
    "2001:db8::1",
    "2002::10.0.0.1",
    "3fff::1",
    "5f00::1",
    "100::1",
  ]
  for (const address of denied) {
    assert.equal(isDeniedAddress(address), true, address)
  }
})

test("allows public addresses", () => {
  const allowed = [
    "203.0.113.10",
    "8.8.8.8",
    "1.1.1.1",
    "2606:4700:4700::1111",
    "2001:4860:4860::8888",
    "2a00:1450:4001:81b::200e",
    "2400:cb00::1",
    "::ffff:203.0.113.10",
    "64:ff9b::203.0.113.10",
    "::203.0.113.10",
  ]
  for (const address of allowed) {
    assert.equal(isDeniedAddress(address), false, address)
  }
})

test("parses IPv6 default gateways from /proc/net/ipv6_route", () => {
  const table = [
    "26064700470000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000002 00000000 00000001     eth0",
    "00000000000000000000000000000000 00 00000000000000000000000000000000 00 26064700470000000000000000000001 00000400 00000001 00000000 00000003     eth0",
    "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200       lo",
    "fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001     eth0",
  ].join("\n")
  assert.deepEqual([...parseIPv6Gateways(table)], ["2606:4700:4700::1"])
  assert.equal(formatIPv6Hex("00000000000000000000000000000001"), "::1")
  assert.equal(formatIPv6Hex("00000000000000000000000000000000"), "::")
  assert.equal(formatIPv6Hex("26064700470000000000000000000001"), "2606:4700:4700::1")
})

test("denies a gateway address even when it is public", () => {
  const gateways = new Set(["2606:4700:4700::1"])
  assert.equal(isDenied("2606:4700:4700::1", gateways, new Set()), true)
  assert.equal(isDenied("203.0.113.10", gateways, new Set()), false)
})

test("denies non-canonical IPv6 gateway and local addresses", () => {
  const gateways = new Set(["2606:4700:4700::1"])
  assert.equal(isDenied("2606:4700:4700:0:0:0:0:1", gateways, new Set()), true)
  assert.equal(isDenied("2606:4700:4700:0000:0000:0000:0000:0001", gateways, new Set()), true)
  const locals = new Set(["2606:4700:4700::2"])
  assert.equal(isDenied("2606:4700:4700:0:0:0:0:2", new Set(), locals), true)
  assert.equal(isDenied("2606:4700:4700::1", new Set(["2606:4700:4700:0:0:0:0:1"]), new Set()), true)
})

test("splitHostPort handles IPv6 and hostnames", () => {
  assert.deepEqual(splitHostPort("[::1]:443"), ["::1", "443"])
  assert.deepEqual(splitHostPort("example.test:80"), ["example.test", "80"])
  assert.deepEqual(splitHostPort("example.test"), ["example.test", null])
})

test("proxy denies loopback HTTP and CONNECT", async () => {
  const server = createProxyServer()
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
  const port = server.address().port
  try {
    const status = await new Promise((resolve, reject) => {
      const req = http.request(
        { host: "127.0.0.1", port, method: "GET", path: "http://127.0.0.1:80/", headers: { host: "127.0.0.1" } },
        (res) => {
          res.resume()
          resolve(res.statusCode)
        },
      )
      req.on("error", reject)
      req.end()
    })
    assert.equal(status, 403)
    const connectStatus = await new Promise((resolve, reject) => {
      const req = http.request({ host: "127.0.0.1", port, method: "CONNECT", path: "127.0.0.1:443" })
      req.on("connect", (res) => {
        res.socket.destroy()
        resolve(res.statusCode)
      })
      req.on("error", reject)
      req.end()
    })
    assert.equal(connectStatus, 403)
  } finally {
    await new Promise((resolve) => server.close(resolve))
  }
})

test("connectToChecked falls back to the next checked address", async () => {
  const server = net.createServer((socket) => {
    socket.on("error", () => {})
    socket.end("ok")
  })
  await new Promise((resolve) => server.listen(0, "127.0.0.2", resolve))
  const port = server.address().port
  const attempts = []
  const connect = (options) => {
    attempts.push(options.host)
    if (options.host === "127.0.0.1") {
      const socket = new net.Socket()
      process.nextTick(() => socket.destroy(new Error("refused")))
      return socket
    }
    return net.connect({ host: "127.0.0.2", port: options.port })
  }
  try {
    const socket = await connectToChecked(
      [
        { address: "127.0.0.1", family: 4 },
        { address: "127.0.0.2", family: 4 },
      ],
      port,
      connect,
    )
    assert.equal(socket.remoteAddress, "127.0.0.2")
    socket.destroy()
    assert.deepEqual(attempts, ["127.0.0.1", "127.0.0.2"])
  } finally {
    await new Promise((resolve) => server.close(resolve))
  }
})

test("HTTP handler falls back to the next checked address", async () => {
  const origin = http.createServer((req, res) => res.end("ok"))
  await new Promise((resolve) => origin.listen(0, "127.0.0.1", resolve))
  const originPort = origin.address().port
  const attempts = []
  const proxy = createProxyServer({
    lookup: async () => [
      { address: "203.0.113.10", family: 4 },
      { address: "203.0.113.11", family: 4 },
    ],
    connect: (options) => {
      attempts.push(options.host)
      if (options.host === "203.0.113.10") {
        const socket = new net.Socket()
        process.nextTick(() => socket.destroy(new Error("refused")))
        return socket
      }
      return net.connect({ host: "127.0.0.1", port: originPort })
    },
  })
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve))
  const proxyPort = proxy.address().port
  try {
    for (let i = 0; i < 2; i++) {
      const result = await new Promise((resolve, reject) => {
        const req = http.request(
          { host: "127.0.0.1", port: proxyPort, method: "GET", path: "http://dual.test/", headers: { host: "dual.test" } },
          (res) => {
            let body = ""
            res.on("data", (chunk) => (body += chunk))
            res.on("end", () => resolve({ status: res.statusCode, body }))
          },
        )
        req.on("error", reject)
        req.end()
      })
      assert.deepEqual(result, { status: 200, body: "ok" })
    }
    assert.deepEqual(attempts, ["203.0.113.10", "203.0.113.11", "203.0.113.10", "203.0.113.11"])
  } finally {
    await new Promise((resolve) => proxy.close(resolve))
    await new Promise((resolve) => origin.close(resolve))
  }
})

test("CONNECT falls back to the next checked address", async () => {
  const origin = net.createServer((socket) => {
    socket.on("error", () => {})
    socket.end("ok")
  })
  await new Promise((resolve) => origin.listen(0, "127.0.0.1", resolve))
  const originPort = origin.address().port
  const attempts = []
  const proxy = createProxyServer({
    lookup: async () => [
      { address: "203.0.113.10", family: 4 },
      { address: "203.0.113.11", family: 4 },
    ],
    connect: (options) => {
      attempts.push(options.host)
      if (options.host === "203.0.113.10") {
        const socket = new net.Socket()
        process.nextTick(() => socket.destroy(new Error("refused")))
        return socket
      }
      return net.connect({ host: "127.0.0.1", port: originPort })
    },
  })
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve))
  const proxyPort = proxy.address().port
  try {
    const result = await new Promise((resolve, reject) => {
      const req = http.request({ host: "127.0.0.1", port: proxyPort, method: "CONNECT", path: "dual.test:443" })
      req.on("connect", (res, socket, head) => {
        let body = head ? head.toString() : ""
        socket.on("data", (chunk) => (body += chunk))
        socket.on("end", () => {
          socket.destroy()
          resolve({ status: res.statusCode, body })
        })
        socket.on("error", reject)
      })
      req.on("error", reject)
      req.end()
    })
    assert.deepEqual(result, { status: 200, body: "ok" })
    assert.deepEqual(attempts, ["203.0.113.10", "203.0.113.11"])
  } finally {
    await new Promise((resolve) => proxy.close(resolve))
    await new Promise((resolve) => origin.close(resolve))
  }
})
