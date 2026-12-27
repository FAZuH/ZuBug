// Filtering forward proxy for huntbrowser. It resolves the target hostname,
// checks every resolved address, and connects to the checked IP (no re-resolve).
// It denies private, CGNAT, loopback, link-local, host/gateway, unspecified,
// multicast and non-global IPv6 addresses (including IPv4-embedding forms).
// Only TCP 80/443.
import dns from "node:dns/promises"
import http from "node:http"
import net from "node:net"
import os from "node:os"
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"

const PORT = Number(process.env.PORT || 3128)
const ALLOWED_PORTS = new Set([80, 443])

class DeniedError extends Error {}

function ipv4ToInt(address) {
  const parts = address.split(".")
  if (parts.length !== 4) return null
  let value = 0
  for (const part of parts) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(part)) return null
    const octet = Number(part)
    if (octet > 255) return null
    value = (value * 256) + octet
  }
  return value >>> 0
}

function isDeniedIPv4Int(ip) {
  const first = ip >>> 24
  if (first === 0) return true // 0.0.0.0/8 unspecified
  if (first === 10) return true // 10.0.0.0/8 RFC1918
  if (((ip & 0xffc00000) >>> 0) === 0x64400000) return true // 100.64.0.0/10 CGNAT
  if (first === 127) return true // 127.0.0.0/8 loopback
  if (((ip & 0xffff0000) >>> 0) === 0xa9fe0000) return true // 169.254.0.0/16 link-local
  if (((ip & 0xfff00000) >>> 0) === 0xac100000) return true // 172.16.0.0/12 RFC1918
  if (((ip & 0xffff0000) >>> 0) === 0xc0a80000) return true // 192.168.0.0/16 RFC1918
  if (((ip & 0xf0000000) >>> 0) === 0xe0000000) return true // 224.0.0.0/4 multicast
  if (((ip & 0xf0000000) >>> 0) === 0xf0000000) return true // 240.0.0.0/4 reserved/broadcast
  return false
}

function isDeniedIPv4(address) {
  const ip = ipv4ToInt(address)
  if (ip === null) return true
  return isDeniedIPv4Int(ip)
}

function parseIPv6(input) {
  let address = input.toLowerCase()
  const zone = address.indexOf("%")
  if (zone !== -1) address = address.slice(0, zone)
  let ipv4Groups = null
  if (address.includes(".")) {
    const idx = address.lastIndexOf(":")
    if (idx === -1) return null
    const v4 = ipv4ToInt(address.slice(idx + 1))
    if (v4 === null) return null
    ipv4Groups = [(v4 >>> 16) & 0xffff, v4 & 0xffff]
    address = `${address.slice(0, idx + 1)}0:0`
  }
  const halves = address.split("::")
  if (halves.length > 2) return null
  let head = halves[0] ? halves[0].split(":") : []
  let tail = halves.length === 2 && halves[1] ? halves[1].split(":") : []
  if (halves.length === 1) {
    if (head.length !== 8) return null
  } else {
    if (head.length + tail.length > 7) return null
    const missing = 8 - head.length - tail.length
    head = [...head, ...Array(missing).fill("0"), ...tail]
  }
  const groups = head.map((group) => {
    if (!/^[0-9a-f]{1,4}$/.test(group)) return NaN
    return parseInt(group, 16)
  })
  if (groups.some(Number.isNaN)) return null
  if (ipv4Groups) {
    groups[6] = ipv4Groups[0]
    groups[7] = ipv4Groups[1]
  }
  return groups
}

function isDeniedIPv6Groups(groups) {
  const embedded = (groups[6] << 16) | groups[7]
  // ::ffff:0:0/96 IPv4-mapped, ::/96 IPv4-compatible and 64:ff9b::/96
  // well-known NAT64: check the embedded IPv4 address.
  if (groups.slice(0, 5).every((group) => group === 0) && groups[5] === 0xffff) {
    return isDeniedIPv4Int(embedded)
  }
  if (groups.slice(0, 6).every((group) => group === 0)) {
    return isDeniedIPv4Int(embedded)
  }
  if (groups[0] === 0x0064 && groups[1] === 0xff9b && groups.slice(2, 6).every((group) => group === 0)) {
    return isDeniedIPv4Int(embedded)
  }
  // Everything else must be global unicast 2000::/3, minus the special-purpose
  // ranges inside it (IANA IPv6 special-purpose registry).
  if ((groups[0] & 0xe000) !== 0x2000) return true
  if (groups[0] === 0x2001 && groups[1] <= 0x01ff) return true // 2001::/23, incl. Teredo 2001::/32
  if (groups[0] === 0x2001 && groups[1] === 0x0db8) return true // 2001:db8::/32 documentation
  if (groups[0] === 0x2002) return true // 2002::/16 6to4
  if (groups[0] === 0x3fff && (groups[1] & 0xf000) === 0) return true // 3fff::/20 documentation
  return false
}

