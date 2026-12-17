/* Pin the hot VM dispatch loop and out-of-line fast-path callees into a
 * 4 KiB-aligned executable section placed ahead of `.text` on Linux ELF builds.
 *
 * Placing `.text.qjs_hot` before `.text` keeps `run_frame_dispatch_fast` at
 * exact `+0x000` (`addr % 4096 == 0`, `addr % 64 == 0`, `addr % 32 == 0`),
 * isolating hot x86_64 32B/64B fetch-window phases from CRT/PLT growth,
 * `#[cold]` `.text.unlikely.*` growth, Cargo crate-metadata hash changes, and
 * edits to unrelated crates under `lto = "fat"` + `codegen-units = 1`.
 */
SECTIONS
{
  .text.qjs_hot : ALIGN(4096)
  {
    *(.qjs_hot.000_dispatch_fast)
    *(SORT(.qjs_hot.*))
  }
}
INSERT BEFORE .text;
