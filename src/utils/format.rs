//! Numbers as people read them.

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Drum hits are short, so anything under a minute shows hundredths.
pub fn duration(millis: Option<u64>) -> String {
    match millis {
        None => "unknown".to_owned(),
        Some(ms) if ms < 60_000 => format!("{:.2} s", ms as f64 / 1000.0),
        Some(ms) => format!("{}:{:02}", ms / 60_000, ms / 1000 % 60),
    }
}

/// How long ago something happened, given both times in seconds.
pub fn ago(then: i64, now: i64) -> String {
    let minutes = (now - then).max(0) / 60;
    let count = |number: i64, one, many| format!("{} ago", count(number as usize, one, many));
    match minutes {
        0 => "just now".to_owned(),
        1..60 => count(minutes, "minute", "minutes"),
        60..1440 => count(minutes / 60, "hour", "hours"),
        _ => count(minutes / 1440, "day", "days"),
    }
}

/// "1 sample", "2,500 samples".
pub fn count(number: usize, one: &str, many: &str) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped} {}", if number == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_naturally() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(22_128), "22 KB");
        assert_eq!(size(1_572_864), "1.5 MB");
        assert_eq!(duration(Some(499)), "0.50 s");
        assert_eq!(duration(Some(65_000)), "1:05");
        assert_eq!(ago(100, 90), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7300), "2 hours ago");
        assert_eq!(ago(0, 200_000), "2 days ago");
        assert_eq!(count(1, "sample", "samples"), "1 sample");
        assert_eq!(count(1234567, "sample", "samples"), "1,234,567 samples");
    }
}
