//! Why a fetch failed (#509), kept for the user: the status a server answered with, the few
//! headers that say who answered (a firewall in front of it, a sign-in it wants), and a short,
//! plain-text excerpt of its answer.
//!
//! Everything here came from the server or the network, so it is untrusted text: bounded,
//! stripped of markup and control characters, and only ever shown as text.

use rustgis_data::date::http_date;

/// Headers kept from a failed answer: who answered, what it wants, and the request's id.
pub const KEPT_HEADERS: [&str; 13] = [
    "server",
    "content-type",
    "www-authenticate",
    "retry-after",
    "cf-ray",
    "cf-mitigated",
    "x-iinfo",
    "x-sucuri-id",
    "x-sucuri-block",
    "x-amzn-waf-action",
    "x-amzn-requestid",
    "x-amz-cf-id",
    "x-request-id",
];
/// The longest header value or excerpt kept, in characters.
const MAX_TEXT: usize = 200;
/// The most of a failed answer's body read for its excerpt.
pub const MAX_BODY: u64 = 16 << 10;

/// What kind of failure it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The server answered with this HTTP status (4xx or 5xx).
    Status(u16),
    /// The server couldn't be reached: its name, a connection or a secure connection failed.
    Unreachable,
    /// The server didn't answer in time.
    Timeout,
    /// Anything else (an address refused before fetching, a redirect refused, an answer too large).
    Other,
}

/// A failed fetch, with what is known about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The address asked for (as given, so it may hold a key: redact it before showing it).
    pub url: String,
    /// The error as text, as fetches have always given it (`http status: 403`, …).
    pub message: String,
    pub reason: Reason,
    /// What the server said, when it answered and it is known (not from the browser). Boxed: most
    /// failures have none, and the failure travels in a `Result`.
    pub answer: Option<Box<Answer>>,
}

/// What a server said when it refused a request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The kept headers, lowercase names in [`KEPT_HEADERS`] order.
    pub headers: Vec<(String, String)>,
    /// The answer's page title, or the start of its text.
    pub excerpt: Option<String>,
    /// The `User-Agent` the request went with (this app's).
    pub user_agent: Option<String>,
    /// Why the excerpt was left out ([`Failure::without_echo`]): [`WITHHELD`] or [`TOO_SHORT`],
    /// said in its place.
    pub withheld: Option<&'static str>,
}

/// What a refusal's text says in place of the server's answer when the answer repeated a
/// credential the request sent (#3892).
pub const WITHHELD: &str = "the server's answer is left out, as it repeats a credential this request sent";

/// What a refusal's text says when the server's answer was cut short (the request's timeout,
/// a Cancel) and so left out (#3892).
pub const CUT: &str = "the server's answer was cut short and is left out";

/// What a refusal's text says when the server's answer didn't come within the wait a command
/// gives it (#3892).
pub const LATE: &str = "the server's answer didn't come within 3 s and is left out";

/// What a refusal's text says when the server's answer wasn't read, as too many others were
/// being read at the time, or the system refused a thread to read it on (#3892).
pub const UNREAD: &str = "the server's answer isn't read, as too many others are being read now";

/// What a refusal's text says in place of the server's answer when a credential the request
/// sent has too few letters and digits to tell whether the answer repeats it (#3892).
pub const TOO_SHORT: &str = "the server's answer is left out, as a credential this request sent is too short to look for in it";

impl Failure {
    /// A failure known only by its text: its status is read back from it (`http status: 403`,
    /// the browser's `HTTP 403`).
    pub fn new(url: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        let reason = crate::cache::http_status(&message).filter(|s| *s >= 400).map_or(Reason::Other, Reason::Status);
        // Known address occurrences, wherever they are, are sanitized whole first, so an
        // unescaped secret value can't be mistaken for the reason or force the cut that drops it.
        let message = if !url.is_empty() && message.contains(url) {
            rustgis_data::diagnostics::with_address_sanitized(url, &message)
        } else {
            message
        };
        let message = crate::logins::scrub_error(&message);
        let url = if url.contains(rustgis_data::login_address::PREFIX) { crate::logins::scrub_error(url) } else { url.to_string() };
        Failure { url, message, reason, answer: None }
    }

    /// A failure that never reached an answer.
    pub fn without_answer(url: &str, message: impl Into<String>, reason: Reason) -> Self {
        Failure { reason, ..Failure::new(url, message) }
    }

    /// A server's answer with an error status: its kept headers and the excerpt of its `body`.
    pub fn answered(url: &str, status: u16, headers: &[(String, String)], body: &[u8]) -> Self {
        let mut kept: Vec<(String, String)> = Vec::new();
        for name in KEPT_HEADERS {
            if let Some((_, v)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
                kept.push((name.to_string(), plain(v)));
            }
        }
        let html = kept.iter().any(|(k, v)| k == "content-type" && v.to_ascii_lowercase().contains("html"));
        let wait = kept.iter().find(|(k, _)| k == "retry-after").map(|(_, v)| v.as_str());
        Failure {
            url: crate::logins::inner(url).to_string(),
            // As ureq has always said it, so text that reads the status back still finds it.
            message: with_retry_after(format!("http status: {status}"), status, wait),
            reason: Reason::Status(status),
            answer: Some(Box::new(Answer { headers: kept, excerpt: excerpt(body, html), user_agent: None, withheld: None })),
        }
    }

