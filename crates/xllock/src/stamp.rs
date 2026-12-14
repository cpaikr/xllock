//! The `YYMMDD_HHMM` version stamp and the next one after it.

use std::fmt;

/// A `YYMMDD_HHMM` stamp. Fields are in significance order, so the derived
/// ordering is chronological and agrees with the text's ordering.
///
/// The date is checked as the stamp rule checks it (month 1-12, day 1-31),
/// not against the calendar, so `260231_1200` is a stamp; [`Stamp::next_minute`]
/// never produces such a date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    year: u8,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
}

impl Stamp {
    /// Parses `YYMMDD` and `HHMM` as a name writes them.
    pub fn parse(date: &str, time: &str) -> Option<Self> {
        let d = digits::<6>(date)?;
        let t = digits::<4>(time)?;
        let stamp = Self {
            year: d[0] * 10 + d[1],
            month: d[2] * 10 + d[3],
            day: d[4] * 10 + d[5],
            hour: t[0] * 10 + t[1],
            minute: t[2] * 10 + t[3],
        };
        ((1..=12).contains(&stamp.month) && (1..=31).contains(&stamp.day) && stamp.hour < 24 && stamp.minute < 60)
            .then_some(stamp)
    }

    /// The stamp for a local wall-clock time, or `None` outside 2000-2099.
    pub fn from_civil(t: jiff::civil::DateTime) -> Option<Self> {
        let year = u8::try_from(t.year().checked_sub(2000)?).ok().filter(|y| *y < 100)?;
        // Each field is in range by construction of a civil date-time.
        Some(Self {
            year,
            month: t.month().unsigned_abs(),
            day: t.day().unsigned_abs(),
            hour: t.hour().unsigned_abs(),
            minute: t.minute().unsigned_abs(),
        })
    }

    /// One minute later, rolling over into a real calendar date: a day past
    /// the month's end (including an out-of-calendar day such as 31 February)
    /// becomes the first of the next month. `None` after `991231_2359`.
    pub fn next_minute(self) -> Option<Self> {
        let mut s = self;
        s.minute += 1;
        if s.minute == 60 {
            s.minute = 0;
            s.hour += 1;
        }
        if s.hour == 24 {
            s.hour = 0;
            s.day += 1;
        }
        if s.day > days_in_month(s.year, s.month) {
            s.day = 1;
            s.month += 1;
        }
        if s.month == 13 {
            s.month = 1;
            s.year = s.year.checked_add(1).filter(|y| *y < 100)?;
        }
        Some(s)
    }

    /// The stamp for an output saved at `now` after `newest`: `now`, unless
    /// that is not later than `newest`, then one minute after `newest`.
    pub fn next_after(newest: Self, now: Self) -> Option<Self> {
        if now > newest { Some(now) } else { newest.next_minute() }
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}{:02}{:02}_{:02}{:02}", self.year, self.month, self.day, self.hour, self.minute)
    }
}

fn digits<const N: usize>(text: &str) -> Option<[u8; N]> {
    let bytes: [u8; N] = text.as_bytes().try_into().ok()?;
    bytes.iter().all(u8::is_ascii_digit).then(|| bytes.map(|b| b - b'0'))
}

const fn days_in_month(year: u8, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) => 29, // 2000-2099: every fourth year, 2000 included.
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::Stamp;

    fn s(text: &str) -> Stamp {
        let (date, time) = text.split_once('_').unwrap();
        Stamp::parse(date, time).unwrap()
    }

    #[test]
    fn parses_and_prints_as_the_name_writes_it() {
        assert_eq!(s("261210_1600").to_string(), "261210_1600");
        assert_eq!(s("000101_0000").to_string(), "000101_0000");
        for bad in ["261310_1600", "261200_1600", "261232_1600", "261210_2400", "261210_1660", "26121_1600"] {
            let (date, time) = bad.split_once('_').unwrap();
            assert_eq!(Stamp::parse(date, time), None, "{bad}");
        }
    }

    #[test]
    fn orders_chronologically() {
        assert!(s("261210_1600") < s("261210_1601"));
        assert!(s("261210_2359") < s("261211_0000"));
        assert!(s("251231_2359") < s("260101_0000"));
    }

    #[test]
    fn the_next_minute_rolls_over_into_a_real_date() {
        let cases = [
            ("261210_1600", "261210_1601"),
            ("261210_1659", "261210_1700"),
            ("261210_2359", "261211_0000"),
            ("260430_2359", "260501_0000"),
            ("261231_2359", "270101_0000"),
            ("260228_2359", "260301_0000"),
            ("280228_2359", "280229_0000"),
            ("000228_2359", "000229_0000"),
            // Not a calendar date, but a stamp: the next day is a real one.
            ("260231_2359", "260301_0000"),
            ("260231_1200", "260301_1201"),
        ];
        for (from, to) in cases {
            assert_eq!(s(from).next_minute(), Some(s(to)), "{from}");
        }
        assert_eq!(s("991231_2359").next_minute(), None);
    }

    #[test]
    fn the_next_stamp_is_now_unless_now_is_not_later() {
        assert_eq!(Stamp::next_after(s("261210_1600"), s("261210_1642")), Some(s("261210_1642")));
        assert_eq!(Stamp::next_after(s("261210_1600"), s("261210_1600")), Some(s("261210_1601")));
        assert_eq!(Stamp::next_after(s("261210_1700"), s("261210_1600")), Some(s("261210_1701")));
    }

    #[test]
    fn a_civil_time_becomes_its_minute() {
        let t = jiff::civil::date(2026, 12, 10).at(16, 5, 59, 999);
        assert_eq!(Stamp::from_civil(t), Some(s("261210_1605")));
        assert_eq!(Stamp::from_civil(jiff::civil::date(2100, 1, 1).at(0, 0, 0, 0)), None);
        assert_eq!(Stamp::from_civil(jiff::civil::date(1999, 1, 1).at(0, 0, 0, 0)), None);
    }
}
