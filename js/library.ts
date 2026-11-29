// Copyright 2026 Brainwires. MIT OR Apache-2.0.

// Loading rtci-ffi (plan sections 5 and 11 #12): before the library is
// opened, its bytes are checked against a SHA-256 (a pinned value, or the
// `.sha256` file published beside it); after, its `buildId()` must be the
// version this shim was written for. Neither makes the library a sandbox:
// `--allow-ffi` gives it full native rights, and a checksum file beside the
// library protects against a corrupt or mismatched download, not against
// someone who can replace both. Pin `sha256` in code for more.

import { type RawEngine, readBuildId } from "./engine_abi.ts";

/** The `buildId()` this shim requires (crates/rtci-ffi/Cargo.toml). */
export const EXPECTED_BUILD_ID = "rtci-ffi/0.1.0";

/** The generated bindings (dodo-bindgen), beside which the library sits. */
export const DEFAULT_BINDINGS = new URL(
  "../crates/rtci-ffi/bindings/rtci_ffi.ts",
  import.meta.url,
);

export interface LibraryOptions {
  /** The generated `rtci_ffi.ts` (a `file:` URL or path); the library is
   * `rtci_ffi.<target>.<so|dylib|dll>` beside it. */
  bindings?: string | URL;
  /** The library's SHA-256 (hex). Wins over the `.sha256` file. */
  sha256?: string;
  /** `"require"` (default): refuse a library with no `sha256` and no
   * `.sha256` file. `"if-present"`: check when one is there. */
  integrity?: "require" | "if-present";
}

/** The generated module's exports the shim uses. */
export interface RtciFfiModule {
  Engine: {
    /** An engine thread of its own. */
    new (options: string): RawEngine;
    /** A handle on the process-wide engine (shared with workers). */
    shared(options: string): RawEngine;
  };
  buildId(out: Uint8Array<ArrayBuffer>, cap: number): number;
}

export class LibraryError extends Error {
  constructor(message: string) {
    super(`rtci-ffi: ${message}`);
    this.name = "LibraryError";
  }
}

export function libraryFileName(
  target = Deno.build.target,
  os: string = Deno.build.os,
): string {
  const ext = ({ windows: "dll", darwin: "dylib" } as Record<string, string>)[
    os
  ] ?? "so";
  return `rtci_ffi.${target}.${ext}`;
}

function toUrl(spec: string | URL): URL {
  if (spec instanceof URL) return spec;
  try {
    return new URL(spec);
  } catch {
    return new URL(spec, `file://${Deno.cwd()}/`);
  }
}

/** The hex SHA-256 in a `sha256sum`-style file (`<hex>  <name>`, or just
 * the hex). */
export function parseChecksumFile(text: string): string {
  const hex = text.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  if (!/^[0-9a-f]{64}$/.test(hex)) {
    throw new LibraryError("the .sha256 file holds no SHA-256");
  }
  return hex;
}

export async function sha256Hex(bytes: Uint8Array<ArrayBuffer>) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Checks the library's bytes; returns the library's URL. */
export async function verifyLibrary(options: LibraryOptions = {}) {
  const bindings = toUrl(options.bindings ?? DEFAULT_BINDINGS);
  if (bindings.protocol !== "file:") {
    // The generated module opens the library relative to its own URL.
    throw new LibraryError(
      `the bindings must be a local file (got ${bindings.href}): ship rtci_ffi.ts with the library`,
    );
  }
  const library = new URL(`./${libraryFileName()}`, bindings);
  let expected = options.sha256?.trim().toLowerCase();
  if (expected !== undefined && !/^[0-9a-f]{64}$/.test(expected)) {
    throw new LibraryError("`sha256` is not a hex SHA-256");
  }
  if (expected === undefined) {
    try {
      expected = parseChecksumFile(
        await Deno.readTextFile(new URL(`${library.href}.sha256`)),
      );
    } catch (error) {
      if (!(error instanceof Deno.errors.NotFound)) throw error;
    }
  }
  if (expected === undefined) {
    if (options.integrity !== "if-present") {
      throw new LibraryError(
        `no checksum for ${library.pathname}: pass \`sha256\`, publish ${libraryFileName()}.sha256 beside it, or opt out with integrity: "if-present"`,
      );
    }
    return { bindings, library };
  }
  const actual = await sha256Hex(await Deno.readFile(library));
  if (actual !== expected) {
    throw new LibraryError(
      `${library.pathname} does not match its checksum (SHA-256 ${actual}, expected ${expected}); refusing to load it`,
    );
  }
  return { bindings, library };
}

/** Verifies, opens and version-checks the library. */
export async function loadLibrary(
  options: LibraryOptions = {},
): Promise<RtciFfiModule> {
  const { bindings } = await verifyLibrary(options);
  const mod = await import(bindings.href) as RtciFfiModule;
  const id = readBuildId((out, cap) => mod.buildId(out, cap));
  if (id !== EXPECTED_BUILD_ID) {
    throw new LibraryError(
      `the library is ${id}, this shim needs ${EXPECTED_BUILD_ID}`,
    );
  }
  return mod;
}
