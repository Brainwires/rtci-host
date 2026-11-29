// Copyright 2026 Brainwires. MIT OR Apache-2.0.

// A data channel between two connections in this process, over the real
// rtci-ffi library (build it and write its checksum first; README):
//
//   deno run --allow-read --allow-write js/tools/write_checksum.ts
//   deno test --unstable-ffi \
//     --allow-ffi=$PWD/crates/rtci-ffi/bindings/ \
//     --allow-read=$PWD/crates/rtci-ffi/bindings/,$PWD/crates/rtci-ffi/Cargo.toml \
//     --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
//     js/tests/loopback_test.ts
//
// And the gate's other side: with no net permission, nothing connects.

import { assertEquals } from "@std/assert";
import { load, type RtciWebRtc } from "../mod.ts";

// deno-lint-ignore no-explicit-any
type Any = any;

async function connect(api: RtciWebRtc, timeoutMs: number) {
  const { RTCPeerConnection } = api.classes;
  const a: Any = new RTCPeerConnection();
  const b: Any = new RTCPeerConnection();
  // Loopback only: host candidates on 127.0.0.1 (other addresses are
  // refused by --allow-net=127.0.0.1 and dropped).
  a.onicecandidate = (e: Any) =>
    e.candidate && b.addIceCandidate(e.candidate).catch(() => {});
  b.onicecandidate = (e: Any) =>
    e.candidate && a.addIceCandidate(e.candidate).catch(() => {});
  const channel: Any = a.createDataChannel("loop");
  const received = new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("timed out")), timeoutMs);
    b.ondatachannel = (e: Any) => {
      e.channel.onmessage = (m: Any) => {
        clearTimeout(timer);
        resolve(m.data);
      };
    };
  });
  channel.onopen = () => channel.send("hello over rtci-ffi");
  await a.setLocalDescription(await a.createOffer());
  await b.setRemoteDescription(a.localDescription);
  await b.setLocalDescription(await b.createAnswer());
  await a.setRemoteDescription(b.localDescription);
  try {
    return await received;
  } finally {
    a.close();
    b.close();
  }
}

const netState =
  (await Deno.permissions.query({ name: "net", host: "127.0.0.1" })).state;

Deno.test({
  name: "loopback: a data channel carries a message (--allow-net=127.0.0.1)",
  ignore: netState !== "granted",
  // The shim's timers and the library's callback are the runtime's.
  sanitizeOps: false,
  sanitizeResources: false,
  async fn() {
    const api = await load({ prompt: false });
    try {
      assertEquals(await connect(api, 10_000), "hello over rtci-ffi");
    } finally {
      api.dispose();
    }
  },
});

Deno.test({
  name: "loopback: with no net permission nothing connects",
  ignore: netState === "granted",
  sanitizeOps: false,
  sanitizeResources: false,
  async fn() {
    const api = await load({ prompt: false });
    try {
      let failed = false;
      try {
        await connect(api, 3_000);
      } catch {
        failed = true;
      }
      assertEquals(failed, true);
    } finally {
      api.dispose();
    }
  },
});
