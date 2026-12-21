org 100h
  ; track info for track 2
  mov byte [cb],0Bh
  mov byte [cb+1],2
  mov word [ioh+14],cb
  mov [ioh+16],cs
  mov word [ioh+18],7
  mov ax,1510h
  mov cx,17          ; R:
  push cs
  pop es
  mov bx,ioh
  int 2Fh
  test word [ioh+3],8000h
  jnz fail
  mov eax,[cb+2]     ; red book start of track 2
  mov [play+14],eax
  mov ax,1510h
  mov cx,17
  mov bx,play
  int 2Fh
  test word [play+3],8000h
  jnz fail
  mov dx,mok
  mov ah,9
  int 21h
  ret
fail: mov dx,mfail
  mov ah,9
  int 21h
  ret
ioh: db 26,0,3
  dw 0
  times 8 db 0
  db 0
  dd 0
  dw 7
  dw 0
  dd 0
play: db 22,0,84h
  dw 0
  times 8 db 0
  db 1
  dd 0
  dd 225
cb: times 8 db 0
mok db 'CD PLAY STARTED',13,10,'$'
mfail db 'CD PLAY FAIL',13,10,'$'
