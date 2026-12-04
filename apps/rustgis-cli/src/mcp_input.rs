use rustgis_assistant::framing::{Error, Oversize, read_message};
use std::cell::RefCell;
use std::future::Future;
use std::io::Write;
use std::rc::Rc;
use std::task::{Context, Poll};

/// How many replies can wait for a client that has stopped reading before the server waits too.
const REPLIES_HELD: usize = 16;

/// The server's input and output when it must save on the way out: `read` waits for framed stdin
/// or a shutdown signal, and `write` hands each reply to a writer thread, so a client that stops
/// reading can't hold the server in a write where it never sees the signal. A reply that can't be
/// written ends the input as end of file does. Both threads may still be blocked when the main
/// thread saves and exits, so they are detached. Bounded channels limit read-ahead and the replies
/// held for a client that stops reading; a full one waits for room or a stop, whichever is first.
pub(super) fn interruptible_io() -> Result<(impl FnMut() -> Result<Option<String>, Error>, impl FnMut(&str) -> bool), String> {
    let setup_error = |error| format!("mcp --save: could not set up shutdown handling: {error}");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build().map_err(setup_error)?;
    let signals = {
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
    let (reply, mut replies) = tokio::sync::mpsc::channel::<String>(REPLIES_HELD);
    std::thread::Builder::new()
        .name("mcp-stdout".into())
        .spawn(move || {
            let mut stdout = std::io::stdout().lock();
            while let Some(reply) = replies.blocking_recv() {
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

    let runtime = Rc::new(runtime);
    let signals = Rc::new(RefCell::new(signals));
    // A stop signal has arrived (it takes priority over queued input and pending replies).
    let stopped = {
        let signals = Rc::clone(&signals);
        move |cx: &mut Context<'_>| signals.borrow_mut().iter_mut().any(|signal| signal.poll_recv(cx).is_ready())
    };
    let write = {
        let runtime = Rc::clone(&runtime);
        let stopped = stopped.clone();
        move |line: &str| {
            let mut line = Some(line.to_string());
            runtime.block_on(async {
                let mut room = std::pin::pin!(reply.reserve());
                std::future::poll_fn(|cx| {
                    if stopped(cx) {
                        return Poll::Ready(false);
                    }
                    room.as_mut().poll(cx).map(|permit| match (permit, line.take()) {
                        (Ok(permit), Some(line)) => {
                            permit.send(line);
                            true
                        }
                        _ => false,
                    })
                })
                .await
            })
        }
    };
    let read = move || {
        runtime.block_on(std::future::poll_fn(|cx| {
            // The session stays on the calling thread.
            if stopped(cx) {
                return Poll::Ready(Ok(None));
            }
            receive.poll_recv(cx).map(|message| message.unwrap_or(Ok(None)))
        }))
    };
    Ok((read, write))
}
