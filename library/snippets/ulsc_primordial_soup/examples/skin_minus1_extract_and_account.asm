; === Skin -1 (Assembly & Pi_0 Silicon Capsule) for `net.wire_graph::extract_and_account` ===
; CodeSize=52B | NominalWCET=24 cyc | ElidedGuards=2 | Clobbers={rax, rcx, eflags} | Flags=0x3f
  0x00: 4883fe08        cmp rsi, 0x8                      ; sets CF=1 if buf_len < 8
  0x04: 7220            jb +32                            ; -> 0x26 (.fail_trunc)
  0x06: 813f42434b4e    cmp DWORD PTR [rdi], 0x4e4b4342   ; QF_LIA elided slice check #1
  0x0c: 751f            jne +31                           ; -> 0x2d (.fail_magic)
  0x0e: 0fb74704        movzx eax, WORD PTR [rdi+0x4]     ; QF_LIA elided slice check #2
  0x12: 488d4808        lea rcx, [rax+0x8]
  0x16: 4839ce          cmp rsi, rcx                      ; sets CF=1 if buf_len < 8 + pay_len
  0x19: 720b            jb +11                            ; -> 0x26 (.fail_trunc)
  0x1b: 4883420001      add QWORD PTR [rdx+0x0], 0x1      ; static_mono Telemetry.frames_ok++
  0x20: 48014208        add QWORD PTR [rdx+0x8], rax      ; static_mono Telemetry.bytes_ok += pay_len
  0x24: f8              clc                               ; CF = 0 (Success)
  0x25: c3              ret
  ; --- Cold out-of-line error tails (0 B .eh_frame unwind metadata) ---
  0x26: b801000000      mov eax, 0x1                      ; WIRE_ERR_TRUNCATED
  0x2b: f9              stc                               ; CF = 1 (Error)
  0x2c: c3              ret
  0x2d: b802000000      mov eax, 0x2                      ; WIRE_ERR_BAD_MAGIC
  0x32: f9              stc                               ; CF = 1 (Error)
  0x33: c3              ret
