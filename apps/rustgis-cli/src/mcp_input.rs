use rustgis_assistant::framing::{Error, Oversize, read_message};

/// Waits for framed stdin or a shutdown signal. The reader may still be blocked when the main
/// thread saves and exits, so it is detached. A bounded channel limits read-ahead.
pub(super) fn interruptible_stdin() -> Result<impl FnMut() -> Result<Option<String>, Error>, String> {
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

    Ok(move || {
        runtime.block_on(std::future::poll_fn(|cx| {
            // A stop takes priority over queued input. The session stays on the calling thread.
            if signals.iter_mut().any(|signal| signal.poll_recv(cx).is_ready()) {
                return std::task::Poll::Ready(Ok(None));
            }
            receive.poll_recv(cx).map(|message| message.unwrap_or(Ok(None)))
        }))
    })
}
