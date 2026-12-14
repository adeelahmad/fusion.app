//! The runtimes a function can use: AWS's own Lambda base images (public.ecr.aws/lambda, Apache-2.0 and the
//! runtimes' own licences), each pinned by the digest of its multi-platform index so Apple silicon and x86-64 Linux
//! fetch the same release. Every image carries AWS's Runtime Interface Emulator at `/usr/local/bin/aws-lambda-rie`
//! and its runtime at `/var/runtime/bootstrap`; `provided.al2023` runs the function's own `bootstrap`.
//!
//! The ids are AWS's (`python3.12`, `nodejs22.x`, …), so a SAM template's `Runtime:` reads as it is. A new release
//! of an image changes only its digest here (and a line in the release notes).

/// One runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Runtime {
    /// AWS's id, as `function.json` and SAM templates write it.
    pub id: &'static str,
    /// The image, by tag (for people) …
    pub image: &'static str,
    /// … and by digest (what is fetched).
    pub digest: &'static str,
    /// The program the emulator starts: the image's runtime, or the function's own `bootstrap`.
    pub bootstrap: &'static str,
    /// What a handler looks like, for forms and errors.
    pub handler_hint: &'static str,
    /// The language, for people.
    pub language: &'static str,
}

impl Runtime {
    /// The reference fetched: `<image>@<digest>`.
    pub fn reference(&self) -> String {
        let repo = self.image.rsplit_once(':').map_or(self.image, |(r, _)| r);
        format!("{repo}@{}", self.digest)
    }

    /// Whether the function brings its own `bootstrap` (a custom runtime: Rust, Go, C++, a shell script).
    pub fn custom(&self) -> bool {
        self.bootstrap.starts_with(TASK_ROOT)
    }
}

/// Where a function's code is inside the sandbox (`LAMBDA_TASK_ROOT`).
pub const TASK_ROOT: &str = "/var/task";
/// The emulator inside every image.
pub const RIE: &str = "/usr/local/bin/aws-lambda-rie";
const MANAGED: &str = "/var/runtime/bootstrap";
const CUSTOM: &str = "/var/task/bootstrap";

/// Every runtime, pinned on 14 Dec 2026.
pub const RUNTIMES: &[Runtime] = &[
    Runtime {
        id: "python3.13",
        image: "public.ecr.aws/lambda/python:3.13",
        digest: "sha256:87e0ef90897a09359f131b132f26fc7284c4fa78bccc80dbfe4bf8051ffb453c",
        bootstrap: MANAGED,
        handler_hint: "app.handler (the file app.py, the function handler)",
        language: "Python 3.13",
    },
    Runtime {
        id: "python3.12",
        image: "public.ecr.aws/lambda/python:3.12",
        digest: "sha256:84521e21fdce5bef256b1fed6cf35fac882755950e434aa3273972592b37df7c",
        bootstrap: MANAGED,
        handler_hint: "app.handler (the file app.py, the function handler)",
        language: "Python 3.12",
    },
    Runtime {
        id: "nodejs22.x",
        image: "public.ecr.aws/lambda/nodejs:22",
        digest: "sha256:a8b49e3e978adfab49fd1c7f8fbed4f25b4ab399e71b21809234815656a8ce83",
        bootstrap: MANAGED,
        handler_hint: "index.handler (the file index.js or index.mjs, the export handler)",
        language: "Node.js 22",
    },
    Runtime {
        id: "nodejs20.x",
        image: "public.ecr.aws/lambda/nodejs:20",
        digest: "sha256:a4440274d6f0fb4e6cb92cd5f2a97254efe6612f631d9974b197ecbd4a61fcab",
        bootstrap: MANAGED,
        handler_hint: "index.handler (the file index.js or index.mjs, the export handler)",
        language: "Node.js 20",
    },
    Runtime {
        id: "java21",
        image: "public.ecr.aws/lambda/java:21",
        digest: "sha256:7adede97484ce0420ee0949a8a50a09c4622fbeac05125e86051329b9f4e8d6a",
        bootstrap: MANAGED,
        handler_hint: "example.Handler::handleRequest (classes in the code folder, jars in lib/)",
        language: "Java 21",
    },
    Runtime {
        id: "ruby3.3",
        image: "public.ecr.aws/lambda/ruby:3.3",
        digest: "sha256:79504d452bcfc2fd3f68fb3ca9327bbcca6612cd32a648b0c349b385cc67a8ed",
        bootstrap: MANAGED,
        handler_hint: "function.handler (the file function.rb, the method handler)",
        language: "Ruby 3.3",
    },
    Runtime {
        id: "provided.al2023",
        image: "public.ecr.aws/lambda/provided:al2023",
        digest: "sha256:41a214264b02286fd7089b663319aecb300e999cc2528c4a1b83d22a97762364",
        bootstrap: CUSTOM,
        handler_hint: "any text your bootstrap reads from _HANDLER (the code folder must hold an executable bootstrap)",
        language: "Your own (Rust, Go, C++, a script) on Amazon Linux 2023",
    },
];

/// The runtime of this id (AWS's spelling; `provided` alone means `provided.al2023`).
pub fn find(id: &str) -> Option<&'static Runtime> {
    let id = id.trim();
    let id = if id == "provided" {
        "provided.al2023"
    } else {
        id
    };
    RUNTIMES.iter().find(|r| r.id == id)
}

/// The ids, for messages.
pub fn ids() -> String {
    RUNTIMES.iter().map(|r| r.id).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_runtime_is_pinned_by_digest() {
        for r in RUNTIMES {
            assert!(r.image.starts_with("public.ecr.aws/lambda/"), "{}", r.id);
            let hex = r.digest.strip_prefix("sha256:").unwrap_or("");
            assert_eq!(hex.len(), 64, "{}", r.id);
            assert!(
                hex.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            );
            assert!(r.reference().contains("@sha256:"));
            assert!(
                !r.reference().contains(":3.1"),
                "the tag stays out of the reference"
            );
        }
        assert_eq!(
            find("python3.12").map(Runtime::reference).as_deref(),
            Some(
                "public.ecr.aws/lambda/python@sha256:84521e21fdce5bef256b1fed6cf35fac882755950e434aa3273972592b37df7c"
            )
        );
        assert!(find("provided").is_some_and(Runtime::custom));
        assert!(find("python3.12").is_some_and(|r| !r.custom()));
        assert!(find("python2.7").is_none());
    }
}
