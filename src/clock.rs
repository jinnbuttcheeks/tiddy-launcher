//! Local wall-clock time, read from Windows.

use windows::Win32::System::SystemInformation::GetLocalTime;

/// The current local date and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday.
    pub weekday: u32,
    pub day: u32,
    /// 1 is January.
    pub month: u32,
}

impl Now {
    /// Reads the system's local time.
    pub fn read() -> Self {
        // SAFETY: GetLocalTime takes no arguments and returns a plain struct.
        let t = unsafe { GetLocalTime() };
        Self {
            hour: t.wHour.into(),
            minute: t.wMinute.into(),
            second: t.wSecond.into(),
            weekday: t.wDayOfWeek.into(),
            day: t.wDay.into(),
            month: t.wMonth.into(),
        }
    }

    /// Twelve-hour time such as `7:42 PM`.
    pub fn time_text(&self) -> String {
        let suffix = if self.hour < 12 { "AM" } else { "PM" };
        let hour = match self.hour % 12 {
            0 => 12,
            h => h,
        };
        format!("{hour}:{:02} {suffix}", self.minute)
    }

    /// A date such as `Sunday, December 13`.
    pub fn date_text(&self) -> String {
        const DAYS: [&str; 7] = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let day = DAYS[(self.weekday % 7) as usize];
        let month = MONTHS[((self.month.max(1) - 1) % 12) as usize];
        format!("{day}, {month} {}", self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u32, minute: u32) -> Now {
        Now {
            hour,
            minute,
            second: 0,
            weekday: 0,
            day: 13,
            month: 12,
        }
    }

    #[test]
    fn time_text_uses_twelve_hour_clock() {
        assert_eq!(at(0, 5).time_text(), "12:05 AM");
        assert_eq!(at(12, 0).time_text(), "12:00 PM");
        assert_eq!(at(19, 42).time_text(), "7:42 PM");
    }

    #[test]
    fn date_text_names_day_and_month() {
        assert_eq!(at(1, 0).date_text(), "Sunday, December 13");
    }
}
