org 100h
  mov ax,13h
  int 10h
  mov dx,3C4h
  mov ax,0604h      ; chain-4 off
  out dx,ax
  mov ax,0F02h
  out dx,ax
  mov ax,0A000h
  mov es,ax
  xor di,di
  xor ax,ax
  mov cx,8000h
  rep stosw         ; clear all planes
  mov dx,3D4h
  mov ax,0014h      ; underline off
  out dx,ax
  mov ax,0E317h     ; byte mode
  out dx,ax
  ; 320x200 unchained: pixel x on plane x&3 at offset y*80 + x/4
  xor bx,bx         ; y
.y: xor cx,cx       ; x
.x: mov ax,cx
  and ax,3
  mov ah,1
  push cx
  mov cl,al
  shl ah,cl
  pop cx
  mov al,2
  mov dx,3C4h
  out dx,ax
  mov ax,bx
  mov dx,80
  mul dx
  mov di,cx
  shr di,2
  add di,ax
  mov ax,cx
  shr ax,2
  add ax,bx
  and al,3Fh
  add al,32
  stosb
  inc cx
  cmp cx,320
  jb .x
  inc bx
  cmp bx,200
  jb .y
  ; second page at offset 16000: draw a white box, then flip to it
  mov ax,0F02h
  mov dx,3C4h
  out dx,ax
  mov di,16000
  mov cx,8000
  mov al,1
  rep stosb
  mov di,16000+80*90+30
  mov bx,20
.b: mov cx,20
  mov al,15
  rep stosb
  add di,60
  dec bx
  jnz .b
  mov dx,3D4h
  mov ax,(16000/256)<<8 | 0Ch
  out dx,ax
  mov ax,(16000&255)<<8 | 0Dh
  out dx,ax
.h: hlt
  jmp .h
