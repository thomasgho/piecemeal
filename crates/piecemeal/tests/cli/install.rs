use crate::support::command::write_script;
use crate::support::{KERNEL, Scratch, top};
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
        Self::new(
            top!("dist/bin/piecemeal"),
            top!("dist/libexec/piecemeal/kernel"),
        )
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
        write_script(&self.kernel(), script);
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
    for name in [
        "catalog.yaml",
        "writer-policy.yaml",
        "publisher-policy.yaml",
    ] {
        assert!(exists(&work, name), "{name}");
    }
    let ledger = ["--ledger", "try.sqlite"];
    let writer = [
        "--create",
        "--new-sandbox",
        "writer",
        "--policy",
        "writer-policy.yaml",
    ];
    let recorded = installed.run(&[&["record"], &ledger[..], &writer].concat());
    assert!(recorded.status.success());
    let publisher = [
        "--new-sandbox",
        "publisher",
        "--policy",
        "publisher-policy.yaml",
    ];
    let checked = installed.run(&[&["check"], &ledger[..], &publisher].concat());
    assert_eq!(checked.status.code(), Some(1));
    let route = "customer-data → writer → docs → publisher → release-collector";
    assert!(String::from_utf8(checked.stdout).unwrap().contains(route));

    fs::remove_file(work.join("writer-policy.yaml")).unwrap();
    assert!(!installed.run(&["init"]).status.success());
    assert!(!exists(&work, "writer-policy.yaml"));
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
         approve public mirror\\n'; exec sleep 9"
    );
    let misreads_the_change =
        format!("{opening}printf 'add worker secret\\napprove\\n'; exec sleep 9");
    for (script, reason) in [
        (
            "echo piecemeal/0; exec sleep 9",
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

#[test]
fn defaults_to_the_service_directories() {
    let installed = Installation::debug();
    let home = installed.scratch.file("home");
    let run = |args: &[&str], state: Option<&str>, home: Option<&Path>| {
        let mut command = Command::new(installed.scratch.file("bin/piecemeal"));
        command.args(args).current_dir(installed.work());
        command.env_remove("HOME").env_remove("XDG_STATE_HOME");
        command.env_remove("XDG_CONFIG_HOME");
        command.envs(home.map(|home| ("HOME", home)));
        command.envs(state.map(|state| ("XDG_STATE_HOME", state)));
        let output = command.output().unwrap();
        [output.stdout, output.stderr].concat()
    };
    let socket = |state: Option<&str>| {
        let said = run(&["gateway-config"], state, Some(&home));
        let said = String::from_utf8(said).unwrap();
        let path = said.split('"').find(|part| part.ends_with(".sock"));
        PathBuf::from(path.unwrap().trim_start_matches("unix://"))
    };
    let in_home = home.join(".local/state/piecemeal/interceptor.sock");
    assert_eq!(socket(None), in_home);
    assert_eq!(socket(Some("relative")), in_home);
    let elsewhere = installed.scratch.file("state");
    let set = socket(Some(elsewhere.to_str().unwrap()));
    assert_eq!(set, elsewhere.join("piecemeal/interceptor.sock"));

    let said = |args: &[&str], home| String::from_utf8(run(args, None, home)).unwrap();
    let ledger = home.join(".local/state/piecemeal/ledger.sqlite");
    let status = said(&["status"], Some(&home));
    assert!(
        status.contains(&format!("{}: there is no ledger", ledger.display())),
        "{status}"
    );
    let catalog = home.join(".config/piecemeal/catalog.yaml");
    let check = said(&["openclaw-check"], Some(&home));
    assert!(check.contains(&catalog.display().to_string()), "{check}");
    let unset = said(&["status"], None);
    assert!(
        unset.contains("neither XDG_STATE_HOME nor HOME is set"),
        "{unset}"
    );
}
