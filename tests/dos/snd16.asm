org 100h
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
  mov ax,250Dh
  mov dx,isr
  int 21h
  in al,21h
  and al,0DFh
  out 21h,al
; buffer at 3000:0000 (phys 30000h), 22050 words square wave, period 100
  push es
  mov ax,3000h
  mov es,ax
  xor di,di
  mov cx,22050
  xor bx,bx
b1: mov ax,-8000
  cmp bx,50
  jb b2
  mov ax,8000
b2: stosw
  inc bx
  cmp bx,100
  jb b3
  xor bx,bx
b3: loop b1
  pop es
; DMA ch5: word address 30000h>>1 = 18000h -> low 16 bits 8000h, page 03h (bits 23-17 = 1 -> page reg value 02h? use phys>>16 & FEh)
  mov al,5           ; mask ch5 (bit2 + ch1)
  out 0D4h,al
  xor al,al
  out 0D8h,al
  mov al,49h         ; single, read (mem->dev), ch1 of 2nd controller
  out 0D6h,al
  mov al,00h         ; word address low = (30000h>>1)&FFFFh = 8000h
  out 0C4h,al
  mov al,80h
  out 0C4h,al
  mov al,02h         ; page: phys bits 23-16 with bit 16 ignored
  out 8Bh,al
  mov ax,22049
  out 0C6h,al
  mov al,ah
  out 0C6h,al
  mov al,1
  out 0D4h,al
  mov al,0D1h
  call dsp
  mov al,41h
  call dsp
  mov al,0ACh
  call dsp
  mov al,44h
  call dsp
  mov al,0B0h
  call dsp
  mov al,10h
  call dsp
  mov ax,22049
  call dsp
  mov al,ah
  call dsp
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
  mov ah,9
  int 21h
; OPL3 tone on channel 0 for ~1 s
  mov si,oplt
o1: lodsw
  cmp ax,0FFFFh
  je o2
  call opl
  jmp o1
o2: xor ax,ax
  mov es,ax
  mov si,[es:46Ch]
o3: sti
  hlt
  mov ax,[es:46Ch]
  sub ax,si
  cmp ax,18
  jb o3
  mov ax,0011h       ; key off (B0 = 11h)
  mov ah,0B0h
  mov al,11h
  call opl
  mov dx,mopl
out:
  mov ah,9
  int 21h
  mov ax,4C00h
  int 21h
opl: ; ah=reg al=val
  push dx
  push ax
  mov dx,388h
  mov al,ah
  out dx,al
  in al,dx
  in al,dx
  inc dx
  pop ax
  out dx,al
  mov cx,30
.w: in al,dx
  loop .w
  pop dx
  ret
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
  mov dx,22Fh
  in al,dx
  mov byte [cs:got],1
  mov al,20h
  out 20h,al
  pop dx
  pop ax
  iret
got db 0
oplt dw 2001h,4010h,60F0h,8077h,0A098h,2301h,4300h,63F0h,8377h,0C030h,0B031h,0FFFFh
mok db 'SB16 16-BIT DMA IRQ OK',13,10,'$'
mopl db 'OPL TONE DONE',13,10,'$'
mfail db 'SB16 FAIL',13,10,'$'
