//! Measures reading a large synthetic Fusion archive's designs serially and in parallel.
//!
//! The archives are built in memory from `generated_unit_cube.f3d` (see
//! `tests/fixtures/README.md`): a root design that places many leaf designs.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use cadmpeg_core::decode::{DecodeArena, DecodeContext, DecodePolicy, ResourceLimits};
use dutchman_core::{Format, Report};

fn unit_cube() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/generated_unit_cube.f3d"
    ))
    .unwrap()
}

/// A copy of the unit cube design whose redirections stream places `targets`, written as
/// cadmpeg's public F3Z test recipe writes one.
fn with_references(design: &[u8], own: &str, targets: &[String]) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(design)).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..source.len() {
        let mut entry = source.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        zip.start_file(name, options).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let mut designs = vec![format!(
        r#"{{"file-version":1,"targetFileName":"{own}","displayName":"root","lineageUrn":"urn:x:lineage:Root","versionUrn":"urn:x:file:Root?version=1"}}"#
    )];
    let mut references = Vec::new();
    for (n, target) in targets.iter().enumerate() {
        designs.push(format!(
            r#"{{"file-version":1,"targetFileName":"{target}","displayName":"c{n}","lineageUrn":"urn:x:lineage:K{n}","versionUrn":"urn:x:file:K{n}?version=1"}}"#
        ));
        references.push(format!(
            r#"{{"from":"{own}","relativePath":"{target}","type":"XREF","properties":[{{"neutronRole":{{"value":"aaaabbbb-cccc-dddd-eeee-{n:012x}","dataType":"STRING"}}}},{{"neutronData":{{"value":"aaaabbbb-cccc-dddd-eeee-{n:012x}","dataType":"STRING"}}}}]}}"#
        ));
    }
    let json = format!(
        r#"{{"name":"RedirectionsStream","schema-version":0,"designs":[{}],"references":[{}]}}"#,
        designs.join(","),
        references.join(",")
    );
    zip.start_file("RedirectionsStream.dat", options).unwrap();
    zip.write_all(json.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

/// An archive whose root design places `leaves` leaf designs, each a copy of the unit cube,
/// with cadmpeg's public F3Z recipe (a `Manifest.json` naming the root and an empty
/// `DesignDescription.json`).
fn placing_archive(leaves: usize) -> Vec<u8> {
    let cube = unit_cube();
    let names: Vec<String> = (0..leaves).map(|n| format!("Leaf {n}.f3d")).collect();
    let root = with_references(&cube, "Root.f3d", &names);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("Root.f3d", options).unwrap();
    zip.write_all(&root).unwrap();
    for name in &names {
        zip.start_file(name.as_str(), options).unwrap();
        zip.write_all(&cube).unwrap();
    }
    zip.start_file("Manifest.json", options).unwrap();
    zip.write_all(br#"{"root":"Root.f3d"}"#).unwrap();
    zip.start_file("DesignDescription.json", options).unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap().into_inner()
}

/// Dutchman's decode policy.
fn policy() -> DecodePolicy {
    DecodePolicy {
        limits: ResourceLimits {
            max_input_bytes: dutchman_core::MAX_INPUT_BYTES,
            ..ResourceLimits::desktop()
        },
    }
}

/// Resident memory now and at its peak, in KiB, from `/proc/self/status` (Linux only).
fn resident() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|kib| kib.trim().trim_end_matches(" kB").parse().ok())
            .unwrap_or(0)
    };
    (field("VmRSS:"), field("VmHWM:"))
}

