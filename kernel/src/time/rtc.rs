//! CMOS gerçek zamanlı saat (RTC).

use crate::arch::port::Port8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn read_reg(reg: u8) -> u8 {
    unsafe {
        Port8::new(0x70).write(0x80 | reg); // bit 7: NMI kapalı
        Port8::new(0x71).read()
    }
}

fn update_in_progress() -> bool {
    read_reg(0x0A) & 0x80 != 0
}

fn read_raw(century_reg: u8) -> [u8; 7] {
    while update_in_progress() {
        core::hint::spin_loop();
    }
    [
        read_reg(0x00),
        read_reg(0x02),
        read_reg(0x04),
        read_reg(0x07),
        read_reg(0x08),
        read_reg(0x09),
        if century_reg != 0 {
            read_reg(century_reg)
        } else {
            0
        },
    ]
}

/// RTC'den tarih/saati okur (UTC kabul edilir).
pub fn read(century_reg: u8) -> DateTime {
    // Güncelleme sırasında okumamak için iki ardışık okuma aynı olana kadar tekrarla.
    let mut last = read_raw(century_reg);
    loop {
        let now = read_raw(century_reg);
        if now == last {
            break;
        }
        last = now;
    }
    let [
        mut sec,
        mut min,
        mut hour,
        mut day,
        mut month,
        mut year,
        mut century,
    ] = last;
    let status_b = read_reg(0x0B);
    let bcd = status_b & 0x04 == 0;
    let pm = hour & 0x80 != 0;
    hour &= 0x7F;
    if bcd {
        let f = |v: u8| (v & 0x0F) + (v >> 4) * 10;
        sec = f(sec);
        min = f(min);
        hour = f(hour);
        day = f(day);
        month = f(month);
        year = f(year);
        century = f(century);
    }
    if status_b & 0x02 == 0 && pm {
        hour = (hour + 12) % 24;
    }
    let full_year = if century != 0 {
        century as u16 * 100 + year as u16
    } else {
        2000 + year as u16
    };
    DateTime {
        year: full_year,
        month,
        day,
        hour,
        minute: min,
        second: sec,
    }
}

fn write_reg(reg: u8, v: u8) {
    unsafe {
        Port8::new(0x70).write(0x80 | reg);
        Port8::new(0x71).write(v);
    }
}

/// RTC'ye tarih/saat yazar (UTC). Saatin kipine (BCD/ikili, 12/24 saat)
/// uyulur; yazma sırasında güncelleme durdurulur (SET biti).
pub fn write(dt: DateTime, century_reg: u8) {
    crate::arch::without_interrupts(|| {
        let b = read_reg(0x0B);
        let bcd = b & 0x04 == 0;
        let h24 = b & 0x02 != 0;
        let enc = |v: u8| if bcd { ((v / 10) << 4) | (v % 10) } else { v };
        let hour = if h24 {
            enc(dt.hour)
        } else {
            let h12 = match dt.hour % 12 {
                0 => 12,
                h => h,
            };
            enc(h12) | if dt.hour >= 12 { 0x80 } else { 0 }
        };
        write_reg(0x0B, b | 0x80); // SET: güncellemeyi durdur
        write_reg(0x00, enc(dt.second));
        write_reg(0x02, enc(dt.minute));
        write_reg(0x04, hour);
        write_reg(0x07, enc(dt.day));
        write_reg(0x08, enc(dt.month));
        write_reg(0x09, enc((dt.year % 100) as u8));
        if century_reg != 0 {
            write_reg(century_reg, enc((dt.year / 100) as u8));
        }
        write_reg(0x0B, b & !0x80);
    });
}

impl DateTime {
    /// 1970-01-01'den bu yana geçen saniye.
    pub fn to_unix(&self) -> u64 {
        let (y, m) = if self.month <= 2 {
            (self.year as i64 - 1, self.month as i64 + 12)
        } else {
            (self.year as i64, self.month as i64)
        };
        // Gün sayısı (Howard Hinnant'ın algoritması)
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m - 3) + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        (days * 86_400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64)
            as u64
    }

    pub fn from_unix(t: u64) -> Self {
        let days = (t / 86_400) as i64;
        let secs = t % 86_400;
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        DateTime {
            year: (if m <= 2 { y + 1 } else { y }) as u16,
            month: m as u8,
            day: d as u8,
            hour: (secs / 3600) as u8,
            minute: (secs / 60 % 60) as u8,
            second: (secs % 60) as u8,
        }
    }
}

impl core::fmt::Display for DateTime {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(
            f,
            "{:02}.{:02}.{:04} {:02}:{:02}:{:02}",
            self.day, self.month, self.year, self.hour, self.minute, self.second
        )
    }
}
