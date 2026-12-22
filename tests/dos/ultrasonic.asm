org 100h
  mov al,0B6h
  out 43h,al
  mov ax,40        ; 29.8 kHz
  out 42h,al
  mov al,ah
  out 42h,al
  in al,61h
  or al,3
  out 61h,al
.h: hlt
  jmp .h