/// Decodes every design of the archive on this thread, holds the results and composes them,
/// as a parallel read does. Prints the results' retained estimates (all of them, the root's
/// and the largest leaf's), the resident memory they and their composition took, and the
/// time decoding and composing took.
fn held_for_composition(bytes: &[u8]) {
    let policy = policy();
    let arena = DecodeArena::new();
    let (ctx, root) = DecodeContext::from_root_bytes(bytes, &arena, &policy).unwrap();
    let session = cadmpeg_codec_f3d::F3dCodec
        .open_archive(&ctx, root)
        .unwrap();
    let (before, _) = resident();
    let started = std::time::Instant::now();
    let mut decoded = Vec::new();
    let mut estimates = 0;
    let mut root_estimate = 0;
    let mut leaf_estimate = 0;
    for member in session.members() {
        let result = session.decode_member(member.id()).unwrap();
        let estimate = result.retained_bytes_estimate().unwrap();
        estimates += estimate;
        if member.id().contains("Root") {
            root_estimate = estimate;
        } else {
            leaf_estimate = leaf_estimate.max(estimate);
        }
        decoded.push(result);
    }
    let decode_ms = started.elapsed().as_millis();
    let (held, _) = resident();
    let started = std::time::Instant::now();
    let composed = session.compose(decoded, &Default::default());
    let compose_ms = started.elapsed().as_millis();
    let (_, peak) = resident();
    assert!(composed.is_ok(), "{composed:?}");
    println!(
        "HELD estimates_kib={} root_kib={} leaf_kib={} held_kib={} peak_kib={} decode_ms={decode_ms} compose_ms={compose_ms}",
        estimates / 1024,
        root_estimate / 1024,
        leaf_estimate / 1024,
        held.saturating_sub(before),
        peak.saturating_sub(before)
    );
}

/// CPU time this process has used, in milliseconds, from `/proc/self/stat` (Linux only).
fn cpu_ms() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |index: usize| {
        fields
            .get(index)
            .and_then(|ticks| ticks.parse::<u64>().ok())
            .unwrap_or(0)
    };
    // utime and stime, in clock ticks of 10 ms.
    (ticks(11) + ticks(12)) * 10
}

/// One measurement in this process, chosen by `DUTCHMAN_ARCHIVE_MEASURE`: `read` reads
/// `DUTCHMAN_ARCHIVE_PATH`'s archive as Dutchman does; `held` decodes and composes it on
/// this thread. Run by `measure_serial_and_parallel_reads`.
#[test]
#[ignore = "a child of measure_serial_and_parallel_reads"]
fn measure_once() {
    let (Some(mode), Some(path)) = (
        std::env::var_os("DUTCHMAN_ARCHIVE_MEASURE"),
        std::env::var_os("DUTCHMAN_ARCHIVE_PATH"),
    ) else {
        return;
    };
    if mode == "held" {
        held_for_composition(&std::fs::read(&path).unwrap());
        return;
    }
    let (base, _) = resident();
    let cpu = cpu_ms();
    let started = std::time::Instant::now();
    let model = dutchman_core::read(
        Format::FusionMultiDocument,
        Path::new(&path),
        &mut Report::default(),
    )
    .unwrap();
    let wall = started.elapsed().as_millis();
    let cpu = cpu_ms().saturating_sub(cpu);
    let (_, peak) = resident();
    println!(
        "READ wall_ms={wall} cpu_ms={cpu} peak_kib={peak} base_kib={base} occurrences={}",
        model.ir.model.occurrences.len()
    );
}

