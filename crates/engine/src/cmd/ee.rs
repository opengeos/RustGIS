//! Signing in to Google Earth Engine (#3368) with the user's own OAuth client, as `arcgis.signIn`
//! signs in to an ArcGIS Enterprise portal. The session is kept in memory for the session only,
//! never in the project (see `rustgis_tiles::ee_auth`).

use rustgis_data::error::ErrorCode;
use serde_json::{Value, json};

use super::{ps, required_parameter};
use crate::render::rustgis_tiles::ee_auth;
use crate::{CmdResult, CommandSpec as C, Session};

/// Declares sign-in changes as reserved account operations, as the ArcGIS ones are.
pub fn commands() -> Vec<C> {
    use crate::policy::{Effect, Effects};
    let account = Effects::NONE.with(Effect::Network).with(Effect::Reserved);
    vec![
        C::new("ee.signIn", "Sign In to Earth Engine", "Command Search", sign_in).roles(&[]).effects(account).view().params(
            r#"{"project": "the ID of your Google Cloud project registered for Earth Engine (such as my-ee-project); Earth Engine requests name it", "clientId": "the client ID of a Desktop app OAuth client in that project (Google Cloud console › APIs & Services › Credentials), ending in .apps.googleusercontent.com; a Desktop client's loopback redirect needs no registration", "clientSecret"?: "that Desktop client's secret, as Google Cloud shows it beside the client ID: give it only if Google answers that the client secret is missing. Kept in memory for the session; never in the project, the history or the result", "port"?: "the callback server's port (7291)"} → Google's sign-in page to open in the browser, asking for read-only access to Earth Engine; the session is kept in memory when the browser comes back (ee.status tells), never in the project. Desktop and command line only"#,
        ),
        C::new("ee.signOut", "Sign Out of Earth Engine", "Command Search", sign_out).roles(&[]).effects(account).view(),
        C::new("ee.cancelSignIn", "Cancel Earth Engine Sign-In", "Command Search", |_s, _p| {
            #[cfg(not(target_arch = "wasm32"))]
            ee_auth::cancel_sign_in();
            Ok(status())
        })
        .roles(&[])
        .effects(Effects::NONE.with(Effect::Reserved))
        .view(),
        C::new("ee.status", "Earth Engine Sign-In Status", "Command Search", |_s, _p| Ok(status())).roles(&[]).effects(Effects::NONE).view(),
    ]
}

/// The session kept (never its tokens), and the sign-in under way or how the last one ended.
pub fn status() -> Value {
    let session = ee_auth::signed_in().map(|i| {
        let mut v = json!({
            "project": i.project,
            "expires": crate::render::rustgis_tiles::earthdata::date_of(i.expires_at),
            "renews": i.renews,
            "expired": i.expired,
        });
        if i.expired {
            v["note"] = json!(EXPIRED);
        }
        v
    });
    json!({"session": session, "signIn": progress()})
}

/// What `ee.status` says of a session whose access token has expired.
const EXPIRED: &str = "the access token has expired: sign in again (ee.signIn)";

#[cfg(not(target_arch = "wasm32"))]
fn progress() -> Value {
    use ee_auth::Progress;
    match ee_auth::progress() {
        Progress::Idle => json!({"state": "idle"}),
        Progress::Pending { project } => json!({"state": "pending", "project": project}),
        Progress::Done(i) => json!({"state": "signedIn", "project": i.project}),
        Progress::Failed(e) => json!({"state": "failed", "error": e}),
    }
}

/// The browser doesn't sign in (see `start`).
#[cfg(target_arch = "wasm32")]
fn progress() -> Value {
    json!({"state": "idle"})
}