    /// The failure with its excerpt left out when the answer repeats any of the credentials its
    /// request sent (#3892): `sent`, the login, sign-in tokens and password that went with it,
    /// and `keys`, the values of the address's credential-named query parameters. Looked for in
    /// the first [`MAX_BODY`] of the `body` and in the excerpt, raw or written with percent, JSON
    /// or HTML escapes, or with other characters around its letters and digits ([`echoes`]).
    /// Dropped whole rather than masked: a server that echoes a credential may echo it in a form
    /// no pattern matches. A kept header that repeats one is left out too.
    pub fn without_echo(mut self, body: &[u8], sent: &[String], keys: &[String]) -> Self {
        let secrets: Vec<String> = sent.iter().chain(keys).cloned().collect();
        let secrets = secrets.as_slice();
        // A sent credential of fewer than [`ECHO_RUN`] letters and digits, in any of its
        // decodings, would be found in almost any text: the answer is left out, saying why, and
        // a header that holds it (case aside) goes. An address's key isn't known to be one (a
        // `pageToken` is named as one): one that short is looked for whole, or not at all
        // ([`echoes`]).
        let short: Vec<String> = sent
            .iter()
            .filter(|s| !s.is_empty())
            .flat_map(|s| decodings(s))
            .filter(|d| skeleton(d).len().min(letters(d).len()) < ECHO_RUN)
            .map(|d| d.to_lowercase())
            .collect();
        if !short.is_empty() {
            if let Some(answer) = self.answer.as_mut() {
                answer.headers.retain(|(_, value)| {
                    let value = value.to_lowercase();
                    !short.iter().any(|s| value.contains(s.as_str())) && !echoes(&[&value], secrets)
                });
                if answer.excerpt.take().is_some() {
                    answer.withheld = Some(TOO_SHORT);
                }
            }
            return self;
        }
        if let Some(answer) = self.answer.as_mut() {
            answer.headers.retain(|(_, value)| !echoes(&[value], secrets));
        }
        if let Some(answer) = self.answer.as_mut()
            && answer.excerpt.is_some()
        {
            let body = String::from_utf8_lossy(body.get(..usize::try_from(MAX_BODY).unwrap_or(usize::MAX)).unwrap_or(body));
            if echoes(&[&body, answer.excerpt.as_deref().unwrap_or_default()], secrets) {
                answer.excerpt = None;
                answer.withheld = Some(WITHHELD);
            }
        }
        self
    }

    /// The error as a command gives it (#3892): [`Failure::message`] with what the server
    /// answered after the status (`http status: 400: <excerpt>`), before how long it asked to be
    /// left (`… (retry after 30 s)`), or [`WITHHELD`] when the answer repeated a credential. The
    /// excerpt's parentheses become brackets, so its words can't read as a wait or a dropped
    /// connection ([`crate::cache::retry_after`]). [`Failure::message`] stays the status alone:
    /// it is what diagnostics record, and they keep no server's answer.
    pub fn text(&self) -> String {
        let said = match self.answer.as_deref() {
            Some(Answer { withheld: Some(why), .. }) => why.to_string(),
            Some(Answer { excerpt: Some(excerpt), .. }) => excerpt.replace('(', "[").replace(')', "]"),
            _ => return self.message.clone(),
        };
        if crate::cache::http_status(&self.message).is_none() {
            return self.message.clone();
        }
        match self.message.find(" (retry after ") {
            Some(at) => format!("{}: {said}{}", &self.message[..at], &self.message[at..]),
            None => format!("{}: {said}", self.message),
        }
    }

    /// The failure, its request having gone as `user_agent`.
    pub fn sent_as(mut self, user_agent: &str) -> Self {
        if let Some(a) = self.answer.as_mut() {
            a.user_agent = Some(user_agent.to_string());
        }
        self
    }

    /// The HTTP status, if the server answered with one.
    pub fn status(&self) -> Option<u16> {
        match self.reason {
            Reason::Status(s) => Some(s),
            _ => None,
        }
    }

    /// A kept header's value (`name` in lowercase).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.answer.as_ref()?.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// The answer's page title, or the start of its text.
    pub fn excerpt(&self) -> Option<&str> {
        self.answer.as_ref()?.excerpt.as_deref()
    }

    /// The `User-Agent` the request went with, when it was this app's (not the browser's).
    pub fn user_agent(&self) -> Option<&str> {
        self.answer.as_ref()?.user_agent.as_deref()
    }

    /// The firewall in front of the server, when its headers say so beyond doubt. It adds them to
    /// every answer, the server's own refusals included: whether it refused the request itself is
    /// [`Failure::firewall_blocked`].
    pub fn firewall(&self) -> Option<&'static str> {
        let server = self.header("server").unwrap_or("").to_ascii_lowercase();
        if server.contains("cloudflare") || self.header("cf-ray").is_some() {
            Some("Cloudflare")
        } else if server.contains("akamaighost") {
            Some("Akamai")
        } else if self.header("x-iinfo").is_some() {
            Some("Imperva")
        } else if self.header("x-sucuri-id").is_some() || server.contains("sucuri") {
            Some("Sucuri")
        } else if self.header("x-amzn-waf-action").is_some() {
            Some("AWS WAF")
        } else {
            None
        }
    }

    /// Whether the firewall in front blocked or challenged the request itself, rather than passing
    /// on the service's own refusal (a private service wanting a token, say): told by a header it
    /// sends only then, or by its own page.
    pub fn firewall_blocked(&self) -> bool {
        let page = self.excerpt().unwrap_or("").to_ascii_lowercase();
        let says = |words: &[&str]| words.iter().any(|w| page.contains(w));
        match self.firewall() {
            Some("Cloudflare") => {
                self.header("cf-mitigated").is_some() || says(&["attention required", "just a moment", "you have been blocked"])
            }
            Some("Akamai") => says(&["access denied"]),
            Some("Imperva") => says(&["incapsula incident", "request unsuccessful"]),
            Some("Sucuri") => self.header("x-sucuri-block").is_some() || says(&["sucuri website firewall"]),
            // Sent only when one of its rules acted on the request.
            Some("AWS WAF") => true,
            _ => false,
        }
    }

    /// The id the server gave the request, to quote to its administrator.
    pub fn request_id(&self) -> Option<String> {
        ["cf-ray", "x-iinfo", "x-sucuri-id", "x-amzn-requestid", "x-amz-cf-id", "x-request-id"]
            .iter()
            .find_map(|k| self.header(k).map(|v| format!("{k} {v}")))
    }
}

