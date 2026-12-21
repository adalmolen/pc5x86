org 100h
; reset DSP
  mov dx,226h
  mov al,1
  out dx,al
  mov cx,100
d1: in al,dx
  loop d1
  xor al,al
  out dx,al
  mov dx,22Eh
w1: in al,dx
  test al,80h
  jz w1
  mov dx,22Ah
  in al,dx
  cmp al,0AAh
  jne fail
; hook IRQ5 (INT 0Dh)
  mov ax,250Dh
  mov dx,isr
  int 21h
  in al,21h
  and al,0DFh
  out 21h,al
; build buffer: 11025 bytes square wave (8-bit)
  mov di,buf
  mov cx,11025
  xor bx,bx
b1: mov al,40h
  test bx,16
  jz b2
  mov al,0C0h
b2: stosb
  inc bx
  loop b1
; DMA ch1 setup: physical addr
  mov ax,ds
  mov dx,ax
  shl ax,4
  shr dx,12
  add ax,buf
  adc dl,0
  mov bx,ax
  mov al,5
  out 0Ah,al
  xor al,al
  out 0Ch,al
  mov al,49h
  out 0Bh,al
  mov al,bl
  out 02h,al
  mov al,bh
  out 02h,al
  mov al,dl
  out 83h,al
  mov ax,11024
  out 03h,al
  mov al,ah
  out 03h,al
  mov al,1
  out 0Ah,al
; speaker on, rate 11025 via 41h
  mov al,0D1h
  call dsp
  mov al,41h
  call dsp
  mov al,2Bh
  call dsp
  mov al,11h
  call dsp
  mov al,14h
  call dsp
  mov ax,11024
  call dsp
  mov al,ah
  call dsp
; wait up to ~3 s for IRQ (ticks at 40:6C)
  push ds
  xor ax,ax
  mov es,ax
  mov si,[es:46Ch]
wt: sti
  hlt
  cmp byte [cs:got],0
  jne ok
  mov ax,[es:46Ch]
  sub ax,si
  cmp ax,60
  jb wt
  pop ds
fail:
  mov dx,mfail
  jmp out
ok: pop ds
  mov dx,mok
out:
  mov ah,9
  int 21h
  mov ax,4C00h
  int 21h
dsp: push ax
  push dx
  mov dx,22Ch
  mov ah,al
w2: in al,dx
  test al,80h
  jnz w2
  mov al,ah
  out dx,al
  pop dx
  pop ax
  ret
isr: push ax
  push dx
  mov dx,22Eh
  in al,dx
  mov byte [cs:got],1
  mov al,20h
  out 20h,al
  pop dx
  pop ax
  iret
got db 0
mok db 'SB16 DMA IRQ OK',13,10,'$'
mfail db 'SB16 FAIL',13,10,'$'
buf:
