; memcpy, replacing llvm-mos libc's, which steps both pointers and the count a byte at a time
; (about 38 cycles a byte). This one walks Y through a page instead: about 14 cycles a byte for
; whole pages, 19 for the rest.
;
; Copies forwards, lowest address first: libc's memmove calls memcpy for overlapping copies
; whose destination is below their source, which only a forward copy gets right.

    .zeropage __rc2, __rc3, __rc4, __rc5, __rc6, __rc7, __rc8

; void* memcpy(void* destination, const void* source, size_t count)
; destination in __rc2/__rc3, source in __rc4/__rc5, count in A (low) and X (high).
; Returns destination, in __rc2/__rc3, which it leaves alone.
    .section .text.memcpy,"ax",@progbits
    .globl memcpy
memcpy:
    sta __rc8                   ; the bytes after the whole pages
    lda __rc2
    sta __rc6
    lda __rc3
    sta __rc7                   ; __rc6/__rc7 walk the destination
    ldy #0
    txa
    beq 2f

1:  lda (__rc4),y               ; X whole pages, 4 bytes a pass: 256 is a multiple of 4
    sta (__rc6),y
    iny
    lda (__rc4),y
    sta (__rc6),y
    iny
    lda (__rc4),y
    sta (__rc6),y
    iny
    lda (__rc4),y
    sta (__rc6),y
    iny
    bne 1b
    inc __rc5
    inc __rc7
    dex
    bne 1b

2:  lda __rc8                   ; Y is 0
    beq 4f
3:  lda (__rc4),y
    sta (__rc6),y
    iny
    cpy __rc8
    bne 3b
4:  rts
