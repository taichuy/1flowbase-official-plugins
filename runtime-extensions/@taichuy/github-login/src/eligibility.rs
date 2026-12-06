use serde_json::Value;
use time::{format_description::well_known::Rfc3339, Date, Month, OffsetDateTime, UtcOffset};

pub(crate) fn evaluate(minimum_years: u32, profile: &Value, now_unix: i64) -> bool {
    let Some(created) = profile
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
    else {
        return false;
    };
    let Ok(now) = OffsetDateTime::from_unix_timestamp(now_unix) else {
        return false;
    };
    if created > now {
        return false;
    }
    let created = created.to_offset(UtcOffset::UTC).date();
    let anniversary = i32::try_from(minimum_years)
        .ok()
        .and_then(|years| created.year().checked_add(years))
        .and_then(|year| {
            // A February 29 account reaches its anniversary on February 28 in a non-leap year.
            Date::from_calendar_date(year, created.month(), created.day())
                .ok()
                .or_else(|| {
                    (created.month() == Month::February && created.day() == 29)
                        .then(|| Date::from_calendar_date(year, Month::February, 28).ok())
                        .flatten()
                })
        });
    anniversary.is_some_and(|day| now.date() >= day)
}
