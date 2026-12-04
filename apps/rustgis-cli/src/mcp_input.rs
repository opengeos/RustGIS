use rustgis_assistant::framing::{Error, Oversize, read_message};
use std::io::Write;

/// The server's input and output when it must save on the way out: `read` waits for framed stdin
/// or a shutdown signal, and `write` hands each reply to a writer thread, so a client that stops
/// reading can't hold the server in a write where it never sees the signal. A reply that can't be
/// written ends the input as end of file does. Both threads may still be blocked when the main
/// thread saves and exits, so they are detached. A bounded channel limits read-ahead.
pub(super) fn interruptible_io() -> Result<(impl FnMut() -> Result<Option<String>, Error>, impl FnMut(&str) -> bool), String> {
    let setup_error = |error| format!("mcp --save: could not set up shutdown handling: {error}");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build().map_err(setup_error)?;
    let mut signals = {
        let _enter = runtime.enter();
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            [signal(SignalKind::terminate()).map_err(setup_error)?, signal(SignalKind::interrupt()).map_err(setup_error)?]
        }
        #[cfg(windows)]
        {
            [tokio::signal::windows::ctrl_c().map_err(setup_error)?]
        }
    };
    let (send, mut receive) = tokio::sync::mpsc::channel(1);
    let hang_up = send.clone();
    let (reply, replies) = std::sync::mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("mcp-stdout".into())
        .spawn(move || {
            let mut stdout = std::io::stdout().lock();
            for reply in replies {
                if writeln!(stdout, "{reply}").and_then(|()| stdout.flush()).is_err() {
                    // The client hung up: end the input so the server saves and stops.
                    let _ = hang_up.blocking_send(Ok(None));
                    break;
                }
            }
        })
        .map_err(setup_error)?;
    std::thread::Builder::new()
        .name("mcp-stdin".into())
        .spawn(move || {
            let mut stdin = std::io::stdin().lock();
            loop {
                let message = read_message(&mut stdin, Oversize::Skip);
                let eof = matches!(message, Ok(None));
                if send.blocking_send(message).is_err() || eof {
                    break;
                }
            }
        })
        .map_err(setup_error)?;

    let write = move |line: &str| reply.send(line.to_string()).is_ok();
    let read = move || {
        runtime.block_on(std::future::poll_fn(|cx| {
            // A stop takes priority over queued input. The session stays on the calling thread.
            if signals.iter_mut().any(|signal| signal.poll_recv(cx).is_ready()) {
                return std::task::Poll::Ready(Ok(None));
            }
            receive.poll_recv(cx).map(|message| message.unwrap_or(Ok(None)))
        }))
    };
    Ok((read, write))
}