/// Runs `measure_once` in a child process and returns its printed values.
fn measure(exe: &Path, archive: &Path, mode: &str, parallel: bool) -> Vec<(String, u64)> {
    let mut command = dutchman_core::background_command(exe);
    command
        .args([
            "--exact",
            "archive_parallel::measure_once",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("DUTCHMAN_ARCHIVE_MEASURE", mode)
        .env("DUTCHMAN_ARCHIVE_PATH", archive);
    if parallel {
        command.env("DUTCHMAN_PARALLEL_ARCHIVE", "1");
    } else {
        command.env_remove("DUTCHMAN_PARALLEL_ARCHIVE");
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        // The test harness prints the test's name on the same line.
        .find_map(|line| {
            line.split_once("READ ")
                .or_else(|| line.split_once("HELD "))
                .map(|(_, values)| values)
        })
        .unwrap_or_else(|| {
            panic!(
                "no measurement: {text}{}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
    line.split_whitespace()
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.parse().unwrap_or(0)))
        .collect()
}

/// The least and the median of `key` over `samples`.
fn least_and_median(samples: &[Vec<(String, u64)>], key: &str) -> (u64, u64) {
    let mut values: Vec<u64> = samples
        .iter()
        .filter_map(|sample| sample.iter().find(|(name, _)| name == key))
        .map(|(_, value)| *value)
        .collect();
    values.sort_unstable();
    (
        values.first().copied().unwrap_or(0),
        values.get(values.len() / 2).copied().unwrap_or(0),
    )
}

/// The median of `key` over `samples`.
fn median(samples: &[Vec<(String, u64)>], key: &str) -> u64 {
    least_and_median(samples, key).1
}

/// `kib` KiB in MiB.
fn mib(kib: u64) -> f64 {
    kib as f64 / 1024.0
}

/// Serial against parallel reads of large synthetic archives, each read in its own process,
/// and the resident memory held design results take against their retained estimates.
/// Run with `cargo test --release -p dutchman-core --test all archive_parallel:: -- --ignored
/// --nocapture --exact archive_parallel::measure_serial_and_parallel_reads`. `DUTCHMAN_ARCHIVE_RUNS` sets the
/// runs per row (5) and `DUTCHMAN_ARCHIVE_LEAVES` the leaf counts (`16,64,255`). Serial and
/// parallel runs take turns, so load from other work on the machine falls on both.
#[test]
#[ignore = "a measurement, run on demand"]
fn measure_serial_and_parallel_reads() {
    let exe = std::env::current_exe().unwrap();
    let dir: PathBuf =
        std::env::temp_dir().join(format!("dutchman-archive-measure-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let runs: usize = std::env::var("DUTCHMAN_ARCHIVE_RUNS")
        .ok()
        .and_then(|runs| runs.parse().ok())
        .unwrap_or(5);
    let leaves: Vec<usize> = std::env::var("DUTCHMAN_ARCHIVE_LEAVES")
        .unwrap_or_else(|_| "16,64,255".to_owned())
        .split(',')
        .filter_map(|leaves| leaves.trim().parse().ok())
        .collect();
    let mut reads = Vec::new();
    let mut held = Vec::new();
    for &count in &leaves {
        let archive = dir.join(format!("placing-{count}.f3z"));
        let bytes = placing_archive(count);
        std::fs::write(&archive, &bytes).unwrap();
        let mut serial = Vec::new();
        let mut parallel = Vec::new();
        for _ in 0..runs {
            serial.push(measure(&exe, &archive, "read", false));
            parallel.push(measure(&exe, &archive, "read", true));
        }
        assert_eq!(
            median(&serial, "occurrences"),
            median(&parallel, "occurrences")
        );
        let samples: Vec<_> = (0..runs)
            .map(|_| measure(&exe, &archive, "held", false))
            .collect();
        reads.push((count, bytes.len(), serial, parallel));
        held.push((count, samples));
    }
    println!("| leaves | archive KiB | read | wall ms (least / median) | CPU ms | peak RSS MiB |");
    println!("|---:|---:|---|---:|---:|---:|");
    for (count, bytes, serial, parallel) in &reads {
        for (name, samples) in [("serial", serial), ("parallel", parallel)] {
            let (least, middle) = least_and_median(samples, "wall_ms");
            println!(
                "| {count} | {} | {name} | {least} / {middle} | {} | {:.1} |",
                bytes / 1024,
                median(samples, "cpu_ms"),
                mib(median(samples, "peak_kib"))
            );
        }
    }
    println!();
    println!(
        "| leaves | retained estimates KiB (root, largest leaf) | held RSS KiB | composition peak RSS KiB | decode ms | compose ms | held / estimates | peak / estimates |"
    );
    println!("|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut previous: Option<(u64, u64, u64)> = None;
    let mut slopes = Vec::new();
    for (count, samples) in &held {
        let estimates = median(samples, "estimates_kib");
        let resident = median(samples, "held_kib");
        let peak = median(samples, "peak_kib");
        let ratio = |value: u64| value as f64 / estimates.max(1) as f64;
        println!(
            "| {count} | {estimates} ({}, {}) | {resident} | {peak} | {} | {} | {:.2} | {:.2} |",
            median(samples, "root_kib"),
            median(samples, "leaf_kib"),
            median(samples, "decode_ms"),
            median(samples, "compose_ms"),
            ratio(resident),
            ratio(peak)
        );
        if let Some((last_estimates, last_resident, last_peak)) = previous {
            let added = estimates.saturating_sub(last_estimates).max(1) as f64;
            slopes.push(format!(
                "to {count} leaves: held {:.2}, peak {:.2}",
                resident.saturating_sub(last_resident) as f64 / added,
                peak.saturating_sub(last_peak) as f64 / added
            ));
        }
        previous = Some((estimates, resident, peak));
    }
    println!();
    println!(
        "Resident memory added per retained estimate byte: {}",
        slopes.join("; ")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