function isDeniedIPv6(address) {
  const groups = parseIPv6(address)
  if (!groups) return true
  return isDeniedIPv6Groups(groups)
}

export function isDeniedAddress(address) {
  const family = net.isIP(address)
  if (family === 4) return isDeniedIPv4(address)
  if (family === 6) return isDeniedIPv6(address)
  return true
}

export function formatIPv6Hex(hex) {
  const groups = []
  for (let i = 0; i < 32; i += 4) {
    groups.push(parseInt(hex.slice(i, i + 4), 16))
  }
  let bestStart = -1
  let bestLen = 0
  for (let i = 0; i < 8; ) {
    if (groups[i] !== 0) {
      i++
      continue
    }
    let j = i
    while (j < 8 && groups[j] === 0) j++
    if (j - i > bestLen) {
      bestStart = i
      bestLen = j - i
    }
    i = j
  }
  const parts = groups.map((group) => group.toString(16))
  if (bestLen < 2) return parts.join(":")
  const head = parts.slice(0, bestStart).join(":")
  const tail = parts.slice(bestStart + bestLen).join(":")
  return `${head}::${tail}`
}

export function parseIPv6Gateways(text) {
  const gateways = new Set()
  for (const line of text.trim().split("\n")) {
    const cols = line.trim().split(/\s+/)
    if (cols.length < 10) continue
    if (cols[0] !== "00000000000000000000000000000000" || cols[1] !== "00") continue
    const hex = cols[4]
    if (!/^[0-9a-fA-F]{32}$/.test(hex) || /^0+$/.test(hex)) continue
    gateways.add(formatIPv6Hex(hex))
  }
  return gateways
}

function defaultGateways() {
  const gateways = new Set()
  try {
    const lines = readFileSync("/proc/net/route", "utf8").trim().split("\n").slice(1)
    for (const line of lines) {
      const cols = line.trim().split(/\s+/)
      if (cols[1] !== "00000000") continue
      const hex = cols[2]
      if (!/^[0-9a-fA-F]{8}$/.test(hex)) continue
      const bytes = [0, 2, 4, 6].map((i) => parseInt(hex.slice(i, i + 2), 16))
      gateways.add(bytes.reverse().join("."))
    }
  } catch {
    // No route table: private ranges still cover the usual gateways.
  }
  try {
    for (const gateway of parseIPv6Gateways(readFileSync("/proc/net/ipv6_route", "utf8"))) {
      gateways.add(gateway)
    }
  } catch {
    // No IPv6 route table: private ranges still cover the usual gateways.
  }
  return gateways
}

function localAddresses() {
  const addresses = new Set()
  for (const entries of Object.values(os.networkInterfaces())) {
    for (const entry of entries || []) {
      if (entry && entry.address) addresses.add(entry.address)
    }
  }
  return addresses
}

function normalizeAddress(address) {
  if (net.isIP(address) !== 6) return address
  const groups = parseIPv6(address)
  if (!groups) return address
  return formatIPv6Hex(groups.map((group) => group.toString(16).padStart(4, "0")).join(""))
}

function normalizeSet(addresses) {
  const normalized = new Set()
  for (const address of addresses) normalized.add(normalizeAddress(address))
  return normalized
}

export function isDenied(address, gateways = defaultGateways(), locals = localAddresses()) {
  const normalized = normalizeAddress(address)
  return isDeniedAddress(normalized) || normalizeSet(gateways).has(normalized) || normalizeSet(locals).has(normalized)
}

async function resolveAndCheck(host, lookup) {
  let results
  try {
    results = await lookup(host, { all: true, verbatim: true })
  } catch {
    throw new DeniedError("name does not resolve")
  }
  if (!results.length) throw new DeniedError("name does not resolve")
  for (const { address } of results) {
    if (isDenied(address)) throw new DeniedError("destination not allowed")
  }
  return results
}

export function connectToChecked(results, port, connect = net.connect) {
  return new Promise((resolve, reject) => {
    let index = 0
    const tryNext = (lastError) => {
      if (index >= results.length) {
        reject(lastError || new Error("connect failed"))
        return
      }
      const { address, family } = results[index++]
      const socket = connect({ host: address, port, family })
      const timer = setTimeout(() => socket.destroy(new Error("connect timeout")), 10000)
      const onError = (error) => {
        clearTimeout(timer)
        socket.destroy()
        tryNext(error)
      }
      socket.once("error", onError)
      socket.once("connect", () => {
        clearTimeout(timer)
        socket.removeListener("error", onError)
        resolve(socket)
      })
    }
    tryNext()
  })
}

