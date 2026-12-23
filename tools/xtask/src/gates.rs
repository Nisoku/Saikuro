use std::io::Write;

use anyhow::Context;

use crate::config::Config;
use crate::paths;
use crate::run;

fn root() -> std::path::PathBuf {
    paths::repo_root()
}

fn require(tool: &str) -> anyhow::Result<()> {
    if run::which(tool) {
        Ok(())
    } else {
        anyhow::bail!("{tool} is not installed. Run `cargo xtask setup` to sync tools/tools.toml.")
    }
}

pub fn deny() -> anyhow::Result<()> {
    require("cargo-deny")?;
    let manifest = paths::engine_manifest().display().to_string();
    let config = paths::deny_config().display().to_string();
    run::run(
        &root(),
        "cargo",
        [
            "deny",
            "--manifest-path",
            manifest.as_str(),
            "--config",
            config.as_str(),
            "check",
        ],
    )
    .with_context(|| "cargo deny check")
}

pub fn audit() -> anyhow::Result<()> {
    require("cargo-audit")?;
    run::run(&root(), "cargo", ["audit"]).with_context(|| "cargo audit")
}

pub fn miri() -> anyhow::Result<()> {
    let status = std::process::Command::new("cargo")
        .args([
            "+nightly",
            "miri",
            "run",
            "-p",
            "saikuro-tests",
            "--no-default-features",
            "--features",
            "embedded",
            "--bin",
            "embedded-host",
        ])
        .current_dir(root())
        .env("MIRIFLAGS", "-Zmiri-strict-provenance")
        .status()
        .context("spawn miri")?;
    if !status.success() {
        anyhow::bail!("miri exited with {status}");
    }
    Ok(())
}

pub fn typos() -> anyhow::Result<()> {
    require("typos")?;
    run::run(&root(), "typos", &[] as &[&str]).with_context(|| "typos")
}

const GEIGER_BASELINE: &str = "geiger.baseline";

pub(crate) fn sha256_hex(input: impl AsRef<[u8]>) -> String {
    use sha2::Digest;
    use sha2::Sha256;
    let mut hasher = Sha256::new();
    hasher.update(input.as_ref());
    let out = hasher.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn baseline_path(name: &str) -> std::path::PathBuf {
    paths::baselines_dir().join(name)
}

const ENGINE_FEATURES: [&str; 4] = ["native", "no_std", "wasm", "embedded"];

struct GeigerMember {
    name: String,
    manifest_path: std::path::PathBuf,
    required_features: Vec<String>,
}

fn workspace_members() -> anyhow::Result<Vec<GeigerMember>> {
    use serde_json::Value;
    let out = run::run_capture(&root(), "cargo", ["metadata", "--format-version", "1"])
        .with_context(|| "cargo metadata")?;
    if !out.status.success() {
        anyhow::bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let json: Value = serde_json::from_slice(&out.stdout).context("parse cargo metadata")?;
    let workspace_members = json
        .get("workspace_members")
        .and_then(Value::as_array)
        .context("metadata has no workspace_members")?;
    let packages = json
        .get("packages")
        .and_then(Value::as_array)
        .context("metadata has no packages")?;
    let mut members = Vec::new();
    for id in workspace_members {
        let id = id.as_str().context("workspace member id not a string")?;
        let pkg = packages
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
            .context("workspace member missing from packages")?;
        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .context("package has no name")?
            .to_string();
        let manifest_path = pkg
            .get("manifest_path")
            .and_then(Value::as_str)
            .context("package has no manifest_path")?
            .to_string();
        let mut required_features = std::collections::BTreeSet::new();
        for target in pkg
            .get("targets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(reqs) = target.get("required-features").and_then(Value::as_array) {
                for req in reqs.iter().filter_map(Value::as_str) {
                    required_features.insert(req.to_string());
                }
            }
        }
        members.push(GeigerMember {
            name,
            manifest_path: std::path::PathBuf::from(manifest_path),
            required_features: required_features.into_iter().collect(),
        });
    }
    members.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(members)
}

pub fn geiger(update: bool) -> anyhow::Result<()> {
    require("cargo-geiger")?;
    // cargo-geiger 0.13.0 embeds cargo-lib 0.86.0
    // See: https://github.com/rust-lang/cargo/pull/12708
    run::run(&root(), "cargo", ["fetch", "--locked"]).with_context(|| "cargo fetch")?;
    let members = workspace_members()?;
    let mut report = std::collections::BTreeMap::new();
    for member in &members {
        let engines: Vec<&str> = ENGINE_FEATURES
            .iter()
            .copied()
            .filter(|engine| member.required_features.iter().any(|f| f == engine))
            .collect();
        if engines.len() > 1 {
            println!(
                "geiger: skipping {} (targets require engines {engines:?})",
                member.name
            );
            continue;
        }
        print!("geiger: scanning {} ... ", member.name);
        std::io::stdout().flush().ok();
        // cargo-geiger only accepts absolute manifest paths.
        let manifest = if member.manifest_path.is_absolute() {
            member.manifest_path.clone()
        } else {
            root().join(&member.manifest_path)
        };
        let manifest = manifest
            .canonicalize()
            .with_context(|| format!("canonicalize {}", manifest.display()))?
            .display()
            .to_string();
        let out = run::run_capture(
            &root(),
            "cargo",
            [
                "geiger",
                "--output-format",
                "Json",
                "--manifest-path",
                manifest.as_str(),
            ],
        )
        .with_context(|| format!("geiger run for {}", member.name))?;
        if !out.status.success() {
            std::io::stdout().write_all(&out.stdout)?;
            std::io::stderr().write_all(&out.stderr)?;
            anyhow::bail!(
                "geiger exited with {status} for {name}",
                status = out.status,
                name = member.name
            );
        }
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout)
            .with_context(|| format!("parse geiger report for {}", member.name))?;
        let unsafety = parsed
            .get("packages")
            .and_then(serde_json::Value::as_array)
            .and_then(|packages| {
                packages.iter().find(|pkg| {
                    pkg.get("package")
                        .and_then(|pkg| pkg.get("id"))
                        .and_then(|id| id.get("name"))
                        .and_then(serde_json::Value::as_str)
                        == Some(member.name.as_str())
                })
            })
            .and_then(|pkg| pkg.get("unsafety"))
            .with_context(|| {
                format!(
                    "geiger report for {} has no metrics for the crate itself",
                    member.name
                )
            })?;
        report.insert(member.name.clone(), unsafety.clone());
        println!("done");
    }
    let digest = sha256_hex(serde_json::to_vec(&report).context("serialize geiger report")?);
    let baseline = baseline_path(GEIGER_BASELINE);
    if update {
        if let Some(dir) = baseline.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&baseline, &digest)
            .with_context(|| format!("write {}", baseline.display()))?;
        println!("geiger: baseline written to {}", baseline.display());
        return Ok(());
    }
    if !baseline.is_file() {
        anyhow::bail!("geiger baseline missing. Run `cargo xtask geiger --update` to record one.");
    }
    let expected = std::fs::read_to_string(&baseline)
        .with_context(|| format!("read {}", baseline.display()))?
        .trim()
        .to_string();
    if digest != expected {
        anyhow::bail!(
            "geiger baseline drifted ({}). Re-run `cargo xtask geiger --update` only after \
             reviewing the unsafety diff.",
            baseline.display()
        );
    }
    println!("geiger: ok (baseline {GEIGER_BASELINE})");
    Ok(())
}

