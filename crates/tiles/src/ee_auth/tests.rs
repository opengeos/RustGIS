use super::*;

// The session is shared by the process's tests: only `the_session_renews_and_signs_out` keeps one.

/// The sign-in page asks Google for the read-only Earth Engine scope alone, with the PKCE
/// challenge of the verifier and the loopback redirect; the exchange sends the verifier back.
#[test]
fn the_sign_in_page_asks_for_read_only_earth_engine_with_pkce() {
    // RFC 7636's example verifier and its challenge.
    let challenge = crate::arcgis_auth::pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
    let url = authorize_url("123-abc.apps.googleusercontent.com", &redirect_uri(PORT), &challenge, "st&te");
    assert_eq!(
        url,
        "https://accounts.google.com/o/oauth2/v2/auth?client_id=123-abc.apps.googleusercontent.com\
         &redirect_uri=http%3A%2F%2F127.0.0.1%3A7291%2F&response_type=code\
         &scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fearthengine.readonly\
         &code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=st%26te"
    );
    assert_eq!(redirect_uri(8123), "http://127.0.0.1:8123/");
    assert_eq!(
        exchange_body("id.apps.googleusercontent.com", "4/c d", "http://127.0.0.1:7291/", "v"),
        "grant_type=authorization_code&client_id=id.apps.googleusercontent.com&code=4%2Fc%20d\
         &redirect_uri=http%3A%2F%2F127.0.0.1%3A7291%2F&code_verifier=v"
    );
    assert_eq!(refresh_body("id", "1//r"), "grant_type=refresh_token&client_id=id&refresh_token=1%2F%2Fr");
}

#[test]
fn project_and_client_ids() {
    for good in ["my-ee-project", "ee-ana2026", "abcdef"] {
        assert!(valid_project(good), "{good}");
    }
    for bad in ["", "short", "My-Project", "my project", "my-project-", "1project", "projects/my-project", &"a".repeat(31)] {
        assert!(!valid_project(bad), "{bad}");
    }
    assert!(valid_client_id("123456-abc0def.apps.googleusercontent.com"));
    for bad in
        ["", ".apps.googleusercontent.com", "123 456.apps.googleusercontent.com", "nD2lKYqFqsaddfuD", "a&b.apps.googleusercontent.com"]
    {
        assert!(!valid_client_id(bad), "{bad}");
    }
}

#[test]
fn token_answers() {
    let g = parse_grant(
        br#"{"access_token":"ya29.a0-b_c","expires_in":3599,"refresh_token":"1//0g-r","scope":"https://www.googleapis.com/auth/earthengine.readonly","token_type":"Bearer"}"#,
        100,
    )
    .unwrap();
    assert_eq!((g.access_token.as_str(), g.refresh_token.as_deref(), g.expires_at), ("ya29.a0-b_c", Some("1//0g-r"), 3699));
    // Google refuses with a string error, often with HTTP 400.
    assert_eq!(
        parse_grant(br#"{"error":"invalid_grant","error_description":"Bad Request"}"#, 0).unwrap_err(),
        "Google refused the sign-in: invalid_grant (Bad Request)"
    );
    assert_eq!(parse_grant(br#"{"error":"invalid_client"}"#, 0).unwrap_err(), "Google refused the sign-in: invalid_client");
    // The Earth Engine box left unticked on Google's page.
    assert_eq!(
        parse_grant(br#"{"access_token":"t","scope":"openid"}"#, 0).unwrap_err(),
        "Google didn't grant access to Earth Engine: sign in again and allow it on Google's page"
    );
    assert_eq!(parse_grant(b"<html>", 0).unwrap_err(), "Google's token answer isn't JSON");
    assert_eq!(parse_grant(br#"{"access_token":"bad token\r\nX: y"}"#, 0).unwrap_err(), "Google gave no access token");
    // No lifetime: an hour.
    assert_eq!(parse_grant(br#"{"access_token":"t"}"#, 0).unwrap().expires_at, 3600);
    // Its Debug form hides the tokens.
    assert!(!format!("{g:?}").contains("ya29"));
}

/// The access token is renewed at Google's token endpoint before it expires; Google not reached
/// keeps the session, a refusal ends it, and a sign-out revokes the refresh token.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_session_renews_and_signs_out() {
    let client = "42-x.apps.googleusercontent.com";
    let grant = |token: &str, expires_at: i64| Grant {
        access_token: token.into(),
        refresh_token: Some("1//refresh".into()),
        expires_at,
        username: String::new(),
    };
    sign_in("my-ee-project", client, grant("old", now_secs() + 10));
    assert_eq!(signed_in().map(|i| (i.project, i.renews)), Some(("my-ee-project".to_string(), true)));
    let mut asked = Vec::new();
    let fresh = authorization_fresh_using(|endpoint, body| {
        asked.push((endpoint.to_string(), body.to_string()));
        Ok(br#"{"access_token":"new","expires_in":3599,"scope":"https://www.googleapis.com/auth/earthengine.readonly","token_type":"Bearer"}"#.to_vec())
    });
    assert_eq!(fresh.as_deref(), Some("Bearer new"));
    assert_eq!(
        asked,
        vec![(
            "https://oauth2.googleapis.com/token".to_string(),
            "grant_type=refresh_token&client_id=42-x.apps.googleusercontent.com&refresh_token=1%2F%2Frefresh".to_string()
        )]
    );
    // Fresh: no request.
    assert_eq!(authorization_fresh_using(|_, _| panic!("a fresh token isn't renewed")).as_deref(), Some("Bearer new"));
    // Google not reached: kept, and not tried again at once.
    sign_in("my-ee-project", client, grant("old", now_secs() + 10));
    assert_eq!(authorization_fresh_using(|_, _| Err("Google answered HTTP 503".into())).as_deref(), Some("Bearer old"));
    assert!(renewal_due().is_none());
    // Refused: the session ends.
    sign_in("my-ee-project", client, grant("old", now_secs() + 10));
    let refused = authorization_fresh_using(|_, _| {
        Ok(br#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#.to_vec())
    });
    assert!(refused.is_none() && signed_in().is_none());
    // A sign-out forgets the session and revokes its refresh token.
    sign_in("my-ee-project", client, grant("old", now_secs() + 3600));
    let r = sign_out().unwrap();
    assert_eq!((r.endpoint.as_str(), r.body.as_str()), ("https://oauth2.googleapis.com/revoke", "token=1%2F%2Frefresh"));
    assert!(signed_in().is_none() && authorization().is_none() && sign_out().is_none());
}