export function splitHostPort(value) {
  if (!value) return [null, null]
  if (value.startsWith("[")) {
    const end = value.indexOf("]")
    if (end === -1) return [null, null]
    const host = value.slice(1, end)
    const rest = value.slice(end + 1)
    if (!rest.startsWith(":")) return [null, null]
    return [host, rest.slice(1)]
  }
  const idx = value.lastIndexOf(":")
  if (idx === -1) return [value, null]
  return [value.slice(0, idx), value.slice(idx + 1)]
}

function deny(res, status, message) {
  if (res.headersSent) {
    res.destroy()
    return
  }
  res.writeHead(status, { "content-type": "text/plain", connection: "close" })
  res.end(`${message}\n`)
}

export function createProxyServer({ lookup = dns.lookup, connect = net.connect } = {}) {
  const server = http.createServer(async (req, res) => {
    if (req.method === "GET" && req.url === "/healthz") {
      res.writeHead(200, { "content-type": "text/plain" })
      res.end("ok\n")
      return
    }
    let target
    try {
      target = new URL(req.url)
    } catch {
      deny(res, 400, "bad request")
      return
    }
    if (target.protocol !== "http:") {
      deny(res, 403, "destination not allowed")
      return
    }
    const port = target.port ? Number(target.port) : 80
    if (!ALLOWED_PORTS.has(port)) {
      deny(res, 403, "destination not allowed")
      return
    }
    const host = target.hostname.replace(/^\[|\]$/g, "")
    let results
    try {
      results = await resolveAndCheck(host, lookup)
    } catch (error) {
      deny(res, error instanceof DeniedError ? 403 : 502, error instanceof DeniedError ? "destination not allowed" : "bad gateway")
      return
    }
    const headers = { ...req.headers }
    delete headers["proxy-connection"]
    delete headers["proxy-authorization"]
    headers.host = req.headers.host || target.host
    headers.connection = "close"
    const upstream = http.request({
      host: results[0].address,
      family: results[0].family,
      port,
      method: req.method,
      path: `${target.pathname}${target.search}`,
      headers,
      setHost: false,
      createConnection: (_options, callback) => {
        connectToChecked(results, port, connect).then(
          (socket) => callback(null, socket),
          (error) => callback(error),
        )
      },
    })
    upstream.on("response", (upstreamRes) => {
      res.writeHead(upstreamRes.statusCode, upstreamRes.headers)
      upstreamRes.pipe(res)
    })
    upstream.on("error", () => {
      deny(res, 502, "bad gateway")
    })
    req.on("error", () => upstream.destroy())
    res.on("close", () => upstream.destroy())
    req.pipe(upstream)
  })

  server.on("connect", async (req, clientSocket, head) => {
    const [hostPart, portPart] = splitHostPort(req.url)
    const port = Number(portPart)
    if (!hostPart || !ALLOWED_PORTS.has(port)) {
      clientSocket.write("HTTP/1.1 403 Forbidden\r\n\r\n")
      clientSocket.destroy()
      return
    }
    const host = hostPart.replace(/^\[|\]$/g, "")
    let results
    try {
      results = await resolveAndCheck(host, lookup)
    } catch (error) {
      clientSocket.write(error instanceof DeniedError ? "HTTP/1.1 403 Forbidden\r\n\r\n" : "HTTP/1.1 502 Bad Gateway\r\n\r\n")
      clientSocket.destroy()
      return
    }
    let upstream
    try {
      upstream = await connectToChecked(results, port, connect)
    } catch {
      clientSocket.write("HTTP/1.1 502 Bad Gateway\r\n\r\n")
      clientSocket.destroy()
      return
    }
    clientSocket.write("HTTP/1.1 200 Connection Established\r\n\r\n")
    if (head && head.length) upstream.write(head)
    upstream.pipe(clientSocket)
    clientSocket.pipe(upstream)
    const close = () => {
      upstream.destroy()
      clientSocket.destroy()
    }
    upstream.on("error", close)
    clientSocket.on("error", close)
    upstream.on("close", close)
    clientSocket.on("close", close)
  })

  return server
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const server = createProxyServer()
  server.listen(PORT, "0.0.0.0", () => {
    console.log(`egress-proxy listening on ${PORT}`)
  })
}
