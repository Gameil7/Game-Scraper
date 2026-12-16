//! Release dates are stored as ISO `YYYY-MM-DD`, whatever the store displays.

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn is_leap(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn valid(year: u32, month: u32, day: u32) -> Option<String> {
    let ok = (1000..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in(year, month)).contains(&day);
    ok.then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// "jan", "Sept", "April" -> 1..=12. Needs at least three letters.
fn month_number(word: &str) -> Option<u32> {
    let word = word.trim_end_matches('.').to_lowercase();
    if word.len() < 3 || !word.is_ascii() {
        return None;
    }
    let word = if word == "sept" {
        "sep".to_owned()
    } else {
        word
    };
    let index = MONTHS.iter().position(|m| m.starts_with(word.as_str()))?;
    Some(index as u32 + 1)
}

fn number(token: &str) -> Option<u32> {
    (!token.is_empty() && token.len() <= 4 && token.bytes().all(|b| b.is_ascii_digit()))
        .then(|| token.parse().ok())?
}

/// Converts a displayed full date to `YYYY-MM-DD`.
///
/// Understands ISO dates (with an optional time), `2023/03/12`, `18 Apr, 2011`,
/// `Apr 18, 2011`, `12 March 2023 @ 14:02 UTC` and similar. Returns `None` for
/// anything that is not a complete, valid date, such as `Coming soon`,
/// `Q3 2024` or `Apr 2011`, rather than guessing.
pub fn iso_date(raw: &str) -> Option<String> {
    let text = raw.trim();

    // Numeric forms: year first, then month, then day.
    let numeric: Vec<&str> = text.split(['-', '/', '.']).map(str::trim).collect();
    if numeric.len() == 3 && numeric[0].len() == 4 && numeric[0].bytes().all(|b| b.is_ascii_digit())
    {
        // The day may be followed by a time ("2020-10-30 00:00:00", "2020-10-30T00:00:00Z").
        let day = numeric[2].split([' ', 'T']).next()?;
        return valid(number(numeric[0])?, number(numeric[1])?, number(day)?);
    }

    // Written forms: a month name, a day and a year in any of the usual orders.
    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '@'))
        .filter(|t| !t.is_empty())
        .collect();
    let (mut year, mut month, mut day) = (None, None, None);
    for token in tokens.iter().take(4) {
        let stripped = token.trim_end_matches(['.', ',']);
        let ordinal = stripped
            .trim_end_matches("st")
            .trim_end_matches("nd")
            .trim_end_matches("rd")
            .trim_end_matches("th");
        if let Some(m) = month_number(stripped) {
            month.get_or_insert(m);
        } else if let Some(n) = number(ordinal) {
            if ordinal.len() == 4 {
                year.get_or_insert(n);
            } else {
                day.get_or_insert(n);
            }
        }
    }
    valid(year?, month?, day?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_the_formats_the_stores_use() {
        for (input, expected) in [
            ("18 Apr, 2011", "2011-04-18"),
            ("Apr 18, 2011", "2011-04-18"),
            ("18 April 2011", "2011-04-18"),
            ("April 18, 2011", "2011-04-18"),
            ("Sept 5, 2020", "2020-09-05"),
            ("Mar 12, 2023", "2023-03-12"),
            ("12 March 2023 @ 14:02 UTC", "2023-03-12"),
            ("3 January 2021 @ 10:00 UTC", "2021-01-03"),
            ("1st May 2019", "2019-05-01"),
            ("2020-10-30", "2020-10-30"),
            ("2020-10-30 00:00:00", "2020-10-30"),
            ("2020-10-30T08:00:00Z", "2020-10-30"),
            ("2020/1/5", "2020-01-05"),
            ("2020.10.30", "2020-10-30"),
            ("  2024-02-29  ", "2024-02-29"),
        ] {
            assert_eq!(iso_date(input).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn incomplete_or_invalid_dates_are_rejected_not_guessed() {
        for input in [
            "",
            "Coming soon",
            "To be announced",
            "Q3 2024",
            "Apr 2011",
            "2011",
            "2023-13-01",
            "2023-02-29",
            "2023-04-31",
            "32 Jan 2020",
            "0 Jan 2020",
            "Foo 12, 2020",
            "12 Mar",
            "2020-10",
            "99-01-01",
            "2011年4月18日",
        ] {
            assert_eq!(iso_date(input), None, "{input:?}");
        }
        assert_eq!(
            iso_date("2000-02-29").as_deref(),
            Some("2000-02-29"),
            "400-year leap rule"
        );
        assert_eq!(iso_date("1900-02-29"), None, "100-year rule");
    }
}
