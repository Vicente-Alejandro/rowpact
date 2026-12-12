//! End-to-end tests for `rowpact-cli` subcommands and CI exit codes.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rowpact_cli_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn rowpact_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rowpact"))
}

#[test]
fn help_flag_exits_zero() {
    let output = rowpact_bin().arg("--help").output().expect("run --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("check"));
    assert!(stdout.contains("infer"));
    assert!(stdout.contains("bench"));
}

#[test]
fn check_returns_exit_0_on_clean_data_and_exit_1_on_violations() {
    let dir = temp_dir("exit_codes");
    let contract = dir.join("contract.yaml");
    let clean_csv = dir.join("clean.csv");
    let dirty_csv = dir.join("dirty.csv");

    fs::write(
        &contract,
        "version: 1\ndataset: orders\nrules:\n  amount: { type: f64, nullable: false, min: 0.0 }\n  note: { type: string, forbid_pii: [email] }\n",
    )
    .expect("write contract");
    fs::write(&clean_csv, "amount,note\n10.0,ok\n25.5,settled\n").expect("write clean csv");
    fs::write(&dirty_csv, "amount,note\n-4.0,contact ops@example.com\n").expect("write dirty csv");

    let pass_out = rowpact_bin()
        .args([
            "check",
            clean_csv.to_str().expect("utf8 path"),
            "--contract",
            contract.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run check on clean csv");
    assert_eq!(pass_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&pass_out.stdout).contains("[PASS]"));

    let fail_out = rowpact_bin()
        .args([
            "check",
            dirty_csv.to_str().expect("utf8 path"),
            "--contract",
            contract.to_str().expect("utf8 path"),
            "--json",
        ])
        .output()
        .expect("run check on dirty csv");
    assert_eq!(fail_out.status.code(), Some(1));
    let parsed: serde_json::Value =
        serde_json::from_slice(&fail_out.stdout).expect("valid json output");
    assert_eq!(parsed["violation_count"], 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_returns_exit_2_on_missing_file() {
    let out = rowpact_bin()
        .args(["check", "does_not_exist.csv", "-c", "missing.yaml"])
        .output()
        .expect("run check on missing file");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn infer_then_check_round_trips_cleanly() {
    let dir = temp_dir("infer_roundtrip");
    let data = dir.join("sample.csv");
    let out_yaml = dir.join("inferred.yaml");

    fs::write(&data, "id,amount,currency\n1,10.5,USD\n2,20.0,CLP\n").expect("write sample csv");

    let infer_out = rowpact_bin()
        .args([
            "infer",
            data.to_str().expect("utf8 path"),
            "-o",
            out_yaml.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run infer");
    assert_eq!(infer_out.status.code(), Some(0));
    assert!(out_yaml.exists());

    let check_out = rowpact_bin()
        .args([
            "check",
            data.to_str().expect("utf8 path"),
            "-c",
            out_yaml.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run check with inferred contract");
    assert_eq!(check_out.status.code(), Some(0));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bench_subcommand_runs_cleanly() {
    let out = rowpact_bin()
        .args(["bench", "--rows", "2000", "--format", "csv"])
        .output()
        .expect("run bench");
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("[BENCH]"));
}
