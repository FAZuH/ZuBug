import test from "node:test"
import assert from "node:assert/strict"
import http from "node:http"
import { createProxyServer, isDeniedAddress, splitHostPort } from "./proxy.mjs"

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
    "64:ff9b::10.0.0.1",
    "2002:0a00:0001::1",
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
    "::ffff:203.0.113.10",
  ]
  for (const address of allowed) {
    assert.equal(isDeniedAddress(address), false, address)
  }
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
