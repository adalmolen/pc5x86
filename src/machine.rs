//! The PC-5x86 machine (temporary skeleton).
use crate::bus::Bus;

pub struct Vga;
impl Vga {
    pub fn mem_read(&mut self, _a: u32) -> u8 { 0xFF }
    pub fn mem_write(&mut self, _a: u32, _v: u8) {}
    pub fn lfb_read(&mut self, _a: u32) -> u8 { 0xFF }
    pub fn lfb_write(&mut self, _a: u32, _v: u8) {}
}
pub struct Pic;
impl Pic { pub fn raise(&mut self, _i: u8) {} }
pub struct Devices { pub vga: Vga, pub pic: Pic }
impl Devices { pub fn new() -> Devices { Devices { vga: Vga, pic: Pic } } }
pub fn io_read(_b: &mut Bus, _p: u16, _sz: u8) -> u32 { 0xFFFF_FFFF }
pub fn io_write(_b: &mut Bus, _p: u16, _sz: u8, _v: u32) {}
