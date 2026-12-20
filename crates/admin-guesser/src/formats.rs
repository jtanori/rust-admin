use crate::FieldFormat;

pub(crate) fn hint(value: &str) -> Option<FieldFormat> {
    if is_date(value.as_bytes()) {
        Some(FieldFormat::Date)
    } else if is_datetime(value) {
        Some(FieldFormat::DateTime)
    } else if is_email(value) {
        Some(FieldFormat::Email)
    } else if is_http_url(value) {
        Some(FieldFormat::Url)
    } else {
        None
    }
}

fn is_http_url(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    // The WHATWG parser repairs a missing authority separator; don't assign
    // a format hint to a sample that needed that repair.
    !rest.starts_with('/')
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
        && url::Url::parse(value).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

fn decimal(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0, |value, &digit| {
        digit
            .is_ascii_digit()
            .then(|| value * 10 + u32::from(digit - b'0'))
    })
}

fn is_date(bytes: &[u8]) -> bool {
    let [year @ .., b'-', m1, m2, b'-', d1, d2] = bytes else {
        return false;
    };
    if year.len() != 4 {
        return false;
    }
    let (Some(year), Some(month), Some(day)) =
        (decimal(year), decimal(&[*m1, *m2]), decimal(&[*d1, *d2]))
    else {
        return false;
    };
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return false,
    };
    year != 0 && (1..=last).contains(&day)
}

fn is_datetime(value: &str) -> bool {
    // Conservative RFC 3339 subset: require date, seconds and a time zone.
    let bytes = value.as_bytes();
    if bytes.get(10) != Some(&b'T') || !is_date(&bytes[..10]) {
        return false;
    }
    let [h1, h2, b':', m1, m2, b':', s1, s2, tail @ ..] = &bytes[11..] else {
        return false;
    };
    let bounded = |pair: [u8; 2], limit| decimal(&pair).is_some_and(|n| n < limit);
    if !bounded([*h1, *h2], 24) || !bounded([*m1, *m2], 60) || !bounded([*s1, *s2], 60) {
        return false;
    }
    let zone = if let [b'.', rest @ ..] = tail {
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return false;
        }
        &rest[digits..]
    } else {
        tail
    };
    match zone {
        [b'Z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => bounded([*h1, *h2], 24) && bounded([*m1, *m2], 60),
        _ => false,
    }
}

fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !local.split('.').any(str::is_empty)
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(&b))
        && domain.rsplit_once('.').is_some_and(|(_, suffix)| {
            suffix.len() >= 2 && suffix.bytes().all(|b| b.is_ascii_alphabetic())
        })
        && domain.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
