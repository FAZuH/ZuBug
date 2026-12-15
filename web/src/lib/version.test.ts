import { describe, expect, test } from "bun:test";
import { serverVersionOf } from "./version";

describe("serverVersionOf", () => {
  test("returns api and protocol versions when both are present", () => {
    // Arrange / Act
    const got = serverVersionOf({ api_version: "sentinel-api-build", protocol_version: 7 });

    // Assert
    expect(got).toEqual({ apiVersion: "sentinel-api-build", protocolVersion: "7" });
  });

  test("returns api version with empty protocol when protocol is absent", () => {
    const got = serverVersionOf({ api_version: "sentinel-api-build" });

    expect(got).toEqual({ apiVersion: "sentinel-api-build", protocolVersion: "" });
  });

  test("returns null when api_version is absent", () => {
    const got = serverVersionOf({ ok: true });

    expect(got).toBeNull();
  });

  test("returns null when api_version is blank", () => {
    const got = serverVersionOf({ api_version: "  " });

    expect(got).toBeNull();
  });

  test("returns null when api_version is not a scalar", () => {
    const got = serverVersionOf({ api_version: { build: "sentinel-api-build" } });

    expect(got).toBeNull();
  });

  test("returns null for a non-object body", () => {
    const got = serverVersionOf(null);

    expect(got).toBeNull();
  });
});
