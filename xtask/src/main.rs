//! Build helper: `cargo xtask <command>`. Keeps everything in Rust/cargo, no make/just/node.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};

const USAGE: &str = "\
usage: cargo xtask <command> [--release] [-- <shima args>]

commands:
  build   build the UI with Trunk, then the server binary
  run     build, then run the server
  dev     rebuild the UI on change (trunk watch) while running the server;
          refresh the browser to pick up UI changes
  check   fmt --check, clippy (native + wasm) and tests";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned()
}

fn ui_dir() -> PathBuf {
    root().join("crates").join("shima-ui")
}

fn run(cmd: &mut Command) -> Result<(), String> {
    eprintln!("$ {cmd:?}");
    let status = cmd.status().map_err(|e| format!("failed to start {:?}: {e}", cmd.get_program()))?;
    if status.success() { Ok(()) } else { Err(format!("{:?} failed ({status})", cmd.get_program())) }
}

fn cargo() -> Command {
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(root());
    cmd
}

fn trunk(args: &[&str], release: bool) -> Command {
    let mut cmd = Command::new("trunk");
    cmd.current_dir(ui_dir()).args(args);
    if release {
        cmd.arg("--release");
    }
    cmd
}

fn server(release: bool, verb: &str, extra: &[String]) -> Command {
    let mut cmd = cargo();
    cmd.args([verb, "--package", "shima-server"]);
    if release {
        cmd.arg("--release");
    }
    if verb == "run" {
        cmd.arg("--").args(extra);
    }
    cmd
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (ours, extra) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], args[i + 1..].to_vec()),
        None => (&args[..], Vec::new()),
    };
    let release = ours.iter().any(|a| a == "--release");
    let command = ours.iter().find(|a| !a.starts_with('-')).map(String::as_str);

    let result = match command {
        Some("build") => {
            run(&mut trunk(&["build"], release)).and_then(|()| run(&mut server(release, "build", &[])))
        }
        Some("run") => {
            run(&mut trunk(&["build"], release)).and_then(|()| run(&mut server(release, "run", &extra)))
        }
        Some("dev") => dev(release, &extra),
        Some("check") => check(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn dev(release: bool, extra: &[String]) -> Result<(), String> {
    // Build once up front so the server has a UI to serve immediately.
    run(&mut trunk(&["build"], release))?;
    let mut watch =
        trunk(&["watch"], release).spawn().map_err(|e| format!("failed to start trunk watch: {e}"))?;
    // Debug builds of the server read UI files from disk, so rebuilt assets
    // show up on browser refresh without restarting the server.
    let result = run(&mut server(release, "run", extra));
    kill(&mut watch);
    result
}

fn check() -> Result<(), String> {
    run(cargo().args(["fmt", "--all", "--check"]))?;
    run(cargo().args([
        "clippy",
        "--workspace",
        "--exclude",
        "shima-ui",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]))?;
    run(cargo().args([
        "clippy",
        // shima-core is shared with the browser, so it must build for wasm too.
        "--package",
        "shima-ui",
        "--package",
        "shima-core",
        "--target",
        "wasm32-unknown-unknown",
        "--",
        "-D",
        "warnings",
    ]))?;
    run(cargo().args(["test", "--workspace", "--exclude", "shima-ui"]))?;
    // The UI's pure logic (markdown) also runs natively.
    run(cargo().args(["test", "--package", "shima-ui"]))
}
