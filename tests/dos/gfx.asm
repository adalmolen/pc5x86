org 100h
  mov ax,13h
  int 10h
  push 0A000h
  pop es
  xor di,di
  xor dx,dx
y:  xor cx,cx
x:  mov ax,cx
  add ax,dx
  stosb
  inc cx
  cmp cx,320
  jb x
  inc dx
  cmp dx,200
  jb y
  mov ah,0
  int 16h
  mov ax,4F02h
  mov bx,101h
  int 10h
  ; 640x480x256 banked: draw bands by bank
  xor dx,dx
bank: mov ax,4F05h
  xor bx,bx
  push dx
  int 10h
  pop dx
  xor di,di
  mov al,dl
  shl al,3
  mov cx,8000h
  rep stosw
  inc dx
  cmp dx,5
  jb bank
  mov ah,0
  int 16h
  mov ax,3
  int 10h
  mov ax,4C00h
  int 21h
