//! The question to GitHub.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use ureq::Agent;
use ureq::http::StatusCode;
use ureq::tls::{RootCerts, TlsConfig};

use crate::Version;
use crate::version::NoVersion;

/// Where GitHub says which release is the latest that is neither a draft nor
/// for trying. Anybody may ask, without an account.
const LATEST: &str = "https://api.github.com/repos/EduardoNiquin/NiquinCast/releases/latest";

/// What the program calls itself. GitHub refuses who gives no name. Neither
/// the version nor the system is in it, as nobody needs to know.
const CALLED: &str = "NiquinCast";

/// How long all of it may take.
const PATIENCE: Duration = Duration::from_secs(20);

/// The most bytes that are read of an answer. It has all that was written
/// about the release in it.
const LARGEST: u64 = 1024 * 1024;

/// Reasons why it is not known which version is the newest.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Nobody answered as they should.
    #[error("GitHub does not say which version is the newest")]
    NoAnswer(#[source] Box<ureq::Error>),
    /// The answer is not understood.
    #[error("what GitHub answers is not understood")]
    NotUnderstood(#[source] serde_json::Error),
    /// The latest release is not called as those of this program are.
    #[error("the latest release has no version for a name")]
    NoVersion(#[from] NoVersion),
}

/// What is read of an answer. All else in it is passed over.
#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

/// Asks GitHub for the newest version, or for none if nothing was released.
/// It learns the address that this machine has on the Internet, and that
/// somebody there has this program.
///
/// Whom to trust to be GitHub is what the system says, so that it works too
/// where an administrator has set that.
///
/// # Errors
///
/// Returns an [`UpdateError`] when it does not say.
pub fn newest() -> Result<Option<Version>, UpdateError> {
    ask(&agent(true), LATEST)
}

#[allow(
    deprecated,
    reason = "GitHub's answer is public: nobody gains by reading it some day"
)]
fn agent(only_safely: bool) -> Agent {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .https_only(only_safely)
        .timeout_global(Some(PATIENCE))
        .user_agent(CALLED)
        // That there is no release is an answer too.
        .http_status_as_error(false)
        .build()
        .into()
}

fn ask(agent: &Agent, url: &str) -> Result<Option<Version>, UpdateError> {
    let no_answer = |error| UpdateError::NoAnswer(Box::new(error));
    let asked = agent
        .get(url)
        .header("Accept", "application/vnd.github+json");
    let mut answer = asked.call().map_err(no_answer)?;
    match answer.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Ok(None),
        other => return Err(no_answer(ureq::Error::StatusCode(other.as_u16()))),
    }
    let body = answer.body_mut().with_config().limit(LARGEST);
    let body = body.read_to_vec().map_err(no_answer)?;
    let release: Release = serde_json::from_slice(&body).map_err(UpdateError::NotUnderstood)?;
    Ok(Some(Version::of_tag(&release.tag_name)?))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Asks a server that answers with `status` and `body`. Returns what came
    /// of it, and what the server was told.
    fn asked_of(status: &str, body: &str) -> (Result<Option<Version>, UpdateError>, Vec<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        let length = body.len();
        let answer = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n{body}");
        let serving = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(PATIENCE)).unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let told = lines.map(Result::unwrap).take_while(|l| !l.is_empty());
            let told = told.collect();
            // One who has heard enough hangs up.
            let _ = stream.write_all(answer.as_bytes());
            told
        });
        let outcome = ask(&agent(false), &url);
        (outcome, serving.join().unwrap())
    }

    #[test]
    fn the_newest_version_is_the_name_of_the_latest_release() {
        let release = r#"{"html_url":"https://example.org/","tag_name":"v1.2.3","body":"<b>"}"#;

        let (newest, _) = asked_of("200 OK", release);

        assert_eq!(newest.unwrap(), Version::of_tag("v1.2.3").ok());
    }

    #[test]
    fn there_may_be_no_release() {
        let (newest, _) = asked_of("404 Not Found", r#"{"message":"Not Found"}"#);

        assert_eq!(newest.unwrap(), None);
    }

    #[test]
    fn an_answer_that_says_no_version_is_an_error() {
        for body in ["", "[]", "{}", r#"{"tag_name":7}"#] {
            let (newest, _) = asked_of("200 OK", body);
            assert!(matches!(newest, Err(UpdateError::NotUnderstood(_))));
        }
        let (newest, _) = asked_of("200 OK", r#"{"tag_name":"v1.2.3 is out"}"#);
        assert!(matches!(newest, Err(UpdateError::NoVersion(_))));
        for status in ["403 Forbidden", "500 Internal Server Error"] {
            let (newest, _) = asked_of(status, r#"{"tag_name":"v1.2.3"}"#);
            assert!(matches!(newest, Err(UpdateError::NoAnswer(_))), "{status}");
        }
    }

    #[test]
    fn an_answer_without_end_is_not_read_to_its_end() {
        let filling = " ".repeat(usize::try_from(LARGEST).unwrap());
        let release = format!(r#"{{"tag_name":"v1.2.3"}}{filling}"#);

        let (newest, _) = asked_of("200 OK", &release);

        assert!(matches!(newest, Err(UpdateError::NoAnswer(_))));
    }

    #[test]
    fn nothing_is_said_of_the_user_or_the_machine() {
        let (_, mut told) = asked_of("404 Not Found", "");

        assert_eq!(told.remove(0), "GET /latest HTTP/1.1");
        for line in &mut told {
            line.make_ascii_lowercase();
        }
        told.retain(|line| !line.starts_with("host: "));
        told.sort();
        let expected = [
            "accept: application/vnd.github+json",
            "user-agent: niquincast",
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn github_is_asked_over_nothing_but_https() {
        let refused = ask(&agent(true), "http://127.0.0.1:9/latest");

        assert!(LATEST.starts_with("https://"));
        let Err(UpdateError::NoAnswer(error)) = refused else {
            panic!("it was asked");
        };
        assert!(
            matches!(*error, ureq::Error::RequireHttpsOnly(_)),
            "{error}"
        );
    }
}
