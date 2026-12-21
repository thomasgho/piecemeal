use crate::support::{KERNEL, Scratch};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Installation {
    scratch: Scratch,
}

impl Installation {
    fn debug() -> Self {
        Self::new(env!("CARGO_BIN_EXE_piecemeal"), KERNEL)
    }

    fn release() -> Self {
        Self::new("dist/bin/piecemeal", "dist/libexec/piecemeal/kernel")
    }

    fn new(command: &str, kernel: &str) -> Self {
        let installation = Self {
            scratch: Scratch::new("installed here"),
        };
        for directory in ["bin", "libexec/piecemeal", "work"] {
            fs::create_dir_all(installation.scratch.file(directory)).unwrap();
        }
        installation.copy(command, "bin/piecemeal");
        installation.copy(kernel, "libexec/piecemeal/kernel");
        installation
    }

    fn copy(&self, from: &str, to: &str) {
        let copied = Command::new("cp")
            .arg(from)
            .arg(self.scratch.file(to))
            .status();
        assert!(copied.unwrap().success());
    }

    fn kernel(&self) -> PathBuf {
        self.scratch.file("libexec/piecemeal/kernel")
    }

    fn work(&self) -> PathBuf {
        self.scratch.file("work")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(self.scratch.file("bin/piecemeal"))
            .args(args)
            .current_dir(self.work())
            .output()
            .unwrap()
    }

    fn replace_kernel(&self, script: &str) {
        fs::remove_file(self.kernel()).unwrap();
        let written = Command::new("sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod 755 \"$2\"",
                "sh",
            ])
            .arg(script)
            .arg(self.kernel())
            .status();
        assert!(written.unwrap().success());
    }

    fn doctor_fails(&self, reason: &str) {
        let output = self.run(&["doctor"]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains(reason), "{message}");
    }
}

fn exists(directory: &Path, name: &str) -> bool {
    directory.join(name).is_file()
}

#[test]
fn init_never_overwrites() {
    let installed = Installation::debug();
    let work = installed.work();
    assert!(installed.run(&["doctor"]).status.success());
    assert!(installed.run(&["init"]).status.success());
    for name in ["piecemeal.yaml", "writer.yaml", "publisher.yaml"] {
        assert!(exists(&work, name), "{name}");
    }
    let ledger = ["--ledger", "try.sqlite"];
    let writer = [
        "--create",
        "--new-sandbox",
        "writer",
        "--policy",
        "writer.yaml",
    ];
    let recorded = installed.run(&[&["record"], &ledger[..], &writer].concat());
    assert!(recorded.status.success());
    let publisher = ["--new-sandbox", "publisher", "--policy", "publisher.yaml"];
    let checked = installed.run(&[&["check"], &ledger[..], &publisher].concat());
    assert_eq!(checked.status.code(), Some(1));
    let route = "customer-data → writer → docs → publisher → release-collector";
    assert!(String::from_utf8(checked.stdout).unwrap().contains(route));

    fs::remove_file(work.join("writer.yaml")).unwrap();
    assert!(!installed.run(&["init"]).status.success());
    assert!(!exists(&work, "writer.yaml"));
}

#[test]
#[ignore = "needs make build"]
fn release_runs_only_its_own_kernel() {
    let installed = Installation::release();
    installed.replace_kernel("echo piecemeal/1");
    installed.doctor_fails("is not the kernel this command was built with");
    fs::remove_file(installed.kernel()).unwrap();
    installed.doctor_fails("cannot read");
}

#[test]
fn doctor_detects_broken_kernels() {
    let installed = Installation::debug();
    let opening = "printf 'piecemeal/1\\nsources secret\\nsinks public mirror\\n'; ";
    let approves_a_leak = format!(
        "{opening}printf 'add secret worker\\napprove worker\\nadd worker public public mirror\\n\
         approve public mirror\\n'; sleep 9"
    );
    let misreads_the_change = format!("{opening}printf 'add worker secret\\napprove\\n'; sleep 9");
    for (script, reason) in [
        (
            "echo piecemeal/0; sleep 9",
            "understood the request differently",
        ),
        ("exit 1", "the kernel stopped"),
        (&approves_a_leak, "did not reject a known leak"),
        (&misreads_the_change, "understood the request differently"),
        ("exec sleep 30", "did not answer"),
    ] {
        installed.replace_kernel(script);
        installed.doctor_fails(reason);
    }
    fs::remove_file(installed.kernel()).unwrap();
    installed.doctor_fails("cannot start");
}
