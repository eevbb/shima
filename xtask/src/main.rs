//! Build helper: `cargo xtask <command>`. Keeps everything in Rust/cargo, no make/just/node.

#![cfg_attr(test, allow(clippy::unwrap_used))]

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
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask sits in the workspace root").to_owned()
}

fn ui_dir() -> PathBuf {
    root().join("crates").join("shima-ui")
}

fn run(cmd: &mut Command) -> Result<(), String> {
    eprintln!("$ {cmd:?}");
    let status = cmd.status().map_err(|e| format!("failed to start {}: {e}", cmd.get_program().display()))?;
    if status.success() { Ok(()) } else { Err(format!("{} failed ({status})", cmd.get_program().display())) }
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

/// Leptos's `view!` ends an attribute's value at a bare `<` or `>`: in
/// `disabled=move || i >= last` the tag closes at `>`, the rest becomes text,
/// and it still compiles. Such values must be wrapped in braces.
fn check_view_comparisons() -> Result<(), String> {
    let dir = ui_dir().join("src");
    let mut found = Vec::new();
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("reading {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        for (n, line) in text.lines().enumerate() {
            if let Some(value) = unbraced_comparison(line) {
                found.push(format!("{}:{}: {value}", path.display(), n + 1));
            }
        }
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "comparisons in view attributes must be in braces, e.g. disabled={{move || a >= b}}:\n{}",
            found.join("\n")
        ))
    }
}

/// The value of an `attr=value` on this line that isn't in braces or quotes
/// and compares with `<` or `>`.
fn unbraced_comparison(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    for (i, _) in line.match_indices('=') {
        let before = i.checked_sub(1).map(|j| bytes[j]);
        let after = bytes.get(i + 1).copied();
        let attr = before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !attr || matches!(after, Some(b'{' | b'"' | b'=' | b'>') | None) {
            continue;
        }
        // Only markup: the attribute name follows a space, inside a tag.
        let name_start = line[..i].rfind(|c: char| !(c.is_ascii_alphanumeric() || "_-:".contains(c)))?;
        if !line[..=name_start].ends_with(' ')
            || !line[..name_start].contains('<')
                && !line.trim_start().starts_with(|c: char| c.is_ascii_lowercase())
        {
            continue;
        }
        let value = line[i + 1..].trim_end().trim_end_matches("/>").trim_end_matches('>');
        let compares = [" >= ", " <= ", " > ", " < "].iter().any(|op| value.contains(op));
        if compares && value.starts_with("move") {
            return Some(value);
        }
    }
    None
}

fn check() -> Result<(), String> {
    check_view_comparisons()?;
    run(cargo().args(["fmt", "--all", "--check"]))?;
    // The UI too: it is linted natively as well as for wasm, as editors do,
    // and size-based lints only fire with 64-bit pointers.
    run(cargo().args(["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]))?;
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

#[cfg(test)]
mod tests {
    use super::unbraced_comparison;

    #[test]
    fn finds_unbraced_comparisons_in_markup() {
        assert!(unbraced_comparison(r"<button disabled=move || i >= last() on:click=x>").is_some());
        assert!(unbraced_comparison(r"    disabled=move || a + 1 >= count || busy()").is_some());
        assert!(unbraced_comparison(r"<button disabled={move || i >= last()}>").is_none());
        assert!(unbraced_comparison(r"    let ok = move || a >= b;").is_none());
        assert!(unbraced_comparison(r"<button disabled=move || i == 0>").is_none());
        assert!(unbraced_comparison(r"if x == y && a > b {").is_none());
    }
}