/// A failure known only by its text, whose address the fetch fills in.
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::new("", message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Failure::new("", message)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The longest a server's `Retry-After` is waited for: a longer wait (or a hostile one) is cut
/// to it, so the read is tried again within the hour.
pub(crate) const MAX_RETRY_AFTER: u64 = 3600;

/// A refusal's text (`http status: 503`, or the browser's `HTTP 503`), with how long the server
/// asked to be left (`… (retry after 30 s)`) when it refused with 429 or 503 and its `Retry-After`
/// header (`retry_after`) says so, in seconds or as a date. Read back by
/// [`crate::cache::retry_after`].
pub fn with_retry_after(text: String, status: u16, retry_after: Option<&str>) -> String {
    let now = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match retry_after.filter(|_| matches!(status, 429 | 503)).and_then(|v| retry_after_secs(v, now)) {
        Some(secs) => format!("{text} (retry after {secs} s)"),
        None => text,
    }
}

/// A `Retry-After` header's wait in seconds (at least one, at most [`MAX_RETRY_AFTER`]): a number
/// of seconds, or an HTTP date (`Wed, 21 Oct 2015 07:28:00 GMT`) after `now` (seconds since 1970).
fn retry_after_secs(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    let secs = match value.parse::<u64>() {
        Ok(secs) => secs,
        Err(_) => u64::try_from(http_date(value)?).ok()?.saturating_sub(now),
    };
    Some(secs.clamp(1, MAX_RETRY_AFTER))
}

/// A failure's text (`io: Peer disconnected`) with how many times its range was asked for, the
/// connection dropped before its bytes were in each time (#2886). Read back by
/// [`crate::cache::connection_dropped`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_drops(text: &str, tries: usize) -> String {
    format!("{text} (the connection dropped, tries: {tries})")
}

/// A status's usual name (`403` → `Forbidden`), for the common ones.
pub fn status_name(status: u16) -> Option<&'static str> {
    Some(match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        410 => "Gone",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return None,
    })
}

/// Untrusted text as one plain line: control characters out, spaces collapsed, at most
/// [`MAX_TEXT`] characters.
fn plain(s: &str) -> String {
    let one: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let words: Vec<&str> = one.split_whitespace().collect();
    let line = words.join(" ");
    if line.chars().count() > MAX_TEXT { line.chars().take(MAX_TEXT - 1).chain(['…']).collect() } else { line }
}

/// What a failed answer says, as one plain line: a page's title, else its text without markup.
fn excerpt(body: &[u8], html: bool) -> Option<String> {
    let body = body.get(..usize::try_from(MAX_BODY).unwrap_or(usize::MAX)).unwrap_or(body);
    let text = String::from_utf8_lossy(body);
    let html = html || text.trim_start().starts_with('<');
    let line = if html {
        match between(&text, "<title", "</title>") {
            Some(title) => plain(&entities(title.split_once('>').map_or("", |(_, t)| t))),
            None => plain(&entities(&without_tags(&text))),
        }
    } else {
        plain(&json_said(&text).unwrap_or_else(|| text.into_owned()))
    };
    (!line.is_empty()).then_some(line)
}

/// A JSON answer as plain words (#3892): each value with the names that lead to it
/// (`code: harmony.RequestValidationError; description: …`). Error text
/// leaves structured content out, so an answer kept as JSON would say nothing there. `None` for
/// what isn't JSON (or is cut short).
fn json_said(text: &str) -> Option<String> {
    let text = text.trim_start();
    if !text.starts_with(['{', '[']) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut said = String::new();
    leaves(&value, "", &mut said);
    (!said.is_empty()).then_some(said)
}

