import type { RustFnPtr, RustRef } from "./rust_type.ts";
import {
  __dodo_borrow,
  __dodo_borrow_async,
  __dodo_borrow_mut,
  __dodo_borrow_mut_async,
  __dodo_dispose,
  __dodo_take_async,
  RustPrototype,
} from "./rust_type.ts";
const __dodo_lib = new URL(
  `./rtci_ffi.${Deno.build.target}.${
    ({ windows: "dll", darwin: "dylib" } as Record<string, string>)[
      Deno.build.os
    ] ?? "so"
  }`,
  import.meta.url,
);
export const { symbols } = Deno.dlopen(__dodo_lib, {
  __dodo_rtci_ffi_Engine_drop: { parameters: ["pointer"], result: "void" },
  __dodo_rtci_ffi_build_id: { parameters: ["buffer", "u32"], result: "i32" },
  __dodo_rtci_ffi_Engine_capabilities: {
    parameters: ["pointer", "buffer", "bool", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_certificate_drop: {
    parameters: ["pointer", "u32"],
    result: "void",
  },
  __dodo_rtci_ffi_Engine_certificate_from_pem: {
    parameters: ["pointer", "buffer", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_certificate_to_pem: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_clear_waker: {
    parameters: ["pointer"],
    result: "void",
  },
  __dodo_rtci_ffi_Engine_dc_close: {
    parameters: ["pointer", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_dc_id: {
    parameters: ["pointer", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_dc_send: {
    parameters: ["pointer", "u32", "u32", "bool", "buffer", "u32"],
    result: "f64",
  },
  __dodo_rtci_ffi_Engine_dc_set_low_threshold: {
    parameters: ["pointer", "u32", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_drain: {
    parameters: ["pointer", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_drain_size: {
    parameters: ["pointer", "u32"],
    result: "u32",
  },
  __dodo_rtci_ffi_Engine_fake_media_devices: {
    parameters: ["pointer"],
    result: "bool",
  },
  __dodo_rtci_ffi_Engine_gate_answer: {
    parameters: ["pointer", "u32", "bool", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_gate_attach: {
    parameters: ["pointer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_generate_certificate: {
    parameters: ["pointer", "buffer", "f64", "buffer", "u32"],
    result: "i32",
    nonblocking: true,
  },
  __dodo_rtci_ffi_Engine_ice_add_remote_candidate: {
    parameters: ["pointer", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_ice_create: { parameters: ["pointer"], result: "i32" },
  __dodo_rtci_ffi_Engine_ice_gather: {
    parameters: ["pointer", "u32", "buffer", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_ice_local_parameters: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_ice_selected_pair: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_ice_start: {
    parameters: ["pointer", "u32", "buffer", "buffer", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_ice_stop: {
    parameters: ["pointer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_id: { parameters: ["pointer"], result: "u32" },
  __dodo_rtci_ffi_Engine_is_poisoned: {
    parameters: ["pointer"],
    result: "bool",
  },
  __dodo_rtci_ffi_Engine_last_error: {
    parameters: ["pointer", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_last_error_code: {
    parameters: ["pointer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_network_addresses: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_network_close: {
    parameters: ["pointer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_network_create: {
    parameters: ["pointer", "buffer", "buffer", "u32"],
    result: "i32",
    nonblocking: true,
  },
  __dodo_rtci_ffi_Engine_network_tcp_addresses: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_new: { parameters: ["buffer"], result: "pointer" },
  __dodo_rtci_ffi_Engine_pc_add_ice_candidate: {
    parameters: ["pointer", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_add_transceiver: {
    parameters: ["pointer", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_attach_track: {
    parameters: ["pointer", "u32", "u32", "buffer", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_close: {
    parameters: ["pointer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_create: {
    parameters: ["pointer", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_create_answer: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_create_data_channel: {
    parameters: ["pointer", "u32", "buffer", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_create_offer: {
    parameters: ["pointer", "u32", "bool", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_descriptions: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_get_stats: {
    parameters: ["pointer", "u32", "u32", "bool", "bool", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_ice_selected_pair: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_selected_pair: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_set_ice_servers: {
    parameters: ["pointer", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_set_local_description: {
    parameters: ["pointer", "u32", "buffer", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_set_negotiation_options: {
    parameters: ["pointer", "u32", "buffer", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_set_remote_description: {
    parameters: ["pointer", "u32", "buffer", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pc_transceivers: {
    parameters: ["pointer", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_pending: { parameters: ["pointer"], result: "u32" },
  __dodo_rtci_ffi_Engine_receiver_muted: {
    parameters: ["pointer", "u32", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_parameters: {
    parameters: ["pointer", "u32", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_read_frames: {
    parameters: ["pointer", "u32", "u32", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_read_rtp: {
    parameters: ["pointer", "u32", "u32", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_request_key_frame: {
    parameters: ["pointer", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_sources: {
    parameters: ["pointer", "u32", "u32", "bool", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_receiver_transform: {
    parameters: ["pointer", "u32", "u32", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_fake_frame: {
    parameters: ["pointer", "u32", "u32", "bool", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_parameters: {
    parameters: ["pointer", "u32", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_send_dtmf: {
    parameters: ["pointer", "u32", "u32", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_set_paused: {
    parameters: ["pointer", "u32", "u32", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_set_streams: {
    parameters: ["pointer", "u32", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_set_track_codec: {
    parameters: ["pointer", "u32", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_write_fake: {
    parameters: ["pointer", "u32", "u32", "bool"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_write_frame: {
    parameters: ["pointer", "u32", "u32", "buffer", "u32", "f64"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_write_frame_at: {
    parameters: ["pointer", "u32", "u32", "buffer", "u32", "f64", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_sender_write_rtp: {
    parameters: ["pointer", "u32", "u32", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_set_log_level: {
    parameters: ["pointer", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_set_waker: {
    parameters: ["pointer", "function"],
    result: "void",
  },
  __dodo_rtci_ffi_Engine_shared: { parameters: ["buffer"], result: "pointer" },
  __dodo_rtci_ffi_Engine_take_result: {
    parameters: ["pointer", "buffer", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_transceiver_set_codec_preferences: {
    parameters: ["pointer", "u32", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_transceiver_set_direction: {
    parameters: ["pointer", "u32", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_transceiver_set_header_extensions: {
    parameters: ["pointer", "u32", "u32", "buffer"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_transceiver_stop: {
    parameters: ["pointer", "u32", "u32"],
    result: "i32",
  },
  __dodo_rtci_ffi_Engine_wait: {
    parameters: ["pointer", "u32"],
    result: "u32",
    nonblocking: true,
  },
  __dodo_js_free: { parameters: ["pointer"], result: "void" },
});

const __dodo_encoder = new TextEncoder();
const __dodo_decoder = new TextDecoder();

function __dodo_encode_str(value: string): Uint8Array<ArrayBuffer> {
  const buffer = new Uint8Array(8 + value.length * 3);
  const { written } = __dodo_encoder.encodeInto(value, buffer.subarray(8));
  new DataView(buffer.buffer).setBigUint64(0, BigInt(written), true);
  return buffer;
}

function __dodo_decode_str(raw: Deno.PointerValue): string {
  const view = new Deno.UnsafePointerView(raw!);
  const len = Number(view.getBigUint64(8));
  const value = len === 0 ? "" : __dodo_decoder.decode(
    Deno.UnsafePointerView.getArrayBuffer(view.getPointer(0)!, len),
  );
  symbols.__dodo_js_free(raw);
  return value;
}

const __dodo_pinned = new Set<unknown[]>();

export class Engine extends RustPrototype<Engine> {
  [Symbol.dispose]() {
    __dodo_dispose(this, symbols.__dodo_rtci_ffi_Engine_drop);
  }
  capabilities(
    arg_0: string,
    arg_1: boolean,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_capabilities(
      borrow.ptr,
      __dodo_encode_str(arg_0),
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  certificateDrop(arg_0: number) {
    using borrow = __dodo_borrow(this);
    symbols.__dodo_rtci_ffi_Engine_certificate_drop(borrow.ptr, arg_0);
  }
  certificateFromPem(
    arg_0: string,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_certificate_from_pem(
      borrow.ptr,
      __dodo_encode_str(arg_0),
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  certificateToPem(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_certificate_to_pem(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  clearWaker() {
    using borrow = __dodo_borrow(this);
    symbols.__dodo_rtci_ffi_Engine_clear_waker(borrow.ptr);
  }
  dcClose(arg_0: number, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_dc_close(
      borrow.ptr,
      arg_0,
      arg_1,
    );
    return out! as number;
  }
  dcId(arg_0: number, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_dc_id(borrow.ptr, arg_0, arg_1);
    return out! as number;
  }
  dcSend(
    arg_0: number,
    arg_1: number,
    arg_2: boolean,
    arg_3: Uint8Array<ArrayBuffer>,
    arg_4: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_dc_send(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
    );
    return out! as number;
  }
  dcSetLowThreshold(arg_0: number, arg_1: number, arg_2: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_dc_set_low_threshold(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  drain(arg_0: Uint8Array<ArrayBuffer>, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_drain(borrow.ptr, arg_0, arg_1);
    return out! as number;
  }
  drainSize(arg_0: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_drain_size(borrow.ptr, arg_0);
    return out! as number;
  }
  fakeMediaDevices(): boolean {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_fake_media_devices(borrow.ptr);
    return out! as boolean;
  }
  gateAnswer(arg_0: number, arg_1: boolean, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_gate_answer(
      borrow.ptr,
      arg_0,
      arg_1,
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  gateAttach(): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_gate_attach(borrow.ptr);
    return out! as number;
  }
  async generateCertificate(
    arg_0: string,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): Promise<number> {
    using borrow = await __dodo_borrow_async(this);
    const pin_0 = __dodo_encode_str(arg_0);
    const pin_2 = arg_2;
    const pinned = [pin_0, arg_0, pin_2, arg_2];
    __dodo_pinned.add(pinned);
    try {
      const out = await symbols.__dodo_rtci_ffi_Engine_generate_certificate(
        borrow.ptr,
        pin_0,
        arg_1,
        pin_2,
        arg_3,
      );
      return out! as number;
    } finally {
      __dodo_pinned.delete(pinned);
    }
  }
  iceAddRemoteCandidate(arg_0: number, arg_1: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_add_remote_candidate(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
    );
    return out! as number;
  }
  iceCreate(): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_create(borrow.ptr);
    return out! as number;
  }
  iceGather(arg_0: number, arg_1: string, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_gather(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      arg_2,
    );
    return out! as number;
  }
  iceLocalParameters(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_local_parameters(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  iceSelectedPair(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_selected_pair(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  iceStart(
    arg_0: number,
    arg_1: string,
    arg_2: string,
    arg_3: boolean,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_start(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      __dodo_encode_str(arg_2),
      arg_3,
    );
    return out! as number;
  }
  iceStop(arg_0: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_ice_stop(borrow.ptr, arg_0);
    return out! as number;
  }
  id(): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_id(borrow.ptr);
    return out! as number;
  }
  isPoisoned(): boolean {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_is_poisoned(borrow.ptr);
    return out! as boolean;
  }
  lastError(arg_0: Uint8Array<ArrayBuffer>, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_last_error(
      borrow.ptr,
      arg_0,
      arg_1,
    );
    return out! as number;
  }
  lastErrorCode(): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_last_error_code(borrow.ptr);
    return out! as number;
  }
  networkAddresses(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_network_addresses(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  networkClose(arg_0: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_network_close(borrow.ptr, arg_0);
    return out! as number;
  }
  async networkCreate(
    arg_0: string,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): Promise<number> {
    using borrow = await __dodo_borrow_async(this);
    const pin_0 = __dodo_encode_str(arg_0);
    const pin_1 = arg_1;
    const pinned = [pin_0, arg_0, pin_1, arg_1];
    __dodo_pinned.add(pinned);
    try {
      const out = await symbols.__dodo_rtci_ffi_Engine_network_create(
        borrow.ptr,
        pin_0,
        pin_1,
        arg_2,
      );
      return out! as number;
    } finally {
      __dodo_pinned.delete(pinned);
    }
  }
  networkTcpAddresses(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_network_tcp_addresses(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  constructor(arg_0: string) {
    super(symbols.__dodo_rtci_ffi_Engine_new(__dodo_encode_str(arg_0)));
  }
  pcAddIceCandidate(arg_0: number, arg_1: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_add_ice_candidate(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
    );
    return out! as number;
  }
  pcAddTransceiver(arg_0: number, arg_1: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_add_transceiver(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
    );
    return out! as number;
  }
  pcAttachTrack(
    arg_0: number,
    arg_1: number,
    arg_2: string,
    arg_3: string,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_attach_track(
      borrow.ptr,
      arg_0,
      arg_1,
      __dodo_encode_str(arg_2),
      __dodo_encode_str(arg_3),
    );
    return out! as number;
  }
  pcClose(arg_0: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_close(borrow.ptr, arg_0);
    return out! as number;
  }
  pcCreate(arg_0: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_create(
      borrow.ptr,
      __dodo_encode_str(arg_0),
    );
    return out! as number;
  }
  pcCreateAnswer(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_create_answer(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  pcCreateDataChannel(
    arg_0: number,
    arg_1: string,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_create_data_channel(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  pcCreateOffer(
    arg_0: number,
    arg_1: boolean,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_create_offer(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  pcDescriptions(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_descriptions(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  pcGetStats(
    arg_0: number,
    arg_1: number,
    arg_2: boolean,
    arg_3: boolean,
    arg_4: Uint8Array<ArrayBuffer>,
    arg_5: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_get_stats(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
      arg_5,
    );
    return out! as number;
  }
  pcIceSelectedPair(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_ice_selected_pair(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  pcSelectedPair(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_selected_pair(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  pcSetIceServers(arg_0: number, arg_1: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_set_ice_servers(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
    );
    return out! as number;
  }
  pcSetLocalDescription(arg_0: number, arg_1: string, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_set_local_description(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  pcSetNegotiationOptions(
    arg_0: number,
    arg_1: string,
    arg_2: boolean,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_set_negotiation_options(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      arg_2,
    );
    return out! as number;
  }
  pcSetRemoteDescription(arg_0: number, arg_1: string, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_set_remote_description(
      borrow.ptr,
      arg_0,
      __dodo_encode_str(arg_1),
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  pcTransceivers(
    arg_0: number,
    arg_1: Uint8Array<ArrayBuffer>,
    arg_2: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pc_transceivers(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  pending(): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_pending(borrow.ptr);
    return out! as number;
  }
  receiverMuted(arg_0: number, arg_1: number, arg_2: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_muted(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  receiverParameters(
    arg_0: number,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_parameters(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  receiverReadFrames(arg_0: number, arg_1: number, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_read_frames(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  receiverReadRtp(arg_0: number, arg_1: number, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_read_rtp(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  receiverRequestKeyFrame(arg_0: number, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_request_key_frame(
      borrow.ptr,
      arg_0,
      arg_1,
    );
    return out! as number;
  }
  receiverSources(
    arg_0: number,
    arg_1: number,
    arg_2: boolean,
    arg_3: Uint8Array<ArrayBuffer>,
    arg_4: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_sources(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
    );
    return out! as number;
  }
  receiverTransform(arg_0: number, arg_1: number, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_receiver_transform(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  senderFakeFrame(
    arg_0: number,
    arg_1: number,
    arg_2: boolean,
    arg_3: Uint8Array<ArrayBuffer>,
    arg_4: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_fake_frame(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
    );
    return out! as number;
  }
  senderParameters(
    arg_0: number,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_parameters(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  senderSendDtmf(
    arg_0: number,
    arg_1: number,
    arg_2: number,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_send_dtmf(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  senderSetPaused(arg_0: number, arg_1: number, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_set_paused(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  senderSetStreams(arg_0: number, arg_1: number, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_set_streams(
      borrow.ptr,
      arg_0,
      arg_1,
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  senderSetTrackCodec(arg_0: number, arg_1: number, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_set_track_codec(
      borrow.ptr,
      arg_0,
      arg_1,
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  senderWriteFake(arg_0: number, arg_1: number, arg_2: boolean): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_write_fake(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
    );
    return out! as number;
  }
  senderWriteFrame(
    arg_0: number,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
    arg_4: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_write_frame(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
    );
    return out! as number;
  }
  senderWriteFrameAt(
    arg_0: number,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
    arg_4: number,
    arg_5: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_write_frame_at(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
      arg_4,
      arg_5,
    );
    return out! as number;
  }
  senderWriteRtp(
    arg_0: number,
    arg_1: number,
    arg_2: Uint8Array<ArrayBuffer>,
    arg_3: number,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_sender_write_rtp(
      borrow.ptr,
      arg_0,
      arg_1,
      arg_2,
      arg_3,
    );
    return out! as number;
  }
  setLogLevel(arg_0: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_set_log_level(
      borrow.ptr,
      __dodo_encode_str(arg_0),
    );
    return out! as number;
  }
  setWaker(arg_0: RustFnPtr<'extern "C" fn(u32)'>) {
    using borrow = __dodo_borrow(this);
    symbols.__dodo_rtci_ffi_Engine_set_waker(borrow.ptr, arg_0);
  }
  static shared(arg_0: string): Engine {
    const out = symbols.__dodo_rtci_ffi_Engine_shared(__dodo_encode_str(arg_0));
    return Reflect.construct(RustPrototype, [out!], Engine) as Engine;
  }
  takeResult(arg_0: Uint8Array<ArrayBuffer>, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_take_result(
      borrow.ptr,
      arg_0,
      arg_1,
    );
    return out! as number;
  }
  transceiverSetCodecPreferences(
    arg_0: number,
    arg_1: number,
    arg_2: string,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols
      .__dodo_rtci_ffi_Engine_transceiver_set_codec_preferences(
        borrow.ptr,
        arg_0,
        arg_1,
        __dodo_encode_str(arg_2),
      );
    return out! as number;
  }
  transceiverSetDirection(arg_0: number, arg_1: number, arg_2: string): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_transceiver_set_direction(
      borrow.ptr,
      arg_0,
      arg_1,
      __dodo_encode_str(arg_2),
    );
    return out! as number;
  }
  transceiverSetHeaderExtensions(
    arg_0: number,
    arg_1: number,
    arg_2: string,
  ): number {
    using borrow = __dodo_borrow(this);
    const out = symbols
      .__dodo_rtci_ffi_Engine_transceiver_set_header_extensions(
        borrow.ptr,
        arg_0,
        arg_1,
        __dodo_encode_str(arg_2),
      );
    return out! as number;
  }
  transceiverStop(arg_0: number, arg_1: number): number {
    using borrow = __dodo_borrow(this);
    const out = symbols.__dodo_rtci_ffi_Engine_transceiver_stop(
      borrow.ptr,
      arg_0,
      arg_1,
    );
    return out! as number;
  }
  async wait(arg_0: number): Promise<number> {
    using borrow = await __dodo_borrow_async(this);
    const out = await symbols.__dodo_rtci_ffi_Engine_wait(borrow.ptr, arg_0);
    return out! as number;
  }
}
export function buildId(arg_0: Uint8Array<ArrayBuffer>, arg_1: number): number {
  const out = symbols.__dodo_rtci_ffi_build_id(arg_0, arg_1);
  return out! as number;
}