fn sign_in(_s: &mut Session, p: &Value) -> CmdResult {
    let project = ps(p, "project").map(str::trim).filter(|v| !v.is_empty()).ok_or_else(|| {
        required_parameter(
            p,
            "project",
            "project is the ID of your Google Cloud project registered for Earth Engine (text, such as my-ee-project)",
        )
    })?;
    if !ee_auth::valid_project(project) {
        return Err(ErrorCode::InvalidParameter.message(format!(
            "project {project:?} isn't a Google Cloud project ID: 6 to 30 lowercase letters, digits and hyphens, starting with a letter and not ending with a hyphen"
        )));
    }
    let client_id = ps(p, "clientId").map(str::trim).filter(|v| !v.is_empty()).ok_or_else(|| {
        required_parameter(
            p,
            "clientId",
            "clientId is the client ID of a Desktop app OAuth client in your Google Cloud project (text, ending in .apps.googleusercontent.com)",
        )
    })?;
    if !ee_auth::valid_client_id(client_id) {
        return Err(ErrorCode::InvalidParameter
            .message(format!("clientId {client_id:?} isn't a Google OAuth client ID: it ends in .apps.googleusercontent.com")));
    }
    // Never echoed: a refusal names the parameter, not its value.
    let client_secret = match p.get("clientSecret") {
        None | Some(Value::Null) => None,
        Some(Value::String(c)) if c.trim().is_empty() => None,
        Some(Value::String(c)) if ee_auth::valid_client_secret(c.trim()) => Some(c.trim()),
        Some(Value::String(_)) => {
            return Err(ErrorCode::InvalidParameter.message(
                "clientSecret isn't a Google OAuth client secret: letters, digits, hyphens and underscores, as Google Cloud shows it",
            ));
        }
        Some(_) => {
            return Err(ErrorCode::InvalidParameter.message("clientSecret is text: the Desktop client's secret, as Google Cloud shows it"));
        }
    };
    let port = super::arcgis::callback_port(p, ee_auth::PORT)?;
    start(project, client_id, client_secret, port)
}

#[cfg(not(target_arch = "wasm32"))]
fn start(project: &str, client_id: &str, client_secret: Option<&str>, port: u16) -> CmdResult {
    let url = ee_auth::start_sign_in(project, client_id, client_secret, port)?;
    Ok(json!({"url": url, "project": project, "redirectUri": ee_auth::redirect_uri(port), "state": "pending"}))
}

#[cfg(target_arch = "wasm32")]
fn start(_project: &str, _client_id: &str, _client_secret: Option<&str>, _port: u16) -> CmdResult {
    Err("signing in to Earth Engine needs the desktop app or the command line".into())
}

/// Said when a sign-out's revocation couldn't be sent.
#[cfg(not(target_arch = "wasm32"))]
const UNREVOKED: &str = "Earth Engine's sign-in token wasn't revoked at Google: the system refused a thread to send the revocation on, so Google still accepts the token.";

