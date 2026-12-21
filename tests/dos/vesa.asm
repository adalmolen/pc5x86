; VESA.COM mmm : set VESA mode mmm (hex), draw a test pattern with banked writes, wait
org 100h
  mov si,81h
  xor bx,bx
.p: lodsb
  cmp al,13
  je .d
  cmp al,' '
  je .p
  sub al,'0'
  cmp al,9
  jbe .n
  and al,0DFh
  sub al,7
.n: shl bx,4
  or bl,al
  jmp .p
.d: mov [mode],bx
  mov ax,4F01h
  mov cx,bx
  mov di,info
  int 10h
  cmp ax,004Fh
  jne fail
  mov ax,4F02h
  mov bx,[mode]
  int 10h
  cmp ax,004Fh
  jne fail
  ; granularity in KB -> bank step = 64/gran
  mov ax,64
  xor dx,dx
  div word [info+4]
  mov [bstep],ax
  movzx eax,word [info+10h]   ; bytes per line
  mov [pitch],eax
  mov al,[info+19h]           ; bits per pixel
  mov [bpp],al
  movzx ecx,word [info+14h]   ; height
  mov [h],cx
  mov cx,[info+12h]
  mov [w],cx
  mov ax,0A000h
  mov es,ax
  xor ebp,ebp                 ; y
.y: xor ecx,ecx               ; x
.x: ; colour
  mov eax,ecx
  xor eax,ebp
  cmp byte [bpp],8
  je .c8
  ; 16 bit: r = x/25, g = y/10, b = (x^y)
  mov eax,ecx
  shr eax,5
  and eax,1Fh
  shl eax,11
  mov ebx,ebp
  shr ebx,3
  and ebx,3Fh
  shl ebx,5
  or eax,ebx
  mov ebx,ecx
  xor ebx,ebp
  shr ebx,2
  and ebx,1Fh
  or eax,ebx
  mov edi,ecx
  shl edi,1
  jmp .w
.c8: mov edi,ecx
  shr eax,3
  ; eax = colour
.w: push eax
  mov eax,ebp
  mul dword [pitch]
  add edi,eax                 ; linear offset
  mov eax,edi
  shr eax,16                  ; 64K bank
  mul word [bstep]
  cmp ax,[curbank]
  je .nb
  mov [curbank],ax
  mov dx,ax
  push cx
  mov ax,4F05h
  xor bx,bx
  int 10h
  pop cx
.nb: pop eax
  and edi,0FFFFh
  cmp byte [bpp],8
  je .s8
  mov [es:di],ax
  jmp .nx
.s8: mov [es:di],al
.nx: inc ecx
  cmp cx,[w]
  jb .x
  inc ebp
  cmp bp,[h]
  jb .y
.hang: hlt
  jmp .hang
fail: mov dx,msg
  mov ah,9
  int 21h
  ret
msg db 'VESA FAIL$'
mode dw 0
bstep dw 0
curbank dw 0FFFFh
pitch dd 0
bpp db 0
w dw 0
h dw 0
info times 256 db 0
