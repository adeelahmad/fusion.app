//! STS: who the keys are, and a role assumed for temporary keys.
//!
//! A company usually gives a tool a role, not a user's long-lived keys: the plugin's keys only need
//! `sts:AssumeRole` on that role, and every call runs as the role (its keys last an hour; each job assumes it
//! again). `external_id` is the role's trust-policy condition when it has one.

use super::{Aws, Fault};
use crate::sigv4::Keys;

const VERSION: &str = "2011-06-15";

/// Who the keys are: the ARN and the account.
pub fn whoami(aws: &Aws) -> Result<(String, String), Fault> {
    let x = aws.query("sts", VERSION, "GetCallerIdentity", &[])?;
    Ok((
        x.find_text("Arn").unwrap_or("").to_string(),
        x.find_text("Account").unwrap_or("").to_string(),
    ))
}

/// The role's temporary keys (`seconds`: how long they last, 900 to 43200).
pub fn assume_role(
    aws: &Aws,
    role_arn: &str,
    session: &str,
    external_id: &str,
    seconds: u64,
) -> Result<Keys, Fault> {
    if !role_arn.starts_with("arn:") || !role_arn.contains(":role/") {
        return Err(Fault::setup(
            "STS AssumeRole",
            format!(
                "`{role_arn}` isn't a role's ARN (arn:aws:iam::<account>:role/<name>): fix \"Role to assume\" in Settings › Plugins › AWS"
            ),
        ));
    }
    let mut params = vec![
        ("RoleArn".to_string(), role_arn.to_string()),
        ("RoleSessionName".to_string(), session_name(session)),
        (
            "DurationSeconds".to_string(),
            seconds.clamp(900, 43_200).to_string(),
        ),
    ];
    if !external_id.is_empty() {
        params.push(("ExternalId".to_string(), external_id.to_string()));
    }
    let x = aws
        .query("sts", VERSION, "AssumeRole", &params)
        .map_err(|mut f| {
            if f.code == "AccessDenied" {
                f.hint = format!(
                    "the keys may not assume {role_arn}: allow sts:AssumeRole on it for them, and check its trust policy and external id"
                );
            }
            f
        })?;
    let c = x
        .find("Credentials")
        .ok_or_else(|| Fault::setup("STS AssumeRole", "AWS's answer has no Credentials"))?;
    let get = |k: &str| c.text_at(&[k]).unwrap_or("").to_string();
    let keys = Keys {
        access: get("AccessKeyId"),
        secret: get("SecretAccessKey"),
        token: get("SessionToken"),
    };
    if keys.access.is_empty() || keys.secret.is_empty() {
        return Err(Fault::setup(
            "STS AssumeRole",
            "AWS's answer has no keys in it",
        ));
    }
    Ok(keys)
}

/// A session name STS takes: 2 to 64 of `[\w+=,.@-]`.
fn session_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_+=,.@-".contains(*c))
        .take(64)
        .collect();
    while out.len() < 2 {
        out.push('-');
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn session_names() {
        assert_eq!(super::session_name("fusion run 7!"), "fusionrun7");
        assert_eq!(super::session_name(""), "--");
        assert_eq!(super::session_name(&"a".repeat(80)).len(), 64);
    }
}
