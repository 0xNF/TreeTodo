//! Runs the real binary, with its own home and working directory. No test opens the window.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        fs::create_dir(home.work()).unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn work(&self) -> PathBuf {
        self.path("work")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_treetodo"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("TREETODO_") {
                command.env_remove(name);
            }
        }
        command
            .env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .current_dir(self.work())
            .args(args);
        command
    }

    fn ok(&self, env: &[(&str, &str)], args: &[&str]) -> String {
        let output = self.command(args).envs(env.iter().copied()).output();
        let output = output.unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let Output { status, stderr, .. } = self.command(args).output().unwrap();
        assert!(!status.success());
        String::from_utf8(stderr).unwrap()
    }
}

fn line(name: &str, path: &Path, source: &str) -> String {
    format!("{name} = \"{}\"  # {source}\n", path.display())
}

#[test]
fn command_line_beats_file_beats_environment_beats_search() {
    let home = Home::new();
    let show =
        |env: &[(&str, &str)], args: &[&str]| home.ok(env, &[&["config", "show"], args].concat());
    let env = [("TREETODO_DATA", "env.db"), ("TREETODO_THEME", "light")];

    let local = home.work().join("treetodo.db");
    assert!(show(&[], &[]).contains(&line("data", &local, "working directory")));

    home.write("data/treetodo/treetodo.db", "");
    let user = home.path("data/treetodo/treetodo.db");
    assert!(show(&[], &[]).contains(&line("data", &user, "XDG directory")));

    let shown = show(&env, &[]);
    assert!(shown.contains(&line("data", Path::new("env.db"), "environment")));
    assert!(shown.contains("theme = \"light\"  # environment"));

    home.write(
        "config/treetodo/config.toml",
        "data = \"file.db\"\ntheme = \"dark\"\n",
    );
    let shown = show(&env, &[]);
    let file = home.path("config/treetodo/file.db");
    assert!(shown.contains(&line("data", &file, "config file")));
    assert!(shown.contains("theme = \"dark\"  # config file"));

    let shown = show(&env, &["--data", "cli.db", "--theme", "system"]);
    assert!(shown.contains(&line("data", Path::new("cli.db"), "command line")));
    assert!(shown.contains("theme = \"system\"  # command line"));
}

#[test]
fn finds_the_config_file_of_the_user_before_the_local_one() {
    let home = Home::new();
    home.write("work/treetodo.toml", "theme = \"light\"");
    assert!(home.ok(&[], &["config", "show"]).contains("light"));
    home.write("config/treetodo/config.toml", "theme = \"dark\"");
    assert!(home.ok(&[], &["config", "show"]).contains("dark"));
    let path = home.ok(&[], &["config", "path"]);
    assert_eq!(
        Path::new(path.trim_end()),
        home.path("config/treetodo/config.toml")
    );
}

#[test]
fn config_commands_leave_the_database_alone() {
    let home = Home::new();
    for args in [
        ["config", "show"],
        ["config", "path"],
        ["config", "init"],
        ["config", "validate"],
    ] {
        home.ok(&[], &args);
    }
    assert!(home.fails(&["config", "init"]).contains("--force"));
    home.ok(&[], &["config", "init", "--force"]);
    assert_eq!(fs::read_dir(home.work()).unwrap().count(), 0);
    assert!(!home.path("data").exists());
}

#[test]
fn mistakes_are_reported() {
    let home = Home::new();
    assert!(
        home.fails(&["list", "--config", "none.toml"])
            .contains("config file none.toml does not exist")
    );
    assert!(
        home.fails(&["config", "validate", "--log", "a=b=c"])
            .contains("invalid setting `log`")
    );
    assert!(
        home.fails(&["edit", "7", "--title", "x"])
            .contains("node 7 does not exist")
    );
}

#[test]
fn logs_go_to_stderr_and_only_when_asked() {
    let home = Home::new();
    let output = home.command(&["add", "Milk"]).output().unwrap();
    assert_eq!(output.stdout, b"[ ] 1 Milk\n");
    assert_eq!(output.stderr, b"");
    let output = home.command(&["list", "--log", "info"]).output().unwrap();
    assert_eq!(output.stdout, b"[ ] 1 Milk\n");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("treetodo.db"), "{log}");
}

#[test]
fn json_can_be_asked_for_with_a_variable() {
    let home = Home::new();
    for (value, json) in [("1", true), ("true", true), ("0", false), ("", false)] {
        let text = home.ok(&[("TREETODO_JSON", value)], &["list"]);
        assert_eq!(text.starts_with("[]"), json, "{value:?}: {text}");
    }
}

#[test]
fn survives_a_reader_that_goes_away() {
    let home = Home::new();
    let long = "x".repeat(100_000);
    for _ in 0..5 {
        home.ok(&[], &["add", &long]);
    }
    let mut child = home
        .command(&["list"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // More than fits in a pipe, so the program is still writing when the reader leaves.
    drop(child.stdout.take());
    let mut errors = String::new();
    let mut stderr = child.stderr.take().unwrap();
    stderr.read_to_string(&mut errors).unwrap();
    assert!(child.wait().unwrap().success(), "{errors}");
    assert_eq!(errors, "");
}

#[test]
fn the_version_names_the_commit() {
    let expected = format!(
        "treetodo {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        env!("GIT_COMMIT")
    );
    assert_eq!(Home::new().ok(&[], &["--version"]), expected);
}