/// `text` without its markup tags (`<b>`, `</p>`, `<br/>`): a `<` that opens no tag (`x < y`)
/// stays, with what follows it. A tag that breaks a line or a block (`<br/>`, `<p>`, `<li>`)
/// leaves a space, so the words either side stay apart; an inline one (`<b>`) leaves nothing.
fn tags_out(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let name = after.strip_prefix('/').unwrap_or(after);
        let opens = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '!');
        match after.find('>').filter(|_| opens) {
            Some(end) if !after[..end].contains('<') => {
                let name: String = name.chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
                if BREAKS.contains(&name.as_str()) && !out.ends_with(' ') {
                    out.push(' ');
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Tags that break a line or a block: removed, they leave a space.
const BREAKS: &[&str] = &[
    "br",
    "p",
    "div",
    "li",
    "ul",
    "ol",
    "tr",
    "td",
    "th",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "pre",
    "blockquote",
    "section",
    "article",
    "header",
    "footer",
    "dd",
    "dt",
    "dl",
];

/// The values under `value`, each after its `path`, joined with `; `, until there is more than
/// an excerpt holds.
fn leaves(value: &serde_json::Value, path: &str, said: &mut String) {
    use serde_json::Value;
    if said.chars().count() > MAX_TEXT {
        return;
    }
    let mut say = |text: &str| {
        if !said.is_empty() {
            said.push_str("; ");
        }
        if !path.is_empty() {
            said.push_str(path);
            said.push_str(": ");
        }
        said.push_str(text);
    };
    match value {
        Value::Null => {}
        Value::Bool(b) => say(&b.to_string()),
        Value::Number(n) => say(&n.to_string()),
        Value::String(s) => say(&tags_out(s)),
        Value::Array(items) => items.iter().for_each(|v| leaves(v, path, said)),
        Value::Object(fields) => {
            for (k, v) in fields {
                let path = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                leaves(v, &path, said);
            }
        }
    }
}

/// The text from `open` to `close`, case aside (the first of each).
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let a = lower.find(open)?;
    let b = a + lower.get(a..)?.find(close)?;
    text.get(a + open.len()..b)
}

/// Markup removed, with the text of scripts and styles.
fn without_tags(html: &str) -> String {
    // Lowercased once: ASCII lowercasing leaves every byte where it was, so offsets match `html`.
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut at = 0;
    while let Some(i) = lower.get(at..).and_then(|r| r.find('<')).map(|i| at + i) {
        out.push_str(html.get(at..i).unwrap_or(""));
        out.push(' ');
        // A script's or style's contents aren't text to read.
        let close = if opens(&lower, i, "script") {
            "</script>"
        } else if opens(&lower, i, "style") {
            "</style>"
        } else {
            ">"
        };
        match lower.get(i..).and_then(|r| r.find(close)) {
            Some(j) => at = i + j + close.len(),
            // Never closed: the rest is the tag's.
            None => return out,
        }
    }
    out.push_str(html.get(at..).unwrap_or(""));
    out
}

/// Whether the tag at `i` of lowercased `html` is `<name`, the name ending there: `<style>` or
/// `<style media=…>`, not `<styles>`.
fn opens(html: &str, i: usize, name: &str) -> bool {
    let end = i + 1 + name.len();
    html.get(i + 1..end) == Some(name)
        && html.get(end..).and_then(|r| r.chars().next()).is_none_or(|c| c == '>' || c == '/' || c.is_whitespace())
}

/// The few character references a page title uses.
fn entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
        .replace("&#8212;", "—")
        .replace("&mdash;", "—")
        // The one named reference that stands for ASCII letters.
        .replace("&fjlig;", "fj")
}

/// The run of a long credential's letters and digits that, found in an answer, counts as the
/// credential echoed: a server that repeats only part of a token, or an excerpt cut in the middle
/// of one, still shows that much of it.
const ECHO_RUN: usize = 10;

/// The fewest letters and digits a credential has for [`echoes`] to look for it, whole.
const MIN_LOOKED: usize = 4;

/// Whether any of `texts` repeats any of `secrets` (#3892). Each is read with its percent
/// (`%2F`), JSON (`A`, `\/`) and HTML (`&#65;`, `&amp;`) escapes decoded, a few times over, then
/// compared by its ASCII letters and digits alone, case aside, any other named reference
/// (`&eacute;`) set aside: a credential spelled with other separators, escapes, spaces or brackets
/// around its characters is still found. Each credential is also looked for as its base64 and its
/// hex. A credential longer than
/// [`ECHO_RUN`] letters and digits is found by any run of that many of them; a shorter one only
/// whole. Each is compared at every stage of decoding, as written included, as a later pass can
/// eat a credential's start (`%abKey42` read as `%ab` and `Key42`, also when it came as
/// `%25%61%62…`). Over-matching only leaves out an answer that didn't need to be.
pub(crate) fn echoes(texts: &[&str], secrets: &[String]) -> bool {
    use std::collections::{BTreeMap, HashSet};
    // Each credential at each stage of decoding, as written and as its base64 and hex, by its
    // runs of letters and digits, gathered once for all, by run length (a short one's is its
    // whole length). One with fewer than [`MIN_LOOKED`] isn't looked for: it would be found in
    // almost any answer ([`Failure::without_echo`] leaves the answer out for a sent one).
    let mut runs: BTreeMap<usize, HashSet<Vec<char>>> = BTreeMap::new();
    for decoded in secrets.iter().filter(|s| !s.is_empty()).flat_map(|s| decodings(s)) {
        if skeleton(&decoded).len().max(letters(&decoded).len()) < MIN_LOOKED {
            continue;
        }
        for spelled in spellings(&decoded) {
            for seen in [skeleton(&spelled), letters(&spelled)].into_iter().filter(|l| l.len() >= MIN_LOOKED) {
                let run = seen.len().min(ECHO_RUN);
                runs.entry(run).or_default().extend(seen.windows(run).map(<[char]>::to_vec));
            }
        }
    }
    if runs.is_empty() {
        return false;
    }
    // Each stage of each text is walked once per run length, its windows looked up.
    texts.iter().flat_map(|text| decodings(text)).any(|text| {
        // Named references set aside, and kept as written: `&Z9q7X6p5K4n3;` is no reference.
        [skeleton(&text), letters(&text)].iter().any(|seen| runs.iter().any(|(&run, set)| seen.windows(run).any(|w| set.contains(w))))
    })
}

/// A text's ASCII letters and digits, lowercased, once its named character references (`&eacute;`)
/// are taken out (#3892). Any spelling that keeps a credential's ASCII letters and digits in
/// order, whatever it does to the rest (a named or unknown escape for an accented letter,
/// separators, case), reads the same on both sides.
fn skeleton(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.extend(rest[..at].chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()));
        let after = &rest[at + 1..];
        let name = after.bytes().take(32).take_while(u8::is_ascii_alphanumeric).count();
        rest = if name > 0 && after.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && after.as_bytes().get(name) == Some(&b';') {
            &after[name + 1..]
        } else {
            after
        };
    }
    out.extend(rest.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()));
    out
}

