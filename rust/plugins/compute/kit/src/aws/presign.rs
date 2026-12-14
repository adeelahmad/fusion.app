//! Presigned S3 URLs (SigV4 in the query string): anyone holding the URL may GET (or PUT) that one object until it
//! expires, with no keys of their own. Signed here; nothing is sent.

use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{Aws, Fault};
use crate::sigv4::{encode, sha256_hex, stamps};

/// The longest a presigned URL may last (AWS's limit, 7 days).
pub const MAX_SECONDS: u64 = 604_800;

fn hmac(key: &[u8], msg: &[u8]) -> Result<Vec<u8>, Fault> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
        .map_err(|e| Fault::setup("S3 presign", format!("the signing key: {e}")))?;
    m.update(msg);
    Ok(m.finalize().into_bytes().to_vec())
}

impl Aws {
    /// A URL that lets its holder `method` (`GET` or `PUT`) the object for `seconds` (1 to 7 days' worth).
    /// Temporary keys (a session token, an assumed role) stop working sooner than that: when they expire.
    pub fn presign(
        &self,
        method: &str,
        bucket: &str,
        key: &str,
        seconds: u64,
    ) -> Result<String, Fault> {
        if bucket.is_empty() || key.is_empty() {
            return Err(Fault::setup("S3 presign", "a bucket and a key are needed"));
        }
        let seconds = seconds.clamp(1, MAX_SECONDS);
        let url = self.s3_url(bucket, key);
        let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
        let (host, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (amz, date) = stamps(self.time.unwrap_or_else(|| crate::job::now() as u64));
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let mut q = vec![
            (
                "X-Amz-Algorithm".to_string(),
                "AWS4-HMAC-SHA256".to_string(),
            ),
            (
                "X-Amz-Credential".to_string(),
                format!("{}/{scope}", self.keys.access),
            ),
            ("X-Amz-Date".to_string(), amz.clone()),
            ("X-Amz-Expires".to_string(), seconds.to_string()),
            ("X-Amz-SignedHeaders".to_string(), "host".to_string()),
        ];
        if !self.keys.token.is_empty() {
            q.push(("X-Amz-Security-Token".to_string(), self.keys.token.clone()));
        }
        q.sort();
        let query = q
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let canonical = format!("{method}\n{path}\n{query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz}\n{scope}\n{}",
            sha256_hex(canonical.as_bytes())
        );
        let mut k = hmac(
            format!("AWS4{}", self.keys.secret).as_bytes(),
            date.as_bytes(),
        )?;
        for part in [self.region.as_str(), "s3", "aws4_request"] {
            k = hmac(&k, part.as_bytes())?;
        }
        let sig = hex::encode(hmac(&k, to_sign.as_bytes())?);
        Ok(format!("{url}?{query}&X-Amz-Signature={sig}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sigv4::Keys;

    /// AWS's own example ("Authenticating Requests: Using Query Parameters", S3 API reference).
    #[test]
    fn signs_as_aws_does() {
        let aws = Aws {
            keys: Keys {
                access: "AKIAIOSFODNN7EXAMPLE".into(),
                secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
                token: String::new(),
            },
            region: "us-east-1".into(),
            endpoint: String::new(),
            endpoints: Default::default(),
            // 20130524T000000Z
            time: Some(1_369_353_600),
        };
        let url = aws
            .presign("GET", "examplebucket", "test.txt", 86_400)
            .unwrap();
        assert!(
            url.starts_with(
                "https://examplebucket.s3.amazonaws.com/test.txt?X-Amz-Algorithm=AWS4-HMAC-SHA256"
            ),
            "{url}"
        );
        assert!(
            url.ends_with(
                "X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
            ),
            "{url}"
        );
    }

    #[test]
    fn needs_a_bucket_and_a_key_and_caps_the_time() {
        let aws = Aws {
            region: "eu-west-1".into(),
            time: Some(0),
            ..Aws::default()
        };
        assert!(aws.presign("GET", "", "k", 60).is_err());
        let u = aws.presign("PUT", "b", "k", 10_000_000).unwrap();
        assert!(u.contains("X-Amz-Expires=604800"), "{u}");
    }
}
