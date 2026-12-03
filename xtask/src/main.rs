// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Project automation. Run with `cargo xtask <task>`.

use std::process::{Command, ExitCode, Stdio};

mod api;

const HELP: &str = "\
cargo xtask <task>

TASKS:
    check    fmt --check, the API indexes are up to date, clippy -D
             warnings, tests, then license checks when the tools are
             installed (cargo-deny, reuse)
    api      Write docs/api/<crate>.md, an index of each library crate's
             public API (signatures and first doc sentences); `api --check`
             only reports what is out of date
    fmt      Format the whole workspace
    test     Run all tests
    bench    Run all benchmarks (release mode, criterion); extra arguments
             go to criterion, e.g. `cargo xtask bench -- --quick`
    node-specs
             Regenerate crates/livspeil-nodes-core/specs/*.node.toml from the
             registered nodes (keeping `description` and [[tests]]), create
             files for new nodes and refresh docs/nodes.md; then run their
             [[tests]]
    wasm-example
             Assemble examples/wasm/hello-node/hello-node.wat into the
             committed hello-node.wasm fixture (the Rust wasm targets are
             not needed), then run the wasm host tests
    shot     Render the Livspeil UI screenshot scenes to target/shots/*.png
             with the CPU reference rasterizer; arguments go to
             livspeil-ui-shot, e.g. `cargo xtask shot frost-panel --gpu`
             (--gpu also renders on the GPU and compares, --list, --out DIR).
             Refresh goldens with
             `UPDATE_GOLDEN=1 cargo test -p livspeil-ui-shot`
    deny     Run cargo-deny (license and advisory checks)
    reuse    Run reuse lint (SPDX compliance)
";

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let ok = match task.as_deref() {
        Some("check") => check(),
        Some("api") => api::run(std::env::args().nth(2).as_deref() == Some("--check")),
        Some("fmt") => run("cargo", &["fmt", "--all"]),
        Some("test") => run("cargo", &["test", "--workspace"]),
        Some("bench") => bench(),
        Some("node-specs") => run_with_env(
            "cargo",
            &["test", "-p", "livspeil-nodes-core", "--test", "node_specs"],
            ("UPDATE_NODE_SPECS", "1"),
        ),
        Some("wasm-example") => {
            run_with_env(
                "cargo",
                &[
                    "test",
                    "-p",
                    "livspeil-wasm-host",
                    "--test",
                    "hello",
                    "fixture_is_up_to_date",
                ],
                ("UPDATE_GOLDEN", "1"),
            ) && run("cargo", &["test", "-p", "livspeil-wasm-host"])
        }
        Some("shot") => shot(),
        Some("deny") => run_required("cargo", &["deny", "check"], "cargo-deny"),
        Some("reuse") => run_required("reuse", &["lint"], "reuse"),
        None | Some("help" | "-h" | "--help") => {
            print!("{HELP}");
            true
        }
        Some(other) => {
            eprintln!("unknown task '{other}'\n");
            eprint!("{HELP}");
            false
        }
    };
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn check() -> bool {
    run("cargo", &["fmt", "--all", "--", "--check"])
        && api::run(true)
        && run(
            "cargo",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        )
        && run("cargo", &["test", "--workspace"])
        && run_optional("cargo", &["deny", "check"], "cargo-deny")
        && run_optional("reuse", &["lint"], "reuse")
}

/// Run every criterion benchmark in the workspace. Arguments after
/// `cargo xtask bench` are passed on (a leading `--` is accepted).
fn bench() -> bool {
    let extra: Vec<String> = std::env::args()
        .skip(2)
        .skip_while(|arg| arg == "--")
        .collect();
    let mut args = vec!["bench", "--workspace", "--bench", "*"];
    if !extra.is_empty() {
        args.push("--");
        args.extend(extra.iter().map(String::as_str));
    }
    run("cargo", &args)
}

/// Render UI screenshots. Arguments after `cargo xtask shot` are passed on.
fn shot() -> bool {
    let extra: Vec<String> = std::env::args().skip(2).collect();
    let mut args = vec!["run", "--quiet", "-p", "livspeil-ui-shot", "--"];
    args.extend(extra.iter().map(String::as_str));
    run("cargo", &args)
}

/// Run a command, inheriting stdio. Returns whether it succeeded.
fn run(program: &str, args: &[&str]) -> bool {
    eprintln!("$ {program} {}", args.join(" "));
    match Command::new(program).args(args).status() {
        Ok(status) => status.success(),
        Err(err) => {
            eprintln!("failed to start {program}: {err}");
            false
        }
    }
}

/// Like [`run`], with one extra environment variable.
fn run_with_env(program: &str, args: &[&str], (key, value): (&str, &str)) -> bool {
    eprintln!("$ {key}={value} {program} {}", args.join(" "));
    match Command::new(program).args(args).env(key, value).status() {
        Ok(status) => status.success(),
        Err(err) => {
            eprintln!("failed to start {program}: {err}");
            false
        }
    }
}

/// Like [`run`], but a missing tool is a failure with an install hint.
fn run_required(program: &str, args: &[&str], tool: &str) -> bool {
    if !tool_available(program, args.first().copied()) {
        eprintln!("{tool} is not installed");
        return false;
    }
    run(program, args)
}

/// Like [`run`], but a missing tool is skipped (CI runs these as separate jobs).
fn run_optional(program: &str, args: &[&str], tool: &str) -> bool {
    if !tool_available(program, args.first().copied()) {
        eprintln!("skipping {tool}: not installed");
        return true;
    }
    run(program, args)
}

/// For `cargo <sub>` tools, probe `cargo <sub> --version`; otherwise
/// `<program> --version`.
fn tool_available(program: &str, subcommand: Option<&str>) -> bool {
    let mut cmd = Command::new(program);
    if program == "cargo"
        && let Some(sub) = subcommand
    {
        cmd.arg(sub);
    }
    cmd.arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.status().is_ok_and(|status| status.success())
}
