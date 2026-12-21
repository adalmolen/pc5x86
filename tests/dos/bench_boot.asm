org 7C00h
bits 16
  cli
  xor ax,ax
  mov ds,ax
  mov ss,ax
  mov sp,7C00h
  sti
  mov eax,[46Ch]
  mov [t0],eax
  mov ax,2000h
  mov es,ax
  mov ebp,30000
outer:
  mov cx,1000
  xor si,si
  mov ebx,12345
l1:
  mov eax,ebx
  shl eax,3
  add eax,ebx
  xor eax,0x5a5a
  mov [es:si],eax
  add ebx,[es:si]
  inc si
  and si,0x3ff
  call sub1
  dec cx
  jnz l1
  push ds
  push es
  pop ds
  xor si,si
  mov di,0x8000
  mov cx,256
  rep movsw
  pop ds
  dec ebp
  jnz outer
  mov eax,[46Ch]
  sub eax,[t0]
  mov ebx,10
  xor cx,cx
.a: xor edx,edx
  div ebx
  push dx
  inc cx
  test eax,eax
  jnz .a
.b: pop ax
  add al,'0'
  mov ah,0Eh
  xor bx,bx
  int 10h
  loop .b
  mov si,msg
.c: lodsb
  test al,al
  jz .h
  mov ah,0Eh
  int 10h
  jmp .c
.h: hlt
  jmp .h
sub1:
  push bx
  movzx bx,al
  imul bx,bx,3
  cmp bx,100
  jb .s
  sub bx,50
.s:
  pop bx
  ret
msg db ' ticks BENCH DONE',0
t0 dd 0
times 510-($-$$) db 0
dw 0AA55h
