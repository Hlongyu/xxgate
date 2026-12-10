//! Retry advice is metadata, never permission to replay a request.
use chrono::{DateTime, Utc};
use http::HeaderMap;

pub fn from_headers(headers: &HeaderMap) -> Option<u64> {
    let single = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let value = values.next()?;
        if values.next().is_some() {
            return None;
        }
        value.to_str().ok()
    };
    from_values(single("retry-after-ms"), single("retry-after"))
}

pub fn from_values(milliseconds: Option<&str>, retry_after: Option<&str>) -> Option<u64> {
    if let Some(delay) = milliseconds.and_then(|s| duration_ms(s, 1.0)) {
        return Some(delay);
    }
    let value = retry_after?.trim();
    duration_ms(value, 1000.0).or_else(|| {
        let date = DateTime::parse_from_rfc2822(value).ok()?;
        Some(
            (date.with_timezone(&Utc) - Utc::now())
                .num_milliseconds()
                .max(0) as u64,
        )
    })
}

fn duration_ms(value: &str, multiplier: f64) -> Option<u64> {
    let value = value.trim();
    // Decimal delay only; reject exponent, signs, NaN and infinities.
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let delay = value.parse::<f64>().ok()? * multiplier;
    (delay.is_finite() && delay >= 0.0 && delay < u64::MAX as f64).then(|| delay.ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn delays_support_decimals_dates_and_reject_invalid_values() {
        assert_eq!(from_values(None, Some("1.25")), Some(1250));
        assert_eq!(from_values(Some("12.1"), Some("4")), Some(13));
        assert_eq!(
            from_values(None, Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            Some(0)
        );
        for value in [
            "NaN",
            "inf",
            "-1",
            "1e20",
            "1.2.3",
            "",
            "999999999999999999999999999999",
        ] {
            assert_eq!(from_values(None, Some(value)), None, "{value}");
        }
        let mut headers = HeaderMap::new();
        headers.append("retry-after", HeaderValue::from_static("1"));
        headers.append("retry-after", HeaderValue::from_static("2"));
        assert_eq!(from_headers(&headers), None);
    }
}
