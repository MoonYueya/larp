# VM6 native-loader integration (`launcher:vm6-native-v1`)

Optional, read-only integration that lets the [Vice Mods VI](https://github.com/figa-0/vicemods6-app)
native runtime attach to a larp process. Nothing here changes how larp runs a
title when no adapter is present.

## larp's side

- `crates/larp-loader/src/vm6.rs` — publishes the mapped title once
  (`windows::load` after the static-TLS redirect) and marks imports bound after
  `bind_imports`; exposes the current thread's title TLS block from the
  loader's existing redirect (`gs:[0x58]` → `tls_array[index]`).
- Exported from `larp.exe` (linker `/EXPORT`, `apps/larp/build.rs`):
  - `uint64_t larp_vm6_capabilities(void)` — `VM6_CAP_MEMORY | VM6_CAP_TITLE_TLS`
  - `int32_t larp_vm6_title_snapshot(void* out)` — `Vm6TitleSnapshotV1` layout
    (`size`, `flags`, `image_base`, `image_size`, `entry_rva`,
    `executable_sha256`); `VM6_NOT_READY` before mapping
  - `void* larp_vm6_title_tls(void)` — this thread's title TLS block, or null
- Values mirror VM6's public `vm6/loader_api.h`: flags
  `MAPPED=1 | IMPORTS_BOUND=2 | TLS_AVAILABLE=4`, results `OK=0`,
  `NOT_READY=1`, `INVALID_ARGUMENT=-1`, `WRONG_GAME=-8`.

## Adapter side

A VM6 loader adapter DLL exports `vm6_adapter_prepare` / `vm6_adapter_arm`
(`DWORD WINAPI(void*)`), keeps `DllMain` inert, filters candidates by the
title file name (`game_scarlett_master.exe`), resolves the `larp_vm6_*`
exports from the process, and fails closed (`VM6_NOT_READY`) when they are
absent. Prototype: `F:\Downloads\AI\GTA6\larp\vm6-adapter` (separate folder,
our own code; VM6 public headers are vendored for compiling only).

The remaining step for VM6Runtime is the adapter→runtime handshake: call
`vm6_runtime_start` with a `Vm6LoaderApiV1` whose `query_title` returns the
snapshot and whose `current_title_tls` calls `larp_vm6_title_tls()`.

## Status / blockers

- VM6's acceptance matrix lists `cnf-larp` as unverified and says "LARP must
  not be started again for this release"; the VM6 repository has no license,
  so VM6Runtime.dll must not be redistributed without the owner's permission.
- Larp-side work is complete and builds (`cargo check -p larp-loader -p larp`);
  the adapter prototype builds and self-tests.
- Adoption requires the VM6 owner to re-open LARP acceptance and confirm the
  bootstrap entry convention (the exact `void*` payload of
  `vm6_adapter_prepare/arm`).
