/* Release builds use panic=abort, so DWARF unwind tables only cost
 * bytes: nothing unwinds, and a panic prints its message and aborts
 * (a RUST_BACKTRACE=1 backtrace just comes out empty). The precompiled
 * std still ships .eh_frame in every object and --gc-sections does not
 * drop it, hence this discard. Measured on the x86_64 GNU artifact:
 * .eh_frame 89 KiB + .eh_frame_hdr 13 KiB + .gcc_except_table 5 KiB.
 * INSERT keeps the linker's default script and only adds the discard.
 * musl's crtbegin __do_fini references its own .eh_frame, so that one
 * input section (76 bytes) is kept or the static link fails. */
SECTIONS {
  .eh_frame : {
    *crtbegin.o(.eh_frame)
    *crtbeginS.o(.eh_frame)
  }
  /DISCARD/ : {
    *(.eh_frame)
    *(.eh_frame_hdr)
    *(.gcc_except_table)
    *(.gcc_except_table.*)
  }
}
INSERT AFTER .rodata;