pub fn outdated() -> anyhow::Result<()> {
    const OUTDATED_EXIT_CODE: i32 = 42;

    require("cargo-outdated")?;
    // Legacy compatibility versions remain required by embedded HAL and websocket
    let status = std::process::Command::new("cargo")
        .args([
            "outdated",
            "--exit-code",
            "42",
            "--ignore",
            "rand_core,embedded-hal,nb,void",
        ])
        .current_dir(root())
        .status()
        .context("cargo outdated")?;
    match status.code() {
        Some(0) => Ok(()),
        Some(OUTDATED_EXIT_CODE) => {
            if std::env::var_os("GITHUB_ACTIONS").is_some() {
                println!("::warning::Outdated Rust dependencies detected.");
            } else {
                eprintln!("warning: outdated Rust dependencies detected");
            }
            Ok(())
        }
        _ => anyhow::bail!("cargo outdated exited with {status}"),
    }
}

pub fn spellcheck() -> anyhow::Result<()> {
    require("cargo-spellcheck")?;
    run::run(
        &root(),
        "cargo",
        ["spellcheck", "-r", "-m", "1", "check", "Build"],
    )
    .with_context(|| "cargo spellcheck")
}

pub fn deadlinks() -> anyhow::Result<()> {
    let config = Config::load(&paths::tools_manifest())?;
    let nightly = format!("+{}", config.rust.nightly_channel);
    let out = run::run_capture(
        &root(),
        "cargo",
        [nightly.as_str(), "doc", "--workspace", "--no-deps"],
    )
    .with_context(|| "cargo doc")?;
    if !out.status.success() {
        std::io::stdout().write_all(&out.stdout)?;
        std::io::stderr().write_all(&out.stderr)?;
        anyhow::bail!("cargo doc exited with {}", out.status);
    }
    let combined = String::from_utf8_lossy(&out.stdout);
    let combined_stderr = String::from_utf8_lossy(&out.stderr);
    let mut problems = Vec::new();
    for (stream, text) in [
        ("stderr", combined_stderr.as_ref()),
        ("stdout", combined.as_ref()),
    ] {
        for line in text.lines() {
            if [
                "unresolved link",
                "unresolved intra-doc link",
                "links to private item",
            ]
            .iter()
            .any(|marker| line.contains(marker))
            {
                problems.push(format!("[{stream}] {line}"));
            }
        }
    }
    if !problems.is_empty() {
        anyhow::bail!("broken intra-doc links:\n{}", problems.join("\n"));
    }
    println!("deadlinks: ok (rustdoc intra-doc links clean)");
    Ok(())
}

/// Minimum supported Rust version gate.
pub fn msrv() -> anyhow::Result<()> {
    let toolchain = declared_msrv()?;
    let flag = format!("+{toolchain}");

    let mut default_args = vec![flag.as_str()];
    default_args.extend(["check", "--workspace", "--all-targets"]);
    run::run(&root(), "cargo", default_args)
        .with_context(|| format!("workspace build on rustc {toolchain}"))?;

    // `quic` sits outside the default graph but pins the declared value
    // through s2n-quic, so it needs a pass of its own.
    let mut quic_args = vec![flag.as_str()];
    quic_args.extend(["check", "-p", "saikuro-transport", "--features", "quic"]);
    run::run(&root(), "cargo", quic_args)
        .with_context(|| format!("quic transport build on rustc {toolchain}"))?;

    println!("msrv: ok (rust-version {toolchain})");
    Ok(())
}

/// Read `workspace.package.rust-version` out of the workspace manifest.
fn declared_msrv() -> anyhow::Result<String> {
    let manifest = root().join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest)
        .with_context(|| format!("read {}", manifest.display()))?;
    let value: toml::Value =
        toml::from_str(&text).with_context(|| format!("parse {}", manifest.display()))?;
    value
        .get("workspace")
        .and_then(|workspace| workspace.get("package"))
        .and_then(|package| package.get("rust-version"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .with_context(|| "workspace.package.rust-version is not set in Cargo.toml")
}
