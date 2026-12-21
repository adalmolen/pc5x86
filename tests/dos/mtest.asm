org 100h
  xor ax,ax
  int 33h
  call phex
  ; wait ~4 s
  xor ax,ax
  mov es,ax
  mov si,[es:46Ch]
.w: sti
  hlt
  mov ax,[es:46Ch]
  sub ax,si
  cmp ax,73
  jb .w
  mov ax,3
  int 33h
  push dx
  push bx
  mov ax,cx
  call phex
  pop bx
  pop ax
  push bx
  call phex
  pop ax
  call phex
  ret
phex: ; print AX in hex + space
  mov cx,4
.a: rol ax,4
  push ax
  and al,0Fh
  add al,'0'
  cmp al,'9'
  jbe .b
  add al,7
.b: mov dl,al
  mov ah,2
  int 21h
  pop ax
  loop .a
  mov dl,' '
  mov ah,2
  int 21h
  ret
