use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;

fn wait(child: &mut Child, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("kernel failed with {status}"))
            };
        }
        if Instant::now() >= deadline {
            let seconds = timeout.as_secs_f64().ceil();
            return Err(format!("kernel did not respond within {seconds} seconds"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn run(
    path: &Path,
    command: &str,
    input: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut child = Command::new(path)
        .arg(command)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", path.display()))?;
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
            .map_err(|_| "kernel reader failed")?
            .map_err(|error| error.to_string())?;
        if output.len() > MAX_RESPONSE as usize {
            return Err("kernel response too large".into());
        }
        exited?;
        writer
            .join()
            .map_err(|_| "kernel writer failed")?
            .map_err(|error| error.to_string())?;
        Ok(output)
    })
}
