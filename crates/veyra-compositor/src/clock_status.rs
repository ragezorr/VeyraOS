//! Local desktop clock. Refresh at the next wall-clock minute, not every frame.
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DAYS: [&str; 7] = ["вс", "пн", "вт", "ср", "чт", "пт", "сб"];
const MONTHS: [&str; 12] = [
    "янв.",
    "февр.",
    "мар.",
    "апр.",
    "мая",
    "июн.",
    "июл.",
    "авг.",
    "сент.",
    "окт.",
    "нояб.",
    "дек.",
];

pub(crate) struct Clock {
    next: Instant,
    pub date: String,
    pub lock_date: String,
    pub time: String,
    pub notifications: Option<veyra_shell::NotificationClock>,
}

impl Clock {
    pub fn new(now: Instant) -> Self {
        let mut clock = Self {
            next: now,
            date: String::new(),
            lock_date: String::new(),
            time: String::new(),
            notifications: None,
        };
        clock.refresh(now);
        clock
    }

    pub fn timeout(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    pub fn refresh(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let local = libc::time_t::try_from(elapsed.as_secs())
            .ok()
            .and_then(local_time);
        self.next = now + until_next_minute(elapsed, local.as_ref().map(|t| t.tm_sec));
        let (date, time) = local.as_ref().and_then(labels).unwrap_or_default();
        let lock_date = local.as_ref().and_then(lock_date).unwrap_or_default();
        let widgets = local.as_ref().and_then(|t| {
            Some(veyra_shell::NotificationClock {
                year: u16::try_from(t.tm_year.checked_add(1900)?).ok()?,
                month: u8::try_from(t.tm_mon.checked_add(1)?).ok()?,
                day: u8::try_from(t.tm_mday).ok()?,
                hour: u8::try_from(t.tm_hour).ok()?,
                minute: u8::try_from(t.tm_min).ok()?,
            })
        });
        let changed = self.date != date
            || self.lock_date != lock_date
            || self.time != time
            || self.notifications != widgets;
        self.notifications = widgets;
        self.date = date;
        self.lock_date = lock_date;
        self.time = time;
        changed
    }
}

fn until_next_minute(elapsed: Duration, local_second: Option<i32>) -> Duration {
    let seconds = local_second
        .filter(|s| (0..60).contains(s))
        .map_or(elapsed.as_secs() % 60, |s| s as u64);
    Duration::from_secs(60 - seconds) - Duration::from_nanos(u64::from(elapsed.subsec_nanos()))
}

fn local_time(epoch: libc::time_t) -> Option<libc::tm> {
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: pointers are valid for the duration of localtime_r, and POSIX
    // guarantees the caller's output struct is initialized on success.
    unsafe {
        if libc::localtime_r(&epoch, result.as_mut_ptr()).is_null() {
            None
        } else {
            Some(result.assume_init())
        }
    }
}

fn labels(t: &libc::tm) -> Option<(String, String)> {
    let day = DAYS.get(usize::try_from(t.tm_wday).ok()?)?;
    let month = MONTHS.get(usize::try_from(t.tm_mon).ok()?)?;
    Some((
        format!("{day}, {} {month}", t.tm_mday),
        format!("{:02}:{:02}", t.tm_hour, t.tm_min),
    ))
}

pub(crate) fn localized_lock_date(language:veyra_shell::LoginLanguage)->Option<String>{
    let epoch=SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs().try_into().ok()?;
    let t=local_time(epoch)?;
    language.date(t.tm_wday.try_into().ok()?,t.tm_mon.try_into().ok()?,t.tm_mday)
}
fn lock_date(t: &libc::tm) -> Option<String> {
    const WEEKDAYS: [&str; 7] = [
        "Воскресенье",
        "Понедельник",
        "Вторник",
        "Среда",
        "Четверг",
        "Пятница",
        "Суббота",
    ];
    const MONTH_GENITIVE: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let day = WEEKDAYS.get(usize::try_from(t.tm_wday).ok()?)?;
    let month = MONTH_GENITIVE.get(usize::try_from(t.tm_mon).ok()?)?;
    (1..=31)
        .contains(&t.tm_mday)
        .then(|| format!("{day}, {} {month}", t.tm_mday))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_labels_use_long_genitive_without_changing_bar() {
        let mut t: libc::tm = unsafe { std::mem::zeroed() };
        t.tm_wday = 3;
        t.tm_mon = 11;
        t.tm_mday = 23;
        assert_eq!(lock_date(&t).as_deref(), Some("Среда, 23 декабря"));
        assert_eq!(labels(&t).unwrap().0, "ср, 23 дек.");
    }

    #[test]
    fn deadlines_land_at_minute_without_polling_frames() {
        assert_eq!(
            until_next_minute(Duration::from_secs(60), Some(0)),
            Duration::from_secs(60)
        );
        assert_eq!(
            until_next_minute(Duration::from_millis(59_750), Some(59)),
            Duration::from_millis(250)
        );
        assert_eq!(
            until_next_minute(Duration::from_secs(57), Some(29)),
            Duration::from_secs(31)
        );
    }
}
