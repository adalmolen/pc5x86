org 100h
  mov cx,36
  push 40h
  pop es
l1: mov al,[es:6Ch]
l2: cmp al,[es:6Ch]
  je l2
  loop l1
  mov dx,msg
  mov ah,9
  int 21h
  ret
msg db 'TICKS OK',13,10,'$'
