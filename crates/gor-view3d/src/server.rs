//! The pipe loop: reads requests on a dedicated thread, answers them one at a time, keeps the
//! hidden window's message queue serviced and leaves cleanly when stdin closes.

use std::fs::File;
use std::io::Write;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use gor_wire::fault::{EXIT_INIT_FAILED, EXIT_PANIC, EXIT_PROTOCOL, EXIT_STDOUT};
use gor_wire::wire::{self, K_FRAME};
use gor_wire::{Request, Response};

use crate::backend::{PUMP_INTERVAL, Renderer};
use crate::fault::{FaultInjection, InitError, LATE_AFTER_RENDERS, request};
use crate::io;
use crate::worker::{Handled, Worker};

/// How long a worker that failed to start waits for the host's first message, to answer it with
/// the reason.
const INIT_FAILURE_WAIT: Duration = Duration::from_secs(30);

/// Starts the worker (hidden window + GL), turning panics and errors into an [`InitError`].
pub fn start_worker(fault: FaultInjection) -> Result<Worker, InitError> {
    if fault == FaultInjection::BadGl {
        return Err(InitError::Injected);
    }
    // The wrapper-era code panicked on "display produced no GL configs"; keep that an ordinary
    // initialisation failure.
    match std::panic::catch_unwind(Renderer::new) {
        Ok(Ok(renderer)) => Ok(Worker::new(renderer)),
        Ok(Err(e)) => Err(e),
        Err(p) => {
            let text = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()));
            Err(InitError::Panicked(
                text.unwrap_or_else(|| "unknown panic".into()),
            ))
        }
    }
}

/// Requests are read on their own thread so that a closed stdin (host gone) ends the worker even
/// while the main thread is busy inside MuJoCo or stuck.
fn spawn_reader(mut stdin: File) -> mpsc::Receiver<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            loop {
                match wire::read_message(&mut stdin) {
                    Ok(Some((kind, payload))) => match Request::decode(kind, &payload) {
                        Ok(request) => {
                            if tx.send(request).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            eprintln!("worker: undecodable request: {e}");
                            io::send_fatal(&request::protocol(&format!(
                                "the worker could not decode a request: {e}"
                            )));
                            std::process::exit(EXIT_PROTOCOL);
                        }
                    },
                    Ok(None) => {
                        eprintln!("worker: stdin closed (host is gone), exiting");
                        std::process::exit(0);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        eprintln!("worker: bad input ({e}), exiting");
                        io::send_fatal(&request::protocol(&format!(
                            "the worker received bad data: {e}"
                        )));
                        std::process::exit(EXIT_PROTOCOL);
                    }
                    Err(e) => {
                        eprintln!("worker: stdin failed ({e}), exiting");
                        std::process::exit(0);
                    }
                }
            }
        })
        .expect("spawn stdin thread");
    rx
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("worker: {info}");
        io::send_fatal(&request::panicked(info));
        std::process::exit(EXIT_PANIC);
    }));
}

/// Runs the worker until the host closes stdin, sends `Shutdown`, or something fails.
pub fn serve(fault: FaultInjection) -> ExitCode {
    let stdin = io::take_stdio();
    let rx = spawn_reader(stdin);

    let mut worker = match start_worker(fault) {
        Ok(worker) => {
            eprintln!("worker: ready");
            worker
        }
        Err(e) => {
            let report = e.report();
            eprintln!("worker: {} | {}", report.summary, report.detail);
            // Tell the host why, in answer to its first message, then leave with a failure code.
            let _ = rx.recv_timeout(INIT_FAILURE_WAIT);
            let _ = io::send(&Response::error(report, true));
            return ExitCode::from(EXIT_INIT_FAILED as u8);
        }
    };
    install_panic_hook();

    let mut answered_hello = false;
    let mut renders = 0u32;
    loop {
        let request = match rx.recv_timeout(PUMP_INTERVAL) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => {
                worker.renderer_mut().pump();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if matches!(request, Request::Render { .. }) {
            renders += 1;
            if fault == FaultInjection::AbortLate && renders > LATE_AFTER_RENDERS {
                eprintln!(
                    "worker: GOR_3D_FAULT=abort-late, calling std::process::abort() mid-session"
                );
                let _ = std::io::stderr().flush();
                std::process::abort();
            }
        }
        if (fault == FaultInjection::Timeout && answered_hello)
            || (fault == FaultInjection::TimeoutLate && renders > LATE_AFTER_RENDERS)
        {
            eprintln!("worker: GOR_3D_FAULT=timeout, no longer answering");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        let is_hello = matches!(request, Request::Hello { .. });
        let write = match worker.handle(request) {
            Handled::Reply(response) => io::send(&response),
            Handled::Frame(head) => io::with_stdout(|out| {
                wire::write_message_split(out, K_FRAME, &head.encode(), worker.frame_pixels(&head))
            }),
            Handled::Bye => {
                let _ = io::send(&Response::Bye);
                break;
            }
            Handled::Fatal(response, code) => {
                let _ = io::send(&response);
                return ExitCode::from(code as u8);
            }
        };
        if let Err(e) = write {
            eprintln!("worker: stdout failed ({e}), exiting");
            return ExitCode::from(EXIT_STDOUT as u8);
        }
        if is_hello {
            answered_hello = true;
            if fault == FaultInjection::Abort {
                eprintln!("worker: GOR_3D_FAULT=abort, calling std::process::abort()");
                let _ = std::io::stderr().flush();
                std::process::abort();
            }
        }
        worker.renderer_mut().pump();
    }
    // Dropping the worker frees the MuJoCo GL objects while the context is still current.
    drop(worker);
    ExitCode::SUCCESS
}
