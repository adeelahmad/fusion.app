//! The code in an email that's sent to be typed somewhere ("Your verification code is 482 913"), found by rules so it can
//! be copied without opening the email (ADR-204). A code is only shown while it's new ([`crate::boxes`]).

use std::sync::LazyLock;

use regex::Regex;

use crate::parse::Email;

/// Words that say there's such a code, in the languages Fusion's users' banks and shops write in.
const SAYS: &str = r"(?ix)
    \b(?: (?:verification|security|confirmation|authentication|authorisation|authorization|login|log-in|sign-in|signin
            |access|one[\ -]time|single[\ -]use|temporary|two[\ -]factor|2fa|otp|sms) \s (?:pass)?(?:code|pin|password)
        | passcode | otp | your \s (?:[\w-]+ \s){0,2} code | code \s (?:is|below) | (?:enter|use|type) \s (?:this|the|your)? \s? code
        | c[oó]digo \s de \s (?:verificaci[oó]n|seguridad|acceso|verifica[cç][aã]o|seguran[cç]a)
        | code \s de \s (?:v[eé]rification|s[eé]curit[eé]|confirmation|connexion)
        | (?:best[aä]tigungs|verifizierungs|sicherheits|anmelde)code | codice \s di \s (?:verifica|sicurezza|accesso)
    )\b
    | 验证码 | 驗證碼 | 確認コード | 認証コード | 인증번호 | رمز \s التحقق | کوڈ | सत्यापन \s कोड | ਕੋਡ";

/// What's a code of another kind: nothing to type to get in.
const NOT: &str = r"(?i)\b(?:discount|promo(?:tion(?:al)?)?|coupon|voucher|gift|referral|post(?:al)?|zip|area|country|error|source|dress|booking|order)\s?codes?\b";

/// What a code looks like: 4 to 8 digits, three and three, or 6 to 8 capitals and digits; `G-` before it is Google's.
const LOOKS: &str = r"\b(?:[A-Z]-)?(\d{3}[ -]\d{3}|\d{4,8}|[A-Z0-9]{6,8})\b";

struct Rules {
    says: Regex,
    not: Regex,
    looks: Regex,
}

static RULES: LazyLock<Option<Rules>> = LazyLock::new(|| {
    Some(Rules {
        says: Regex::new(SAYS).ok()?,
        not: Regex::new(NOT).ok()?,
        looks: Regex::new(LOOKS).ok()?,
    })
});

/// How far from the words a code is, in bytes.
const NEAR: usize = 160;

pub fn find(e: &Email) -> Option<String> {
    let body = crate::threads::without_quotes(&e.body);
    let start: String = body.chars().take(3000).collect();
    let text = format!("{}\n{start}", e.subject.as_deref().unwrap_or_default());
    in_text(&text)
}

fn in_text(text: &str) -> Option<String> {
    let r = RULES.as_ref()?;
    let says: Vec<(usize, usize)> = r
        .says
        .find_iter(text)
        .map(|m| (m.start(), m.end()))
        .filter(|(a, b)| {
            !r.not
                .find_iter(text)
                .any(|n| n.start() < *b && *a < n.end())
        })
        .collect();
    if says.is_empty() {
        return None;
    }
    let mut best: Option<(usize, String)> = None;
    for c in r.looks.captures_iter(text) {
        let Some(m) = c.get(1) else { continue };
        if !could_be(text, m.start(), m.end()) {
            continue;
        }
        // (what follows the words is likelier the code than what's before them)
        let far = says
            .iter()
            .map(|(a, b)| {
                if m.start() >= *b {
                    m.start() - b
                } else {
                    a.saturating_sub(m.end()).saturating_mul(2) + 20
                }
            })
            .min()
            .unwrap_or(usize::MAX);
        if far <= NEAR && best.as_ref().is_none_or(|(d, _)| far < *d) {
            best = Some((far, m.as_str().replace([' ', '-'], "")));
        }
    }
    best.map(|(_, c)| c)
}

/// Not a year, an amount, a part of a longer number or of an address, or a word in capitals.
fn could_be(text: &str, a: usize, b: usize) -> bool {
    let s = &text[a..b];
    let before = text[..a].chars().next_back().unwrap_or(' ');
    let after = &text[b..];
    if matches!(
        before,
        '$' | '€' | '£' | '₹' | '+' | '/' | '.' | '#' | '=' | '@' | '_' | '&'
    ) {
        return false;
    }
    let mut next = after.chars();
    match next.next() {
        Some('.' | ',') if next.next().is_some_and(|c| c.is_ascii_digit()) => return false,
        Some('%' | '/' | '@' | '=' | '_' | '-') => return false,
        _ => {}
    }
    // (a phone number goes on)
    let more = after.trim_start_matches([' ', '-']);
    let from = text[..a].trim_end_matches([' ', '-']);
    let goes_on = more.len() < after.len() && more.starts_with(|c: char| c.is_ascii_digit())
        || from.len() < a && from.ends_with(|c: char| c.is_ascii_digit());
    if goes_on {
        return false;
    }
    let digits = s.chars().filter(char::is_ascii_digit).count();
    let year = s.len() == 4 && s.parse::<u32>().is_ok_and(|y| (1900..=2099).contains(&y));
    digits > 0 && !year
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_found_and_other_numbers_are_not() {
        assert!(RULES.is_some());
        for (t, want) in [
            ("Your verification code is 482913.", Some("482913")),
            (
                "Sign in\nUse this code to sign in:\n\n482 913\n\nIt expires in 10 minutes.",
                Some("482913"),
            ),
            ("G-482913 is your Google verification code.", Some("482913")),
            (
                "Your login code\nK7PX2Q\nIf this wasn't you, call 1800 555 010.",
                Some("K7PX2Q"),
            ),
            ("Security code: 7731 (© 2026 Example Bank)", Some("7731")),
            (
                "One-time password 004512 for your payment of $1250.00",
                Some("004512"),
            ),
            ("Tu código de verificación es 551204", Some("551204")),
            ("Ihr Bestätigungscode lautet 551204", Some("551204")),
            ("您的验证码是 551204", Some("551204")),
            // nothing to type
            ("Your order 48291345 is on its way", None),
            ("Use the discount code SPRING26 before 2027", None),
            ("Your promo code is SAVE2026", None),
            ("The post code is 3000", None),
            (
                "Your verification code was sent by text. Call 0412 555 010.",
                None,
            ),
            ("Security code training starts in 2026", None),
            ("Lunch at 1230?", None),
        ] {
            assert_eq!(in_text(t).as_deref(), want, "{t}");
        }
    }
}
