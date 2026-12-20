use crate::error::{self, Error, Result};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;

fn wait(child: &mut Child, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(Error::kernel)? {
            return if status.success() {
                Ok(())
            } else {
                error::kernel(format!("kernel failed with {status}"))
            };
        }
        if Instant::now() >= deadline {
            let seconds = timeout.as_secs_f64().ceil();
            return error::kernel(format!("kernel did not respond within {seconds} seconds"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn run(path: &Path, command: &str, input: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    let mut child = Command::new(path)
        .arg(command)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| Error::kernel(format!("cannot start {}: {error}", path.display())))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");

    // Drain both pipes while the parent enforces the deadline.
    thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let reader = scope.spawn(move || {
            let mut output = Vec::new();
            stdout.take(MAX_RESPONSE + 1).read_to_end(&mut output)?;
            Ok::<_, std::io::Error>(output)
        });
        let exited = wait(&mut child, timeout);
        if exited.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let output = reader
            .join()
            .map_err(|_| Error::kernel("kernel reader failed"))?
            .map_err(Error::kernel)?;
        if output.len() > MAX_RESPONSE as usize {
            return error::kernel("kernel response too large");
        }
        exited?;
        writer
            .join()
            .map_err(|_| Error::kernel("kernel writer failed"))?
            .map_err(Error::kernel)?;
        Ok(output)
    })
}
