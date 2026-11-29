# Vendored files

The files here are copies of the Denext-Deno fork's, made by
`js/tools/sync_vendor.ts`. Don't edit them by hand: change the fork, then
re-sync.

| File | From (fork path) |
| --- | --- |
| `01_webrtc.js` | `ext/webrtc/01_webrtc.js` |
| `02_media_devices.js` | `ext/webrtc/02_media_devices.js` |
| `03_encoded_transform.js` | `ext/webrtc/03_encoded_transform.js` |
| `04_sframe.js` | `ext/webrtc/04_sframe.js` |
| `05_transfer.js` | `ext/webrtc/05_transfer.js` |
| `06_identity.js` | `ext/webrtc/06_identity.js` |
| `00_webidl.js` | `ext/webidl/00_webidl.js` |
| `00_primordials.js` | `libs/core/00_primordials.js` |

- Source: the Denext-Deno fork (`Brainwires/deno`), branch
  `feat/d34-webrtc-js-factory`, commit
  `26cd7de0290bd1acb25a90cec0f44a9d7a5a2b19` (`26cd7de029`).
- Licenses: each file keeps its own header (the Deno authors, MIT; webidl
  adapted from webidl-conversions, BSD-2-Clause; primordials from Node.js,
  MIT).
- Edits: whole-line replacements only, so line numbers match the fork (the
  list is at the top of `js/tools/sync_vendor.ts`): the `/// <reference>`
  line becomes a comment, and the top-level IIFE line becomes the module's
  default export (webidl takes `__bootstrap`, primordials a shadow
  `globalThis`).

## Re-syncing

```sh
# in the fork, check out the commit to take
deno run --allow-read --allow-write js/tools/sync_vendor.ts /path/to/fork
deno run --allow-read js/tools/sync_vendor.ts --check /path/to/fork  # CI: exits 1 when stale
```

Then update the commit above, and read the factories' contract (the header
comment of `01_webrtc.js`) for new `transport` ops or `env` members:
`js/transport_ffi.ts` and `js/env.ts` must provide every one.
