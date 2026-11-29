// Copyright 2026 Brainwires. MIT OR Apache-2.0.

// The vendored factories over front end B's env and a fake engine: they
// load, the W3C classes work as far as no network is involved, and the
// shim's version matches the library's.

import { assert, assertEquals, assertThrows } from "@std/assert";
import { build, GLOBAL_NAMES } from "../mod.ts";
import { capturePrimordials, createWebidl } from "../env.ts";
import { EXPECTED_BUILD_ID } from "../library.ts";
import { createFfiTransport } from "../transport_ffi.ts";
import { FakeEngine, FakeWaker, NO_GATE } from "./fake_engine.ts";

Deno.test("vendor: primordials are captured without writing the global object", () => {
  const before = Object.getOwnPropertyDescriptor(globalThis, "__bootstrap");
  const primordials = capturePrimordials();
  assertEquals(
    Object.getOwnPropertyDescriptor(globalThis, "__bootstrap"),
    before,
  );
  assertEquals(primordials.ArrayPrototypeMap([1, 2], (x: number) => x * 2), [
    2,
    4,
  ]);
  assert(Object.isFrozen(primordials));
  assertEquals(primordials.globalThis, globalThis);
});

Deno.test("vendor: webidl runs over node:util/types", () => {
  const webidl = createWebidl(capturePrimordials(), {});
  assertEquals(webidl.converters.DOMString(5), "5");
  assertEquals(webidl.converters.long("12"), 12);
  assertThrows(() => webidl.converters.BufferSource("x"), TypeError);
  const view = new Uint8Array(2);
  assertEquals(webidl.converters.BufferSource(view), view);
});

Deno.test({
  name: "vendor: the factories build every global class over a fake engine",
  // The factories' own timers (createSystemTimer, deferred tasks) may still
  // be pending when the test ends: front end B's timers are ordinary ones.
  sanitizeOps: false,
}, () => {
  const fake = new FakeEngine();
  const transport = createFfiTransport({
    createEngine: () => fake.asEngine(),
    createWaker: () => new FakeWaker(),
    gate: NO_GATE,
  });
  const api = build(transport, []);
  try {
    for (const name of GLOBAL_NAMES) {
      assertEquals(typeof api.classes[name], "function", name);
    }
    assertEquals(typeof api.webrtc.createNetwork, "function");
    const { RTCPeerConnection, RTCSessionDescription, RTCIceCandidate } =
      api.classes;
    // No engine for plain dictionaries.
    const desc = new RTCSessionDescription({ type: "offer", sdp: "v=0" });
    assertEquals(desc.type, "offer");
    assertEquals(
      new RTCIceCandidate({ candidate: "", sdpMid: "0" }).sdpMid,
      "0",
    );
    assertEquals(fake.calls.length, 0);
    // A connection: pcCreate with the configuration as JSON, then close.
    const pc = new RTCPeerConnection();
    assertEquals(pc.signalingState, "stable");
    const create = fake.calls.find((c) => c[0] === "pcCreate");
    assert(create !== undefined);
    assertEquals(JSON.parse(create[1] as string).iceServers, []);
    assertEquals(pc.onicecandidate, null);
    const handler = () => {};
    pc.onicecandidate = handler;
    assertEquals(pc.onicecandidate, handler);
    pc.close();
    assertEquals(pc.signalingState, "closed");
    assert(fake.calls.some((c) => c[0] === "pcClose"));
    // Events are not trusted in front end B (a known difference).
    assert(api.deltas.some((d) => d.startsWith("isTrusted")));
  } finally {
    api.dispose();
  }
});

Deno.test("vendor: the shim's build id is the library crate's version", async () => {
  const cargo = await Deno.readTextFile(
    new URL("../../crates/rtci-ffi/Cargo.toml", import.meta.url),
  );
  const version = cargo.match(/^version = "([^"]+)"/m)?.[1];
  assertEquals(EXPECTED_BUILD_ID, `rtci-ffi/${version}`);
});
