//! Secrets in text (ADR-129): API keys, tokens, private keys and passwords written into notes, transcripts,
//! documents, email or code, found by their known shapes (the providers' published prefixes and lengths) and by
//! `password = ...`-style assignments, the way secret scanners (gitleaks, GitHub's) find them. Local, no model.
//!
//! What's found keeps its place, its kind and the rule that found it, never the secret itself outside the text it
//! was found in. Dataset masking takes these as `secret` spans (mask.rs), and the `text.secrets` node and the
//! assistant's `secrets_find` tool list them.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

/// A secret found in a text: its bytes in the text, what kind of secret it is and the rule that found it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Secret {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
    pub rule: &'static str,
}

/// A rule: its name, the kind of secret, and the pattern (the secret is the first group when there is one).
struct Rule {
    name: &'static str,
    kind: &'static str,
    pattern: Option<Regex>,
}

fn rule(name: &'static str, kind: &'static str, pattern: &str) -> Rule {
    Rule {
        name,
        kind,
        pattern: Regex::new(pattern).ok(),
    }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        rule(
            "private-key",
            "private key",
            r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----",
        ),
        rule(
            "aws-access-key",
            "AWS access key",
            r"\b((?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16})\b",
        ),
        rule(
            "aws-secret-key",
            "AWS secret key",
            r#"(?i)aws.{0,20}?(?:secret|key).{0,20}?[:=]\s*["']?([A-Za-z0-9/+=]{40})\b"#,
        ),
        rule(
            "github-token",
            "GitHub token",
            r"\b((?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,255})\b",
        ),
        rule(
            "github-pat",
            "GitHub token",
            r"\b(github_pat_[A-Za-z0-9_]{60,255})\b",
        ),
        rule(
            "gitlab-token",
            "GitLab token",
            r"\b(glpat-[A-Za-z0-9_\-]{20,})\b",
        ),
        rule(
            "anthropic-key",
            "Anthropic API key",
            r"\b(sk-ant-[A-Za-z0-9_\-]{20,})",
        ),
        rule(
            "openai-key",
            "OpenAI API key",
            r"\b(sk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_\-]{20,})",
        ),
        rule(
            "slack-token",
            "Slack token",
            r"\b(xox[abposr]-[A-Za-z0-9\-]{10,})",
        ),
        rule(
            "slack-webhook",
            "Slack webhook",
            r"(https://hooks\.slack\.com/services/[A-Za-z0-9/_\-]{20,})",
        ),
        rule(
            "stripe-key",
            "Stripe key",
            r"\b((?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,})",
        ),
        rule(
            "google-api-key",
            "Google API key",
            r"\b(AIza[0-9A-Za-z_\-]{35})",
        ),
        rule(
            "huggingface-token",
            "Hugging Face token",
            r"\b(hf_[A-Za-z0-9]{30,})\b",
        ),
        rule(
            "telegram-bot-token",
            "Telegram bot token",
            r"\b([0-9]{8,10}:AA[0-9A-Za-z_\-]{33})\b",
        ),
        rule("twilio-key", "Twilio key", r"\b(SK[0-9a-fA-F]{32})\b"),
        rule(
            "sendgrid-key",
            "SendGrid key",
            r"\b(SG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43})\b",
        ),
        rule("npm-token", "npm token", r"\b(npm_[A-Za-z0-9]{36})\b"),
        rule(
            "jwt",
            "token (JWT)",
            r"\b(eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})",
        ),
        rule(
            "connection-string",
            "password in an address",
            r"(?i)\b[a-z][a-z0-9+.\-]{1,20}://[^\s:/@]+:([^\s@/]{3,})@",
        ),
        rule(
            "assignment",
            "password or key",
            r#"(?i)\b(?:password|passwd|pwd|passphrase|secret|client_secret|api[_\-]?key|access[_\-]?key|auth[_\-]?token|access[_\-]?token|private[_\-]?key|token)\b["']?\s*(?:[:=]|=>|\bis\b)\s*["']?([^\s"',;]{8,})"#,
        ),
    ]
});

