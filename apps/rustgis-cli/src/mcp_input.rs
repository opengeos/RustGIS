use rustgis_assistant::framing::{Error, Oversize, read_message};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

/// How many replies can wait for a client that has stopped reading before the server waits too.
const REPLIES_HELD: usize = 16;

/// The server's input and output when it must save on the way out: `read` waits for framed stdin
/// or a shutdown signal, and `write` hands each reply to a writer thread, so a client that stops
/// reading can't hold the server in a write where it never sees the signal. A reply that can't be
/// written ends the input as end of file does. After the save, `finish` lets the writer deliver
/// the replies still queued, unless a stop came first or comes while it waits. Both threads may
/// still be blocked when the main thread exits, so they are detached. Bounded channels limit read-ahead and the replies
/// held for a client that stops reading; a full one waits for room or a stop, whichever is first.
#[expect(clippy::type_complexity, reason = "three closures that share one runtime and one set of signal streams")]
pub(super) fn interruptible_io() -> Result<(impl FnMut() -> Result<Option<String>, Error>, impl FnMut(&str) -> bool, impl FnOnce()), String>
{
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
    // Closed when the writer thread ends: every queued reply written, or the client gone.
    let (_writing, mut written) = tokio::sync::oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("mcp-stdout".into())
        .spawn(move || {
            let _writing = _writing;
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
    let stopping = Rc::new(Cell::new(false));
    // A stop signal has arrived (it takes priority over queued input and pending replies).
    let stopped = {
        let (signals, stopping) = (Rc::clone(&signals), Rc::clone(&stopping));
        move |cx: &mut Context<'_>| {
            if signals.borrow_mut().iter_mut().any(|signal| signal.poll_recv(cx).is_ready()) {
                stopping.set(true);
            }
            stopping.get()
        }
    };
    let reply = Rc::new(RefCell::new(Some(reply)));
    let write = {
        let (runtime, stopped, reply) = (Rc::clone(&runtime), stopped.clone(), Rc::clone(&reply));
        move |line: &str| {
            let Some(sender) = reply.borrow().clone() else { return false };
            let mut line = Some(line.to_string());
            runtime.block_on(async {
                let mut room = std::pin::pin!(sender.reserve());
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
    let read = {
        let (runtime, stopped) = (Rc::clone(&runtime), stopped.clone());
        move || {
            runtime.block_on(std::future::poll_fn(|cx| {
                // The session stays on the calling thread.
                if stopped(cx) {
                    return Poll::Ready(Ok(None));
                }
                receive.poll_recv(cx).map(|message| message.unwrap_or(Ok(None)))
            }))
        }
    };
    let finish = move || {
        // No more replies: the writer ends once it has written those queued.
        drop(reply.borrow_mut().take());
        runtime.block_on(std::future::poll_fn(|cx| {
            if stopped(cx) {
                return Poll::Ready(());
            }
            Pin::new(&mut written).poll(cx).map(|_| ())
        }));
    };
    Ok((read, write, finish))
}