/// A text's ASCII letters and digits, lowercased, all of them.
fn letters(text: &str) -> Vec<char> {
    text.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// A credential and the encodings of it a server may repeat that keep none of its letters in
/// order (#3892): its base64 (the standard and URL-safe alphabets read the same once their
/// punctuation is set aside) and its hex.
fn spellings(secret: &str) -> [String; 3] {
    use base64::Engine;
    let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
    [secret.to_string(), base64::engine::general_purpose::STANDARD.encode(secret), hex]
}

/// `text` as written, then after each pass that decodes its percent, JSON and HTML escapes, until
/// nothing more decodes (at most a few passes: an escape escaped again is still read).
fn decodings(text: &str) -> Vec<String> {
    let mut stages = vec![text.to_string()];
    for _ in 0..4 {
        let next = entities(&unescaped(&stages[stages.len() - 1]));
        if stages.contains(&next) {
            break;
        }
        stages.push(next);
    }
    stages
}

/// `text` with `%XX`, JSON's `\uXXXX` (a surrogate pair as one character), `\/`, `\"` and `\\`,
/// and `&#N;`/`&#xN;` read.
/// What isn't a whole escape stays as it is.
fn unescaped(text: &str) -> String {
    let b = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let hex = |s: &[u8]| std::str::from_utf8(s).ok().and_then(|s| u32::from_str_radix(s, 16).ok());
    let push = |out: &mut Vec<u8>, c: char| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(n) = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).and_then(hex)
        {
            out.push(n as u8);
            i += 3;
            continue;
        }
        if b[i] == b'\\'
            && b.get(i + 1) == Some(&b'u')
            && let Some(n) = b.get(i + 2..i + 6).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).and_then(hex)
        {
            let low = (0xD800..0xDC00)
                .contains(&n)
                .then(|| b.get(i + 6..i + 12))
                .flatten()
                .and_then(|l| (l.starts_with(b"\\u") && l[2..].iter().all(u8::is_ascii_hexdigit)).then(|| hex(&l[2..])).flatten());
            match low.filter(|l| (0xDC00..0xE000).contains(l)) {
                Some(l) => {
                    push(&mut out, char::from_u32(0x10000 + ((n - 0xD800) << 10) + (l - 0xDC00)).unwrap_or('\u{fffd}'));
                    i += 12;
                }
                None => {
                    push(&mut out, char::from_u32(n).unwrap_or('\u{fffd}'));
                    i += 6;
                }
            }
            continue;
        }
        if b[i] == b'\\'
            && let Some(&c) = b.get(i + 1).filter(|c| matches!(c, b'/' | b'"' | b'\\'))
        {
            out.push(c);
            i += 2;
            continue;
        }
        if b[i] == b'&'
            && b.get(i + 1) == Some(&b'#')
            && let Some(end) = b.get(i + 2..).and_then(|r| r.iter().take(10).position(|&c| c == b';'))
        {
            let digits = &b[i + 2..i + 2 + end];
            let n = match digits.first() {
                Some(b'x' | b'X') => hex(&digits[1..]),
                _ => std::str::from_utf8(digits).ok().and_then(|s| s.parse().ok()),
            };
            if let Some(c) = n.and_then(char::from_u32) {
                push(&mut out, c);
                i += end + 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_runtime_bindings_are_removed_from_failure_fields() {
        let bound = rustgis_data::login_address::bind("0123456789abcdef", "https://failure.test", "https://failure.test/tile").unwrap();
        let failure = Failure::new(&bound, format!("failed to fetch {bound}"));
        assert!(!failure.url.contains("rustgis-login:") && !failure.url.contains("0123456789abcdef"));
        assert!(!failure.message.contains("rustgis-login:") && !failure.message.contains("0123456789abcdef"));
    }

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_cloudflare_block_is_named_with_its_page_title() {
        let _turn = crate::cache::turn();
        let body = b"<!DOCTYPE html><html><head><title>Attention Required! | Cloudflare</title><style>x{}</style></head><body>Sorry, you have been blocked</body></html>";
        let f = Failure::answered(
            "https://example.org/MapServer?f=json",
            403,
            &h(&[
                ("Server", "cloudflare"),
                ("CF-RAY", "a4c929d3fa78a259-BOG"),
                ("Content-Type", "text/html; charset=UTF-8"),
                ("Set-Cookie", "x"),
            ]),
            body,
        );
        assert_eq!((f.status(), f.firewall(), f.message.as_str()), (Some(403), Some("Cloudflare"), "http status: 403"));
        assert_eq!(f.excerpt(), Some("Attention Required! | Cloudflare"));
        assert_eq!(f.request_id().as_deref(), Some("cf-ray a4c929d3fa78a259-BOG"));
        assert!(f.header("set-cookie").is_none(), "only the kept headers");
        assert_eq!(crate::cache::http_status(&f.message), Some(403), "the status reads back as before");
    }

    #[test]
    fn firewalls_are_named_only_when_sure() {
        let named = |pairs: &[(&str, &str)]| Failure::answered("u", 403, &h(pairs), b"").firewall();
        assert_eq!(named(&[("server", "AkamaiGHost")]), Some("Akamai"));
        assert_eq!(named(&[("x-iinfo", "1-2-3")]), Some("Imperva"));
        assert_eq!(named(&[("x-sucuri-id", "1")]), Some("Sucuri"));
        assert_eq!(named(&[("x-amzn-waf-action", "block")]), Some("AWS WAF"));
        assert_eq!(named(&[("server", "nginx")]), None);
        assert_eq!(named(&[]), None);
    }

    /// A firewall in front passes the service's own refusals on with its headers: only its own
    /// block or challenge says it refused the request.
    #[test]
    fn a_firewall_in_front_is_not_taken_for_one_that_blocked() {
        let blocked = |pairs: &[(&str, &str)], body: &[u8]| {
            let f = Failure::answered("u", 403, &h(pairs), body);
            (f.firewall(), f.firewall_blocked())
        };
        let cloudflare = [("server", "cloudflare"), ("cf-ray", "1-BOG")];
        // The service's own 403 (a token it wants), passed on through Cloudflare.
        assert_eq!(blocked(&cloudflare, br#"{"error":{"code":403,"message":"Token Required"}}"#), (Some("Cloudflare"), false));
        // Cloudflare's own: a challenge header, its challenge page or its block page.
        assert_eq!(blocked(&[("cf-ray", "1"), ("cf-mitigated", "challenge")], b""), (Some("Cloudflare"), true));
        assert_eq!(blocked(&cloudflare, b"<title>Just a moment...</title>"), (Some("Cloudflare"), true));
        assert_eq!(blocked(&cloudflare, b"<title>Attention Required! | Cloudflare</title>"), (Some("Cloudflare"), true));
        assert_eq!(blocked(&[("server", "AkamaiGHost")], b"<title>Access Denied</title>"), (Some("Akamai"), true));
        assert_eq!(blocked(&[("server", "AkamaiGHost")], b"Not here"), (Some("Akamai"), false));
        assert_eq!(blocked(&[("x-sucuri-id", "1"), ("x-sucuri-block", "1")], b""), (Some("Sucuri"), true));
        assert_eq!(blocked(&[("x-amzn-waf-action", "captcha")], b""), (Some("AWS WAF"), true));
        assert_eq!(blocked(&[("server", "nginx")], b"<title>Attention Required</title>"), (None, false));
    }

    #[test]
    fn answers_are_plain_bounded_text() {
        // A page without a title: its text, without scripts or tags.
        let f = Failure::answered("u", 500, &[], b"<html><script>alert(1)</script><p>Internal   error\n</p></html>");
        assert_eq!(f.excerpt(), Some("Internal error"));
        // Plain text, cut to its first 200 characters; control characters become spaces.
        let f = Failure::answered("u", 503, &h(&[("server", "a\u{7}b")]), "x".repeat(5000).as_bytes());
        assert_eq!(f.excerpt().map(|e| e.chars().count()), Some(200));
        assert_eq!(f.header("server"), Some("a b"));
        // Nothing to say: no excerpt. Not UTF-8: read as far as it is.
        assert_eq!(Failure::answered("u", 404, &[], b"  ").excerpt(), None);
        assert_eq!(Failure::answered("u", 404, &[], b"ok \xff").excerpt(), Some("ok \u{fffd}"));
        // Only `<script>` and `<style>` hide their text, whatever their case, not tags whose names
        // start the same.
        assert_eq!(Failure::answered("u", 404, &[], b"<STYLE media=x>a{}</Style><styles>Kept</styles>").excerpt(), Some("Kept"));
        assert_eq!(Failure::answered("u", 404, &[], b"<scripting>Too</scripting><script src=x></script>").excerpt(), Some("Too"));
        // A title or tag never closed doesn't hang or panic.
        assert_eq!(Failure::answered("u", 404, &[], b"<html><title>Half").excerpt(), Some("Half"));
        assert_eq!(Failure::answered("u", 404, &[], b"<html><title").excerpt(), None);
    }

    #[test]
    fn a_failure_known_by_its_text_reads_its_status() {
        assert_eq!(Failure::new("u", "http status: 401").reason, Reason::Status(401));
        assert_eq!(Failure::new("u", "HTTP 429").reason, Reason::Status(429));
        assert_eq!(Failure::new("u", "too many redirects").reason, Reason::Other);
        assert_eq!(Failure::without_answer("u", "timeout: global", Reason::Timeout).reason, Reason::Timeout);
        assert_eq!((status_name(403), status_name(299)), (Some("Forbidden"), None));
    }

    /// A 429 or 503 refusal says how long its server asked to be left, from its `Retry-After`
    /// header in seconds or as a date, within an hour; other refusals, and a header that can't be
    /// read, say nothing more.
    #[test]
    fn retry_after_on_429_and_503() {
        let _turn = crate::cache::turn();
        let base = || "http status: 503".to_string();
        assert_eq!(with_retry_after(base(), 503, Some("30")), "http status: 503 (retry after 30 s)");
        assert_eq!(with_retry_after("HTTP 429".into(), 429, Some(" 2 ")), "HTTP 429 (retry after 2 s)");
        assert_eq!(with_retry_after(base(), 503, Some("0")), "http status: 503 (retry after 1 s)");
        assert_eq!(with_retry_after(base(), 503, Some("86400")), "http status: 503 (retry after 3600 s)");
        assert_eq!(with_retry_after(base(), 503, Some("soon")), "http status: 503");
        assert_eq!(with_retry_after(base(), 503, None), "http status: 503");
        assert_eq!(with_retry_after("http status: 500".into(), 500, Some("30")), "http status: 500");
        // A date: the seconds until it (Sun, 06 Nov 1994 08:49:37 GMT is 784 111 777).
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(retry_after_secs("Sun, 06 Nov 1994 08:50:37 GMT", 784_111_777), Some(60));
        assert_eq!(retry_after_secs("Sun, 06 Nov 1994 08:49:37 GMT", 784_200_000), Some(1), "past: at once, after a second");
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 PST"), None);
        assert_eq!(http_date("Sun, 32 Nov 1994 08:49:37 GMT"), None);
        assert_eq!(http_date("Wed, 31 Feb 2024 00:00:00 GMT"), None, "no 31 February");
        assert_eq!(http_date("Sun, 06 Nov 1994 -8:49:37 GMT"), None, "no negative hour");
        assert_eq!(http_date("Sun, 06 Nov 1994 +8:49:37 GMT"), None, "no sign on an hour");
        assert_eq!(http_date("Sun, +6 Nov 1994 08:49:37 GMT"), None, "no sign on a day");
        assert!(http_date("Thu, 29 Feb 2024 00:00:00 GMT").is_some() && http_date("Sat, 29 Feb 2025 00:00:00 GMT").is_none());
        // A refused answer's own header.
        let headers = vec![("Retry-After".to_string(), "12".to_string())];
        assert_eq!(Failure::answered("u", 429, &headers, b"").message, "http status: 429 (retry after 12 s)");
    }

    /// A credential too short to look for leaves the answer out, saying so (#3892), and a header
    /// that holds it goes; a long one is looked for, its clean answer kept.
    #[test]
    fn a_short_credential_leaves_the_answer_out() {
        let refusal = |secret: &str| {
            Failure::answered(
                "https://x.org/a",
                403,
                &[("x-request-id".into(), "R-77 for PIN1".into()), ("retry-after".into(), "30".into())],
                b"Access denied for 1 user",
            )
            .without_echo(b"Access denied for 1 user", &[secret.to_string()], &[])
        };
        for short in ["1", "pin1", "+", "%2F%2F%2F%2F%2F%2F%2F%2F%2F%2F"] {
            let f = refusal(short);
            assert_eq!(f.text(), format!("http status: 403: {TOO_SHORT}"), "{short}");
        }
        let f = refusal("pin1");
        let headers = &f.answer.as_ref().unwrap().headers;
        assert_eq!(headers, &[("retry-after".to_string(), "30".to_string())]);
        assert_eq!(refusal("a-long-token-998877").text(), "http status: 403: Access denied for 1 user");
        // An address's key that short isn't known to be a login (a `pageToken=2`): not looked
        // for under 4 letters and digits, and only whole from 4; the answer and headers stay.
        let keyed = |key: &str, body: &[u8]| {
            Failure::answered("https://x.org/a", 403, &[("x-request-id".into(), "R-77 for PIN1".into())], body).without_echo(
                body,
                &[],
                &[key.to_string()],
            )
        };
        let f = keyed("2", b"Access denied for 2 users");
        assert_eq!((f.text().as_str(), f.header("x-request-id")), ("http status: 403: Access denied for 2 users", Some("R-77 for PIN1")));
        assert_eq!(keyed("pin7", b"Access denied").text(), "http status: 403: Access denied");
        assert_eq!(keyed("pin7", b"Bad pin7").text(), format!("http status: 403: {WITHHELD}"));
    }

    fn secrets(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// A refusal's text says what the server answered after its status, and the status and the
    /// wait still read back from it (#3892).
    #[test]
    fn text_adds_the_answer_after_the_status() {
        let body = br#"{"code":"harmony.RequestValidationError","description":"Error: average=time is not supported"}"#;
        let f = Failure::answered("", 400, &h(&[("content-type", "application/json")]), body);
        assert_eq!(f.message, "http status: 400", "the message, which diagnostics record, stays the status");
        let text = f.text();
        assert_eq!(text, "http status: 400: code: harmony.RequestValidationError; description: Error: average=time is not supported");
        assert_eq!(crate::cache::http_status(&text), Some(400));
        // A page says its title; no body, the status alone.
        let page = Failure::answered("", 403, &h(&[("content-type", "text/html")]), b"<html><title>Access denied</title><p>x</p>");
        assert_eq!(page.text(), "http status: 403: Access denied");
        assert_eq!(Failure::answered("", 404, &[], b"").text(), "http status: 404");
        assert_eq!(Failure::new("", "http status: 500").text(), "http status: 500");
        // A JSON value's markup goes, written or escaped; a `<` that opens no tag stays.
        let tagged = |body: &[u8]| Failure::answered("", 403, &[], body).excerpt().map(str::to_string);
        assert_eq!(tagged(br#"{"message":"<b>Access denied</b>"}"#).as_deref(), Some("message: Access denied"));
        assert_eq!(tagged(br#"{"message":"<b>Access</b> denied"}"#).as_deref(), Some("message: Access denied"));
        assert_eq!(tagged(br#"{"message":"x < y and y > z"}"#).as_deref(), Some("message: x < y and y > z"));
        assert_eq!(tagged(br#"{"message":"a <b"}"#).as_deref(), Some("message: a <b"));
        // A line or block break leaves a space: two scopes stay two words.
        assert_eq!(
            tagged(br#"{"message":"Required scopes:<br/>read<BR>download<p>more</p>"}"#).as_deref(),
            Some("message: Required scopes: read download more")
        );
        // JSON as words, nested names joined; JSON cut short as it came.
        let nested = Failure::answered("", 400, &[], br#"[{"error":{"code":7,"ok":false,"why":null,"msgs":["a","b"]}}]"#);
        assert_eq!(nested.excerpt(), Some("error.code: 7; error.msgs: a; error.msgs: b; error.ok: false"));
        assert_eq!(Failure::answered("", 400, &[], br#"{"error": "cut"#).excerpt(), Some(r#"{"error": "cut"#));
        // The wait the server asked for stays last; words in the answer can't ask for one, nor
        // say the connection dropped.
        let _turn = crate::cache::turn();
        for said in ["busy (retry after 9 s)", "busy (the connection dropped, tries: 3)"] {
            let busy = Failure::answered("", 503, &h(&[("retry-after", "30")]), said.as_bytes());
            let text = busy.text();
            assert!(text.starts_with("http status: 503: busy [") && text.ends_with("] (retry after 30 s)"), "{text}");
            assert_eq!(crate::cache::http_status(&text), Some(503));
            assert_eq!(crate::cache::retry_after(&text), Some(std::time::Duration::from_secs(30)));
            assert!(!crate::cache::connection_dropped(&text), "{text}");
            let unasked = Failure::answered("", 500, &[], said.as_bytes()).text();
            assert_eq!(crate::cache::retry_after(&unasked), None, "{unasked}");
            assert!(!crate::cache::connection_dropped(&unasked), "{unasked}");
        }
    }

    /// An answer that repeats a credential the request sent, in any spelling, is left out whole
    /// and the text says so; one that doesn't keeps its excerpt (#3892).
    #[test]
    fn an_answer_repeating_a_credential_is_left_out() {
        let sent = secrets(&["Bearer ab/cd-7788-token", "ab/cd-7788-token"]);
        for echoed in [
            "bad token ab/cd-7788-token",
            "bad token ab%2Fcd-7788-token",
            "bad token ab%2fcd-7788-token",
            "bad token ab%252Fcd-7788-token",
            r#"{"t":"ab\/cd-7788-token"}"#,
            "<p>ab&#47;cd&#x2d;7788&amp;token</p>",
            "bad token AB CD 7788 TOKEN",
            "bad token (ab)/(cd)-7788-tok…",
            "starts bcd-7788-toke",
        ] {
            let f = Failure::answered("", 401, &[], echoed.as_bytes()).without_echo(echoed.as_bytes(), &sent, &[]);
            assert!(f.excerpt().is_none(), "{echoed}");
            assert_eq!(f.text(), format!("http status: 401: {WITHHELD}"), "{echoed}");
        }
        for clean in ["the token has expired", "bad token ab/cd", r"%41%zz \u12 &#;"] {
            let f = Failure::answered("", 401, &[], clean.as_bytes()).without_echo(clean.as_bytes(), &sent, &[]);
            assert_eq!(f.excerpt(), Some(clean), "{clean}");
        }
        // A header that repeats it goes; the others stay.
        let headers = h(&[("server", "nginx"), ("x-request-id", "ab%2Fcd-7788-token")]);
        let f = Failure::answered("", 401, &headers, b"expired").without_echo(b"expired", &sent, &[]);
        assert_eq!((f.header("server"), f.header("x-request-id"), f.excerpt()), (Some("nginx"), None, Some("expired")));
        // Past the excerpt, in the body read: still left out.
        let long = format!("{} ab/cd-7788-token", "x ".repeat(300));
        assert!(Failure::answered("", 400, &[], long.as_bytes()).without_echo(long.as_bytes(), &sent, &[]).excerpt().is_none());
        // A named reference for a letter the credential has: its ASCII letters and digits are
        // still in order. A refusal that doesn't repeat it keeps its answer.
        let cafe = secrets(&[&rustgis_data::address::percent_decode("caf%C3%A942")]);
        assert!(echoes(&[r#"{"message":"Invalid key: caf&eacute;42"}"#], &cafe));
        assert!(!echoes(&[r#"{"message":"Invalid key"}"#], &cafe));
        // Reference-shaped text that is the credential itself is compared as written too.
        let shaped = secrets(&["Z9q7X6p5K4n3"]);
        assert!(echoes(&["Invalid key &Z9q7X6p5K4n3;"], &shaped));
        assert!(!echoes(&["Invalid key &amp; try again"], &shaped));
        // Its base64 (either alphabet, padded or not) and its hex.
        let token = secrets(&["tok-3f9a1c77e2b4"]);
        assert!(echoes(&["key dG9rLTNmOWExYzc3ZTJiNA== rejected"], &token));
        assert!(echoes(&["key dG9rLTNmOWExYzc3ZTJiNA rejected"], &token));
        assert!(echoes(&["key 746f6b2d33663961316337376532623 rejected"], &token));
        assert!(!echoes(&["key rejected: try again later"], &token));
        // As written too: decoding `%ab` mustn't hide `abKey42`.
        assert!(echoes(&["bad key %abKey42"], &secrets(&["abKey42"])));
        // Each stage between: `%25%61%62…` reads as `%abKey42` before `%ab` is read again.
        assert!(echoes(&["bad key %25%61%62%4B%65%79%34%32"], &secrets(&["abKey42"])));
        // The one named reference that stands for ASCII letters is read.
        assert!(echoes(&["seed&fjlig;42xyz0123"], &secrets(&["seedfj42xyz0123"])));
        assert!(!echoes(&["seed&eacute;42 later"], &secrets(&["seedfj42xyz0123"])));
        // From 4 letters and digits, whole; a letter as a JSON escape is read.
        assert!(echoes(&["key abcd"], &secrets(&["abcd"])));
        assert!(!echoes(&["key abc"], &secrets(&["abcd"])));
        assert!(echoes(&["said \\u0061bcd"], &secrets(&["abcd"])));
        assert!(!echoes(&["said \\u0061bc"], &secrets(&["abcd"])));
        // Fewer, or punctuation alone, isn't looked for here ([`Failure::without_echo`] leaves
        // the answer out for a sent one).
        assert!(!echoes(&["said !!!"], &secrets(&["!!!"])));
        assert!(!echoes(&["page 2"], &secrets(&["2"])));
        assert!(!echoes(&["anything"], &[]));
    }
}