fn sign_out(s: &mut Session, _p: &Value) -> CmdResult {
    let revocation = ee_auth::sign_out();
    let signed_out = revocation.is_some();
    // Sent off the window's thread; refused a thread, it is said rather than sent here.
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(r) = revocation
        && crate::render::rustgis_tiles::arcgis_auth::revoke_all(vec![r]).is_err()
    {
        s.notify(UNREVOKED.to_string(), true);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (s, revocation);
    Ok(json!({"signedOut": signed_out, "session": Value::Null}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(p: Value) -> String {
        Session::new(crate::Project::default()).run("ee.signIn", &p).unwrap_err()
    }

    /// Each parameter is refused, with what it takes, before any callback server listens.
    #[test]
    fn sign_in_refuses_bad_parameters_with_what_they_take() {
        let project = "project is the ID of your Google Cloud project registered for Earth Engine (text, such as my-ee-project)";
        assert_eq!(refusal(json!({})), format!("[error.missing-parameter] {project}"));
        for junk in [json!(null), json!(false), json!(7), json!("  ")] {
            assert_eq!(refusal(json!({"project": junk})), format!("[error.invalid-parameter] {project}"), "{junk}");
        }
        assert_eq!(
            refusal(json!({"project": "my project"})),
            "[error.invalid-parameter] project \"my project\" isn't a Google Cloud project ID: 6 to 30 lowercase letters, digits and hyphens, starting with a letter and not ending with a hyphen"
        );
        // Spaces around a project ID are trimmed: the client ID is what's missing.
        let client = "clientId is the client ID of a Desktop app OAuth client in your Google Cloud project (text, ending in .apps.googleusercontent.com)";
        assert_eq!(refusal(json!({"project": " my-ee-project "})), format!("[error.missing-parameter] {client}"));
        for junk in [json!(null), json!(false), json!(["a"])] {
            assert_eq!(
                refusal(json!({"project": "my-ee-project", "clientId": junk})),
                format!("[error.invalid-parameter] {client}"),
                "{junk}"
            );
        }
        assert_eq!(
            refusal(json!({"project": "my-ee-project", "clientId": "nD2lKYqFqsaddfuD"})),
            "[error.invalid-parameter] clientId \"nD2lKYqFqsaddfuD\" isn't a Google OAuth client ID: it ends in .apps.googleusercontent.com"
        );
        let ok = |port: Value| json!({"project": "my-ee-project", "clientId": "1-a.apps.googleusercontent.com", "port": port});
        for junk in [json!(false), json!(80), json!(7291.5), json!("seven")] {
            assert_eq!(refusal(ok(junk.clone())), "port is a whole number from 1024 to 65535", "{junk}");
        }
    }

    /// A client secret of the wrong kind is refused without being repeated.
    #[test]
    fn a_client_secret_is_refused_without_its_value() {
        let with =
            |secret: Value| json!({"project": "my-ee-project", "clientId": "1-a.apps.googleusercontent.com", "clientSecret": secret});
        assert_eq!(
            refusal(with(json!("GOCSPX-has space"))),
            "[error.invalid-parameter] clientSecret isn't a Google OAuth client secret: letters, digits, hyphens and underscores, as Google Cloud shows it"
        );
        for junk in [json!(false), json!(7)] {
            assert_eq!(
                refusal(with(junk.clone())),
                "[error.invalid-parameter] clientSecret is text: the Desktop client's secret, as Google Cloud shows it",
                "{junk}"
            );
        }
    }

    /// A sign-in given a client secret keeps it out of its result, the session log and the
    /// notices; where its parameters are shown or kept (Copy as Code, the session log, an
    /// approval card), the secret is emptied by its name.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_client_secret_reaches_no_record() {
        let secret = "GOCSPX-sentinel_3368";
        let mut s = Session::new(crate::Project::default());
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let params =
            json!({"project": "my-ee-project", "clientId": "1-a.apps.googleusercontent.com", "clientSecret": secret, "port": port});
        let result = s.run("ee.signIn", &params).unwrap();
        s.run("ee.cancelSignIn", &json!({})).unwrap();
        let mut recording = Vec::new();
        s.log.write(&mut recording, false).unwrap();
        let text = format!("{result}\n{}\n{:?}", String::from_utf8(recording).unwrap(), s.notices);
        assert!(!text.contains("sentinel_3368"), "the client secret reached a record: {text}");
        let emptied = json!({"project": "my-ee-project", "clientId": "1-a.apps.googleusercontent.com", "clientSecret": "", "port": port});
        assert_eq!(crate::cmd::history::redacted(&params), emptied);
        assert_eq!(crate::project_log::review_params(&params).unwrap(), emptied);
    }

    /// An expired session is said, with what to do.
    #[test]
    fn status_says_an_expired_session() {
        use crate::render::rustgis_tiles::arcgis_auth::Grant;
        let mut s = Session::new(crate::Project::default());
        assert_eq!(s.run("ee.status", &json!({})).unwrap()["session"], Value::Null);
        assert_eq!(s.run("ee.signOut", &json!({})).unwrap(), json!({"signedOut": false, "session": null}));
        let grant = Grant { access_token: "t".into(), refresh_token: None, expires_at: 1, username: String::new() };
        ee_auth::sign_in("my-ee-project", "1-a.apps.googleusercontent.com", None, grant);
        let session = s.run("ee.status", &json!({})).unwrap()["session"].clone();
        // Forgotten without sending its revocation: no request leaves the test.
        let _ = ee_auth::sign_out();
        assert_eq!((&session["expired"], &session["renews"]), (&json!(true), &json!(false)));
        assert_eq!(session["note"], "the access token has expired: sign in again (ee.signIn)");
    }
}
