use std::{sync::mpsc, thread, time::Duration};

use pyo3::prelude::*;

fn runs_without_signals(py: Python<'_>) -> PyResult<bool> {
    let thread = py.import("_thread")?;
    if let Some(is_main_interpreter) = thread.getattr_opt("_is_main_interpreter")? {
        if !is_main_interpreter.call0()?.is_truthy()? {
            return Ok(true);
        }
    }
    if let Some(main_ident) = thread.getattr_opt("_get_main_thread_ident")? {
        return thread.call_method0("get_ident")?.ne(main_ident.call0()?);
    }
    // On Python 3.12, the first importer of threading can be recorded as its
    // main thread. An unrecognized caller may be the actual signal handler.
    let threading = py.import("threading")?;
    let current = threading.call_method0("current_thread")?;
    let Some(dummy_thread) = threading.getattr_opt("_DummyThread")? else {
        return Ok(false);
    };
    Ok(!current.is(&threading.call_method0("main_thread")?)
        && !current.is_instance(&dummy_thread)?)
}

pub(crate) fn run<T: Send>(
    py: Python<'_>,
    operation: impl FnOnce() -> kiyosi::Result<T> + Send,
) -> PyResult<kiyosi::Result<T>> {
    py.check_signals()?;
    if runs_without_signals(py)? {
        return Ok(py.detach(operation));
    }
    let token = kiyosi::CancellationToken::default();
    thread::scope(|scope| {
        let (sender, mut receiver) = mpsc::sync_channel(1);
        let worker_token = token.clone();
        let worker = thread::Builder::new()
            .name("kiyosi-request".into())
            .spawn_scoped(scope, move || {
                let result = worker_token.run(operation);
                let _ = sender.send(());
                result
            })?;
        let mut interrupted = None;
        loop {
            let finished = py.detach({
                let receiver = &mut receiver;
                move || receiver.recv_timeout(Duration::from_millis(10))
            });
            match finished {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Err(error) = py.check_signals() {
                        token.cancel();
                        interrupted = Some(error);
                        break;
                    }
                }
            }
        }
        let result = py
            .detach(|| worker.join())
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        if let Some(error) = interrupted {
            return Err(error);
        }
        py.check_signals()?;
        Ok(result)
    })
}
