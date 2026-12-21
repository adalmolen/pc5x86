//! NE2000-compatible network card and the user-mode NAT (to be written).

use crate::bus::Bus;
use crate::machine::Devices;

pub fn reset(_d: &mut Devices) {}

pub fn ne2000_read(_b: &mut Bus, _port: u16) -> u8 {
    0xFF
}

pub fn ne2000_write(_b: &mut Bus, _port: u16, _v: u8) {}
