//! 16550A UART (COM1 3F8h IRQ 4, COM2 2F8h IRQ 3). Nothing is attached:
//! transmitted bytes are dropped, loopback mode works for detection.

use std::collections::VecDeque;

pub struct Uart {
    pub base: u16,
    pub irq: u8,
    dll: u8,
    dlm: u8,
    ier: u8,
    lcr: u8,
    mcr: u8,
    scr: u8,
    fcr: u8,
    rx: VecDeque<u8>,
    thre_pending: bool,
    pub irq_line: bool,
}

impl Uart {
    pub fn new(base: u16, irq: u8) -> Uart {
        Uart {
            base,
            irq,
            dll: 0x0C,
            dlm: 0,
            ier: 0,
            lcr: 0,
            mcr: 0,
            scr: 0,
            fcr: 0,
            rx: VecDeque::new(),
            thre_pending: false,
            irq_line: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Uart::new(self.base, self.irq);
    }

    fn iir(&mut self) -> u8 {
        let fifo = if self.fcr & 1 != 0 { 0xC0 } else { 0 };
        if self.ier & 1 != 0 && !self.rx.is_empty() {
            return fifo | 0x04;
        }
        if self.ier & 2 != 0 && self.thre_pending {
            self.thre_pending = false;
            return fifo | 0x02;
        }
        fifo | 0x01
    }

    fn update_irq(&mut self) {
        let want =
            (self.ier & 1 != 0 && !self.rx.is_empty()) || (self.ier & 2 != 0 && self.thre_pending);
        // OUT2 gates the interrupt line on PC serial cards
        self.irq_line = want && self.mcr & 0x08 != 0;
    }

    pub fn read(&mut self, port: u16) -> u8 {
        let r = match port - self.base {
            0 if self.lcr & 0x80 != 0 => self.dll,
            0 => self.rx.pop_front().unwrap_or(0),
            1 if self.lcr & 0x80 != 0 => self.dlm,
            1 => self.ier,
            2 => self.iir(),
            3 => self.lcr,
            4 => self.mcr,
            5 => 0x60 | (!self.rx.is_empty()) as u8,
            6 => {
                if self.mcr & 0x10 != 0 {
                    // loopback: DTR->DSR, RTS->CTS, OUT1->RI, OUT2->DCD
                    let m = self.mcr;
                    (m & 1) << 5 | (m & 2) << 3 | (m & 4) << 4 | (m & 8) << 4
                } else {
                    0
                }
            }
            _ => self.scr,
        };
        self.update_irq();
        r
    }

    pub fn write(&mut self, port: u16, v: u8) {
        match port - self.base {
            0 if self.lcr & 0x80 != 0 => self.dll = v,
            0 => {
                if self.mcr & 0x10 != 0 {
                    self.rx.push_back(v);
                }
                self.thre_pending = true;
            }
            1 if self.lcr & 0x80 != 0 => self.dlm = v,
            1 => {
                self.ier = v & 0x0F;
                if v & 2 != 0 {
                    self.thre_pending = true;
                }
            }
            2 => {
                self.fcr = v;
                if v & 2 != 0 {
                    self.rx.clear();
                }
            }
            3 => self.lcr = v,
            4 => self.mcr = v & 0x1F,
            7 => self.scr = v,
            _ => {}
        }
        self.update_irq();
    }
}
