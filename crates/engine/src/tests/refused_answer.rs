//! A refused download's error says what the server answered (#3892), through `layer.addUrl` and
//! a plugin's `host.fetch`.
#![expect(clippy::disallowed_methods, reason = "a thread the system refuses fails the test, as it should")]
use super::{fetch_mode, forward, plugin, world};
use serde_json::json;

/// What NASA Harmony answers a request it doesn't take, in its form.
const REASON: &str = r#"{"code":"harmony.RequestValidationError","description":"Error: average=time is not supported"}"#;

/// How the error says it: JSON as words, as error text leaves structured content out.
const SAID: &str = "code: harmony.RequestValidationError; description: Error: average=time is not supported";

/// A server on this computer answering its next `n` requests with HTTP 400 and `body`, then gone.
fn refusing(body: &'static str, n: usize) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().take(n) {
            let Ok(mut s) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = write!(
                s,
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

#[test]
fn a_refused_download_says_what_the_server_answered() {
    let mut s = world();
    let base = refusing(REASON, 1);
    let e = s.run("layer.addUrl", &json!({"url": format!("{base}/bad.tif")})).unwrap_err();
    assert!(e.ends_with(&format!("/bad.tif: http status: 400: {SAID}")), "{e}");

    plugin("eng-fetch-refused", &["network"]);
    let base = refusing(REASON, 1);
    fetch_mode(true, true);
    let e = forward(&mut s, "eng-fetch-refused", "host.fetch", json!({"url": format!("{base}/rangeset")}));
    fetch_mode(false, true);
    rustgis_plugins::unload("eng-fetch-refused");
    let e = e.unwrap_err();
    assert!(e.ends_with(&format!("/rangeset: http status: 400: {SAID}")), "{e}");
}
