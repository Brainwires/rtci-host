// Copyright 2026 Brainwires. MIT OR Apache-2.0.

// Writes `rtci_ffi.<target>.<ext>.sha256` beside a library you built
// yourself (`dodo-bindgen -o bindings/rtci_ffi.ts`), so the shim's
// integrity check passes for a local build; releases publish theirs (B5).
//
//   deno run --allow-read --allow-write js/tools/write_checksum.ts [bindings dir]

import { libraryFileName, sha256Hex } from "../library.ts";

const dir = Deno.args[0] ??
  new URL("../../crates/rtci-ffi/bindings/", import.meta.url).pathname;
const name = libraryFileName();
const path = `${dir.replace(/\/$/, "")}/${name}`;
const hex = await sha256Hex(await Deno.readFile(path));
await Deno.writeTextFile(`${path}.sha256`, `${hex}  ${name}\n`);
console.log(`${path}.sha256: ${hex}`);
