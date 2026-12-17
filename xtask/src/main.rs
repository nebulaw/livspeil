// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Project automation. Run with `cargo xtask <task>`.

use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use livspeil_release::{
    Fonts, Install, LinkOutcome, Manifest, Store, command_link, font_link, release_id, utc_date,
};

mod api;
mod sweep;

const HELP: &str = "\
cargo xtask <task>

TASKS:
    check    sweep the build cache (units unused for 3 days), fmt --check,
             the API indexes are up to date, clippy -D warnings, serialized
             tests, then license checks when the tools are installed
             (cargo-deny, reuse)
    sweep [--days N]
             Delete the build cache's compiled units no build has written
             for N days (default 3); Cargo never removes old ones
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
    release
             Build and atomically install a local CLI/Live release; HEAD
             must be exactly at a Git tag and the tree must be clean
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
        Some("sweep") => sweep_args(),
        Some("api") => api::run(std::env::args().nth(2).as_deref() == Some("--check")),
        Some("fmt") => run("cargo", &["fmt", "--all"]),
        Some("test") => run("cargo", &["test", "--workspace", "--", "--test-threads=1"]),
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
        Some("release") => release(std::env::args().skip(2).collect()),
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

/// Build and install the two programs that make up an owner's local
/// release, with the type families (D99). The store owns atomic installation and refuses to replace files
/// that are not its symlinks; this command only supplies validated inputs.
fn release(args: Vec<String>) -> bool {
    if !args.is_empty() {
        eprintln!("usage: cargo xtask release");
        return false;
    }
    let dirty = !git_output(&["status", "--porcelain"]).is_empty();
    if dirty {
        eprintln!("refusing a dirty tree; commit the release inputs first");
        return false;
    }
    let commit = git_output(&["rev-parse", "HEAD"]);
    if commit.is_empty() {
        eprintln!("cannot determine the current git commit");
        return false;
    }
    let tag = git_output(&["describe", "--exact-match", "--tags", "HEAD"]);
    if tag.is_empty() {
        eprintln!("refusing an untagged commit; create a Git tag at HEAD first");
        return false;
    }
    let seconds = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(_) => {
            eprintln!("system clock is before the Unix epoch");
            return false;
        }
    };
    let date = utc_date(seconds);
    let Some(id) = release_id(&date, &commit, dirty) else {
        eprintln!("cannot make a release id from {date} and {commit}");
        return false;
    };

    if !run(
        "cargo",
        &[
            "build",
            "--release",
            "-p",
            "livspeil-cli",
            "-p",
            "livspeil-live",
        ],
    ) {
        return false;
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("target"));
    let binaries = [
        target.join("release/livspeil"),
        target.join("release/livspeil-live"),
    ];

    let store = match Store::from_env(|key| std::env::var(key).ok()) {
        Some(store) => store,
        None => {
            eprintln!("cannot find XDG_DATA_HOME or an absolute HOME");
            return false;
        }
    };
    let previous = store.newest();
    let changes = match previous.as_ref() {
        Some(previous) => {
            let base = &previous.manifest.commit;
            git_lines(&["log", &format!("{base}..HEAD"), "--format=%s"])
        }
        None => git_lines(&["log", "-n", "1000", "--format=%s"]),
    };
    let manifest = Manifest {
        id,
        commit,
        version: None,
        name: None,
        candidate: None,
        source: None,
        tag: Some(tag.clone()),
        date,
        previous: previous.map(|release| release.id().to_owned()),
        dirty,
        changes,
    };
    match store.install(Install {
        manifest,
        binaries: binaries.to_vec(),
        command_link: command_link(|key| std::env::var(key).ok()),
        fonts: Some(Fonts {
            families: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/fonts"),
            link: font_link(|key| std::env::var(key).ok()),
        }),
    }) {
        Ok(installed) => {
            println!(
                "installed {} from tag {tag} in {}",
                installed.release.id(),
                store.root().display()
            );
            if let LinkOutcome::Made(link) = &installed.font_link {
                println!(
                    "the current release's fonts are shown at {}",
                    link.display()
                );
            }
            if installed.made_current {
                println!("first release is current");
            } else {
                println!("not made current; run `livspeil update` to select it");
            }
            true
        }
        Err(error) => {
            eprintln!("release install failed: {error}");
            false
        }
    }
}

fn git_output(args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn git_lines(args: &[&str]) -> Vec<String> {
    git_output(args)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `sweep [--days N]`.
fn sweep_args() -> bool {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let days = match args.as_slice() {
        [] => Some(sweep::CHECK_DAYS),
        [flag, n] if flag == "--days" => n.parse().ok(),
        _ => None,
    };
    match days {
        Some(days) => sweep::run(days),
        None => {
            eprintln!("usage: cargo xtask sweep [--days N]");
            false
        }
    }
}

fn check() -> bool {
    // The cache only grows otherwise (see `sweep`); a failed sweep does
    // not fail the check.
    sweep::run(sweep::CHECK_DAYS);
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
        // Floor's protocol tests create real Wayland sockets. Keeping the
        // workspace test phase single-threaded avoids cross-test socket and
        // compositor contention while preserving parallel compilation.
        && run(
            "cargo",
            &["test", "--workspace", "--", "--test-threads=1"],
        )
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
