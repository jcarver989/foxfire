use chrono::{DateTime, Utc};
use clankerdiff_core::format_age;

pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

pub(crate) fn age(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    format_age(u64::try_from(now.signed_duration_since(at).num_seconds()).unwrap_or(0))
}
