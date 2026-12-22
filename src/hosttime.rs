//! Host wall clock in local time without external crates: the UTC offset
//! comes from the C library (`localtime_r`) on Unix and from the Win32 API
//! on Windows.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970-01-01 in UTC.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
mod sys {
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: std::ffi::c_long,
        tm_zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    pub fn utc_offset(t: i64) -> i64 {
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        // SAFETY: localtime_r only writes into the provided struct
        let r = unsafe { localtime_r(&t, &mut tm) };
        if r.is_null() { 0 } else { tm.tm_gmtoff as i64 }
    }
}

#[cfg(windows)]
mod sys {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        dow: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(st: *mut SystemTime);
        fn GetSystemTime(st: *mut SystemTime);
    }
    pub fn utc_offset(_t: i64) -> i64 {
        let mut l = SystemTime::default();
        let mut u = SystemTime::default();
        // SAFETY: both calls only fill the given structs
        unsafe {
            GetLocalTime(&mut l);
            GetSystemTime(&mut u);
        }
        let secs = |s: &SystemTime| {
            super::days_from_civil(s.year as i64, s.month as i64, s.day as i64) * 86400
                + s.hour as i64 * 3600
                + s.minute as i64 * 60
                + s.second as i64
        };
        let d = secs(&l) - secs(&u);
        // round to a quarter of an hour
        (d + 450).div_euclid(900) * 900
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    pub fn utc_offset(_t: i64) -> i64 {
        0
    }
}

/// Local time now, as seconds since 1970 in the local time zone.
pub fn local_now() -> i64 {
    let t = unix_now();
    t + sys::utc_offset(t)
}

/// Days since 1970-01-01 of a civil date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date of a day count since 1970: (year, month, day).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Broken-down time: (year, month, day, hour, minute, second, weekday 0=Sunday).
pub fn split(t: i64) -> (i64, i64, i64, i64, i64, i64, i64) {
    let days = t.div_euclid(86400);
    let s = t.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let wd = (days + 4).rem_euclid(7);
    (y, m, d, s / 3600, s / 60 % 60, s % 60, wd)
}

/// Offset of local time from UTC in seconds at the given moment.
pub fn utc_offset(t: i64) -> i64 {
    sys::utc_offset(t)
}