/// Whether a value looks like a real secret, not a word or a placeholder (`password = changeme` is a weak
/// password but `password = <your password>` or `${PASSWORD}` isn't one).
fn looks_real(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    if lower.starts_with("${")
        || lower.starts_with('<')
        || lower.starts_with("{{")
        || lower.starts_with('$')
    {
        return false;
    }
    for fake in [
        "xxxx",
        "****",
        "example",
        "placeholder",
        "your_",
        "your-",
        "redacted",
        "[secret",
        "changeme_",
    ] {
        if lower.contains(fake) {
            return false;
        }
    }
    let kinds = [
        v.chars().any(|c| c.is_ascii_lowercase()),
        v.chars().any(|c| c.is_ascii_uppercase()),
        v.chars().any(|c| c.is_ascii_digit()),
        v.chars().any(|c| !c.is_ascii_alphanumeric()),
    ];
    kinds.iter().filter(|k| **k).count() >= 2
}

/// Every secret in a text, earliest first; where two rules find the same place, the first rule's (the more
/// certain) is kept.
pub fn find(text: &str) -> Vec<Secret> {
    let mut out: Vec<Secret> = Vec::new();
    for r in RULES.iter() {
        let Some(p) = &r.pattern else { continue };
        for c in p.captures_iter(text) {
            let Some(m) = c.get(1).or_else(|| c.get(0)) else {
                continue;
            };
            if r.name == "assignment" && !looks_real(m.as_str()) {
                continue;
            }
            if out.iter().any(|s| m.start() < s.end && s.start < m.end()) {
                continue;
            }
            out.push(Secret {
                start: m.start(),
                end: m.end(),
                kind: r.kind,
                rule: r.name,
            });
        }
    }
    out.sort_by_key(|s| s.start);
    out
}

/// The text with each secret replaced by `[SECRET]`.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for s in find(text) {
        out.push_str(&text[at..s.start]);
        out.push_str("[SECRET]");
        at = s.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<&'static str> {
        find(text).into_iter().map(|s| s.rule).collect()
    }

    #[test]
    fn known_shapes_are_found() {
        // (made-up values in the providers' shapes)
        let cases = [
            ("key AKIAIOSFODNN7EXAMPLE here", "aws-access-key"),
            (
                "export GH=ghp_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789",
                "github-token",
            ),
            (
                "use sk-proj-abcdefghijklmnopqrstuvwx1234 for it",
                "openai-key",
            ),
            ("sk-ant-api03-abcdefghijklmnopqrstuvwxyz", "anthropic-key"),
            ("bot xoxb-1234567890-abcdefghij", "slack-token"),
            ("AIzaSyA1234567890abcdefghijklmnopqrstuv", "google-api-key"),
            ("hf_abcdefghijklmnopqrstuvwxyzABCDEF12", "huggingface-token"),
            (
                "postgres://admin:S3cr3t!x@db.local/app",
                "connection-string",
            ),
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                "jwt",
            ),
            ("password: Tr0ub4dor&3", "assignment"),
            ("api_key = \"a1b2c3d4e5f6g7h8\"", "assignment"),
        ];
        for (text, want) in cases {
            assert_eq!(kinds(text), [want], "{text}");
        }
    }

    #[test]
    fn a_private_key_block_is_one_secret() {
        let text = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nAAAA\n-----END OPENSSH PRIVATE KEY-----\nb";
        let found = find(text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rule, "private-key");
        assert_eq!(redact(text), "a\n[SECRET]\nb");
    }

    #[test]
    fn words_and_placeholders_are_not_secrets() {
        for text in [
            "the password is in the drawer",
            "password: ${DB_PASSWORD}",
            "token = <your token here>",
            "api_key: xxxxxxxxxxxxxxxx",
            "We talked about secret plans in Lahore.",
            "ask-ant is a word, sk- alone too",
        ] {
            assert!(find(text).is_empty(), "{text}: {:?}", find(text));
        }
    }

    #[test]
    fn redact_keeps_the_rest() {
        assert_eq!(redact("id AKIAIOSFODNN7EXAMPLE, ok"), "id [SECRET], ok");
        assert_eq!(redact("nothing here"), "nothing here");
    }
}
