// Copyright 2026 Brainwires. MIT OR Apache-2.0.

// rtci-ffi's buffer convention (crates/rtci-ffi/src/buf.rs) under the
// string-returning `EngineLike` the transport uses. Every value crosses in
// a buffer JavaScript owns, so the generated bindings need only `Deno.dlopen`
// and symbol calls, which a path-scoped `--allow-ffi=<library>` permits (no
// `Deno.UnsafePointer` / `Deno.UnsafePointerView`, which need a bare grant):
//
// - Bytes in: a `Uint8Array` and its `byteLength`.
// - Results out: a `Uint8Array` and its capacity; the call returns the
//   result's length `n` (negative: an error code). `n` over the capacity: the
//   result waits in the engine's per-thread slot, and `takeResult` with a
//   buffer of `n` bytes copies it out (the operation never runs twice).
// - The drain: `drainSize(max)` sizes the batch, `drain(buffer, size)` writes
//   exactly it into a fresh buffer (payloads are handed out as views of it,
//   so it is never reused).
// - `nonblocking` calls (`generateCertificate`, `networkCreate`) write into a
//   buffer of their own (4 KiB; their results are small) and resolve to its
//   length.

import type { EngineLike } from "./transport_ffi.ts";

/** The generated `Engine` class (crates/rtci-ffi/bindings/rtci_ffi.ts). */
export interface RawEngine {
  id(): number;
  isPoisoned(): boolean;
  lastErrorCode(): number;
  lastError(out: Uint8Array<ArrayBuffer>, cap: number): number;
  takeResult(out: Uint8Array<ArrayBuffer>, cap: number): number;
  setWaker(pointer: never): void;
  clearWaker(): void;
  drainSize(maxBytes: number): number;
  drain(out: Uint8Array<ArrayBuffer>, cap: number): number;
  pending(): number;
  wait(timeoutMs: number): Promise<number>;
  gateAttach(): number;
  gateAnswer(ticket: number, allow: boolean, state: string): number;
  capabilities(
    kind: string,
    sender: boolean,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  certificateDrop(id: number): void;
  certificateFromPem(
    pem: string,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  certificateToPem(
    id: number,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  dcClose(pc: number, channel: number): number;
  dcId(pc: number, channel: number): number;
  dcSend(
    pc: number,
    channel: number,
    text: boolean,
    data: Uint8Array<ArrayBuffer>,
    len: number,
  ): number;
  dcSetLowThreshold(pc: number, channel: number, threshold: number): number;
  fakeMediaDevices(): boolean;
  generateCertificate(
    algorithm: string,
    expiresAtMs: number,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): Promise<number>;
  networkAddresses(
    network: number,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  networkClose(network: number): number;
  networkCreate(
    options: string,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): Promise<number>;
  networkTcpAddresses(
    network: number,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  pcAddIceCandidate(pc: number, candidate: string): number;
  pcClose(pc: number): number;
  pcCreate(config: string): number;
  pcCreateAnswer(pc: number, out: Uint8Array<ArrayBuffer>, cap: number): number;
  pcCreateDataChannel(
    pc: number,
    init: string,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  pcCreateOffer(
    pc: number,
    iceRestart: boolean,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  pcDescriptions(pc: number, out: Uint8Array<ArrayBuffer>, cap: number): number;
  pcGetStats(
    pc: number,
    key: number,
    selected: boolean,
    sender: boolean,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  pcIceSelectedPair(
    pc: number,
    out: Uint8Array<ArrayBuffer>,
    cap: number,
  ): number;
  pcSelectedPair(pc: number, out: Uint8Array<ArrayBuffer>, cap: number): number;
  pcSetIceServers(pc: number, config: string): number;
  pcSetLocalDescription(pc: number, kind: string, sdp: string): number;
  pcSetRemoteDescription(pc: number, kind: string, sdp: string): number;
  setLogLevel(level: string): number;
  [Symbol.dispose](): void;
}

/** A result call: writes into `out` (capacity `cap`), returns the length. */
export type ResultCall = (out: Uint8Array<ArrayBuffer>, cap: number) => number;

const decoder = new TextDecoder();

/** The size `nonblocking` calls get (rtci-ffi: at least 1 KiB). */
export const ASYNC_RESULT_BYTES = 4096;

/**
 * A reusable result buffer for one JavaScript thread's synchronous calls:
 * `bytes(call)` / `text(call)` run a result call and grow through
 * `takeResult` when it didn't fit. An error code comes back as is.
 */
export class ResultBuffer {
  #buf: Uint8Array<ArrayBuffer>;
  readonly #take: ResultCall;

  constructor(take: ResultCall, initialBytes = 16 * 1024) {
    this.#buf = new Uint8Array(initialBytes);
    this.#take = take;
  }

  /** The result's bytes (a view of the shared buffer: valid until the next
   * call), or the negative error code. */
  bytes(call: ResultCall): Uint8Array<ArrayBuffer> | number {
    let n = call(this.#buf, this.#buf.byteLength);
    if (n < 0) return n;
    if (n > this.#buf.byteLength) {
      this.#buf = new Uint8Array(grow(this.#buf.byteLength, n));
      n = this.#take(this.#buf, this.#buf.byteLength);
      if (n < 0) return n;
      if (n > this.#buf.byteLength) {
        // The slot changed size under us: only another call could, and
        // nothing runs between these two on this thread.
        return -11;
      }
    }
    return this.#buf.subarray(0, n);
  }

  /** The result as text, or the negative error code. */
  text(call: ResultCall): string | number {
    const bytes = this.bytes(call);
    return typeof bytes === "number" ? bytes : decoder.decode(bytes);
  }

  get capacity() {
    return this.#buf.byteLength;
  }
}

function grow(current: number, needed: number) {
  let size = Math.max(current, 1024);
  while (size < needed) size *= 2;
  return size;
}

/** Runs a `nonblocking` result call with a buffer of its own. */
async function asyncText(
  call: (out: Uint8Array<ArrayBuffer>, cap: number) => Promise<number>,
): Promise<string> {
  const out = new Uint8Array(ASYNC_RESULT_BYTES);
  const n = await call(out, out.byteLength);
  if (n < 0 || n > out.byteLength) {
    // rtci-ffi writes an `{ error }` when it can; this is the rest.
    return JSON.stringify({
      error: n < 0 ? n : -11,
      message: "the result did not fit its buffer",
    });
  }
  return decoder.decode(out.subarray(0, n));
}

/** A fresh drain batch: `drainSize`, then exactly that many bytes. */
export function drainBatch(
  raw: Pick<RawEngine, "drainSize" | "drain">,
  maxBytes: number,
): Uint8Array<ArrayBuffer> {
  let size = raw.drainSize(maxBytes);
  for (let attempt = 0; attempt < 4 && size > 0; ++attempt) {
    const out = new Uint8Array(size);
    const n = raw.drain(out, size);
    if (n < 0) throw new Error(`rtci-ffi: drain failed (${n})`);
    // n > size: the oldest event outgrew the size (only the first attempt
    // can see it, and only if another thread drained in between).
    if (n <= size) return out.subarray(0, n);
    size = n;
  }
  return new Uint8Array(0);
}

/**
 * The transport's `EngineLike` over the generated class: string results as
 * before (`""` on error, the code and message then `lastErrorCode()` /
 * `lastError()`), byte arguments with their length.
 */
export function adaptEngine(raw: RawEngine): EngineLike {
  const results = new ResultBuffer((out, cap) => raw.takeResult(out, cap));
  // A failed call keeps its code and message as the thread's last error.
  const text = (call: ResultCall): string => {
    const r = results.text(call);
    return typeof r === "number" ? "" : r;
  };
  return {
    id: () => raw.id(),
    isPoisoned: () => raw.isPoisoned(),
    lastErrorCode: () => raw.lastErrorCode(),
    lastError: () => {
      const r = results.text((o, c) => raw.lastError(o, c));
      return typeof r === "number" ? "" : r;
    },
    setWaker: (pointer) => raw.setWaker(pointer),
    clearWaker: () => raw.clearWaker(),
    drain: (maxBytes) => drainBatch(raw, maxBytes),
    pending: () => raw.pending(),
    wait: (timeoutMs) => raw.wait(timeoutMs),
    gateAttach: () => raw.gateAttach(),
    gateAnswer: (ticket, allow, state) => raw.gateAnswer(ticket, allow, state),
    capabilities: (kind, sender) =>
      text((o, c) => raw.capabilities(kind, sender, o, c)),
    certificateDrop: (id) => raw.certificateDrop(id),
    certificateFromPem: (pem) =>
      text((o, c) => raw.certificateFromPem(pem, o, c)),
    certificateToPem: (id) => text((o, c) => raw.certificateToPem(id, o, c)),
    dcClose: (pc, channel) => raw.dcClose(pc, channel),
    dcId: (pc, channel) => raw.dcId(pc, channel),
    dcSend: (pc, channel, isText, data) =>
      raw.dcSend(pc, channel, isText, data, data.byteLength),
    dcSetLowThreshold: (pc, channel, threshold) =>
      raw.dcSetLowThreshold(pc, channel, threshold),
    fakeMediaDevices: () => raw.fakeMediaDevices(),
    generateCertificate: (algorithm, expiresAtMs) =>
      asyncText((o, c) =>
        raw.generateCertificate(algorithm, expiresAtMs, o, c)
      ),
    networkAddresses: (network) =>
      text((o, c) => raw.networkAddresses(network, o, c)),
    networkClose: (network) => raw.networkClose(network),
    networkCreate: (options) =>
      asyncText((o, c) => raw.networkCreate(options, o, c)),
    networkTcpAddresses: (network) =>
      text((o, c) => raw.networkTcpAddresses(network, o, c)),
    pcAddIceCandidate: (pc, candidate) => raw.pcAddIceCandidate(pc, candidate),
    pcClose: (pc) => raw.pcClose(pc),
    pcCreate: (config) => raw.pcCreate(config),
    pcCreateAnswer: (pc) => text((o, c) => raw.pcCreateAnswer(pc, o, c)),
    pcCreateDataChannel: (pc, init) =>
      text((o, c) => raw.pcCreateDataChannel(pc, init, o, c)),
    pcCreateOffer: (pc, iceRestart) =>
      text((o, c) => raw.pcCreateOffer(pc, iceRestart, o, c)),
    pcDescriptions: (pc) => text((o, c) => raw.pcDescriptions(pc, o, c)),
    pcGetStats: (pc, key, selected, sender) =>
      text((o, c) => raw.pcGetStats(pc, key, selected, sender, o, c)),
    pcIceSelectedPair: (pc) => text((o, c) => raw.pcIceSelectedPair(pc, o, c)),
    pcSelectedPair: (pc) => text((o, c) => raw.pcSelectedPair(pc, o, c)),
    pcSetIceServers: (pc, config) => raw.pcSetIceServers(pc, config),
    pcSetLocalDescription: (pc, kind, sdp) =>
      raw.pcSetLocalDescription(pc, kind, sdp),
    pcSetRemoteDescription: (pc, kind, sdp) =>
      raw.pcSetRemoteDescription(pc, kind, sdp),
    setLogLevel: (level) => raw.setLogLevel(level),
    [Symbol.dispose]: () => raw[Symbol.dispose](),
  };
}

/** `buildId()` over the buffer convention. */
export function readBuildId(
  buildId: (out: Uint8Array<ArrayBuffer>, cap: number) => number,
): string {
  const out = new Uint8Array(256);
  const n = buildId(out, out.byteLength);
  if (n < 0 || n > out.byteLength) return "";
  return decoder.decode(out.subarray(0, n));
}
