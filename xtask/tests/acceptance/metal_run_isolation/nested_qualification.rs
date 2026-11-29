//! US-NV-4 — the metal runner's native qualification admits a virtualized host for ordinary runs
//! when its `/dev/kvm` works, records the substrate, and keeps exclusive runs native-only
//! (AC-11, AC-12, AC-13, AC-14, AC-15; ADR-0368, user ruling O-1).
//!
//! Driving port: `infra/metal/native-preflight.sh`, the script every Metal run executes on the box,
//! with its documented external-probe inputs (`OVERDRIVE_PREFLIGHT_*`) and the run's execution
//! class in `OVERDRIVE_METAL_EXECUTION_CLASS` (DISTILL decision on the open item: the class arrives
//! as that environment variable, which the runner already names; an absent class is treated as
//! `exclusive`, so a runner that does not forward it fails closed). Fixture inputs model the probes'
//! external adapters only (`systemd-detect-virt`, `/proc/cpuinfo`, `/sys/hypervisor/type`, `/dev/kvm`);
//! they grant no native or nested evidence (the file's own rule, `qualification.rs`).
//!
//! Evidence tier: layer 3 (real script, real subprocess), example-only; every refusal is its own
//! named case (Mandate 11). Ordinary classification needs no kernel, so the file is host-pure.

use super::qualification::preflight;
use super::support::*;
use std::fs;
use std::process::Output;

use overdrive_testing::placement;

placement!(host_pure);

const SUBSTRATE_NATIVE: &str = "OVERDRIVE_METAL_SUBSTRATE substrate=native";
const SUBSTRATE_VIRTUALIZED: &str = "OVERDRIVE_METAL_SUBSTRATE substrate=virtualized";

fn both_streams(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The three signals a nested guest trips, each separately switchable.
#[derive(Clone, Copy)]
enum Signal {
    DetectVirt,
    HypervisorFlag,
    HypervisorType,
}

fn trip(fixture: &Fixture, signals: &[Signal]) {
    let root = fixture.temp.path();
    for signal in signals {
        match signal {
            Signal::DetectVirt => {
                executable(
                    &root.join("detect-none"),
                    "#!/usr/bin/env bash\nprintf 'kvm\\n'\nexit 0\n",
                );
            }
            Signal::HypervisorFlag => {
                fs::write(root.join("cpuinfo"), "flags : svm hypervisor\n").expect("cpuinfo");
            }
            Signal::HypervisorType => {
                fs::write(root.join("hypervisor-type"), "kvm\n").expect("hypervisor type");
            }
        }
    }
}

const ALL_SIGNALS: [Signal; 3] =
    [Signal::DetectVirt, Signal::HypervisorFlag, Signal::HypervisorType];

/// AC-11, AC-13 (US-NV-4 scenario 1): an ordinary run on a nested guest, which trips all three
/// virtualization signals but whose `/dev/kvm` passes the API and create-VM probe, passes the
/// preflight and the retained log states the substrate is virtualized.
/// CONTRACT_SHAPE: bounded-change (the exit status and one substrate line).
#[test]
#[should_panic(
    expected = "an ordinary run on a nested guest with a working KVM must pass the preflight"
)]
fn an_ordinary_run_on_a_nested_guest_with_a_working_kvm_runs_and_says_it_is_virtualized() {
    let fixture = Fixture::new();
    let mut command = preflight(&fixture);
    trip(&fixture, &ALL_SIGNALS);
    let output =
        command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary").output().expect("preflight");
    assert!(
        output.status.success(),
        "an ordinary run on a nested guest with a working KVM must pass the preflight:\n{}",
        both_streams(&output)
    );
    assert!(
        both_streams(&output).contains(SUBSTRATE_VIRTUALIZED),
        "the retained log states the substrate is virtualized:\n{}",
        both_streams(&output)
    );
}

/// AC-11, AC-13: each virtualization signal alone classifies the substrate as virtualized (no signal
/// is ignored), one named case per signal.
#[test]
#[should_panic(expected = "an ordinary run must be admitted when only one signal trips")]
fn each_virtualization_signal_alone_classifies_an_ordinary_run_as_virtualized() {
    for (name, signal) in [
        ("systemd-detect-virt reports a hypervisor", Signal::DetectVirt),
        ("cpuinfo carries the hypervisor flag", Signal::HypervisorFlag),
        ("/sys/hypervisor/type is set", Signal::HypervisorType),
    ] {
        let fixture = Fixture::new();
        let mut command = preflight(&fixture);
        trip(&fixture, &[signal]);
        let output =
            command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary").output().expect("preflight");
        assert!(
            output.status.success(),
            "an ordinary run must be admitted when only one signal trips ({name}): {}",
            both_streams(&output)
        );
        assert!(
            both_streams(&output).contains(SUBSTRATE_VIRTUALIZED),
            "{name}:\n{}",
            both_streams(&output)
        );
    }
}

/// AC-13 (the contrast): an ordinary run on a host with none of the signals records `native`, so the
/// record distinguishes the two substrates.
#[test]
#[should_panic(expected = "an ordinary run on a native host must say it is native")]
fn an_ordinary_run_on_a_native_host_says_it_is_native() {
    let fixture = Fixture::new();
    let output = preflight(&fixture)
        .env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary")
        .output()
        .expect("preflight");
    success(&output);
    let log = both_streams(&output);
    assert!(
        log.contains(SUBSTRATE_NATIVE),
        "an ordinary run on a native host must say it is native: {log}"
    );
    assert!(!log.contains(SUBSTRATE_VIRTUALIZED), "{log}");
}

/// AC-12 (Sad, US-NV-4 scenario 2): a virtualized ordinary host whose KVM does not work is refused
/// with the probe that failed, one named case per probe: no virtualization extension in the CPU, no
/// `/dev/kvm` character device, a KVM API or create-VM probe that fails.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "refusal names probe=cpu")]
fn sad_a_virtualized_ordinary_host_without_a_working_kvm_is_refused_naming_the_probe() {
    for (probe, name) in [
        ("cpu", "the CPU has no vmx or svm"),
        ("kvm_device", "there is no /dev/kvm character device"),
        ("kvm_api", "the KVM API or create-VM probe fails"),
    ] {
        let fixture = Fixture::new();
        let mut command = preflight(&fixture);
        trip(&fixture, &ALL_SIGNALS);
        let root = fixture.temp.path();
        match probe {
            "cpu" => fs::write(root.join("cpuinfo"), "flags : sse2 hypervisor\n").expect("cpuinfo"),
            "kvm_device" => {
                command.env_remove("OVERDRIVE_PREFLIGHT_KVM_CHARACTER");
            }
            "kvm_api" => executable(&root.join("kvm-ok"), "#!/usr/bin/env bash\nexit 1\n"),
            _ => unreachable!(),
        }
        let output =
            command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary").output().expect("preflight");
        runner_error(&output, "preflight_failed", 78);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!("probe={probe}")),
            "{name}: refusal names probe={probe}:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !both_streams(&output).contains("substrate="),
            "{name}: no substrate line on refusal"
        );
    }
}

/// AC-12 (Sad): a virtualized ordinary host whose `systemd-detect-virt` is absent is still refused as
/// `probe=virtualization`: the classification needs the tool, and a missing tool is not "native".
#[test]
fn sad_an_ordinary_run_without_the_detection_tool_is_refused_as_virtualization() {
    let fixture = Fixture::new();
    let mut command = preflight(&fixture);
    fs::remove_file(fixture.temp.path().join("detect-none")).expect("remove the detection tool");
    let output =
        command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary").output().expect("preflight");
    runner_error(&output, "preflight_failed", 78);
    assert!(String::from_utf8_lossy(&output.stderr).contains("probe=virtualization"));
}

/// AC-14 (Sad, US-NV-4 scenario 3): an exclusive run (expectation capture, benchmark, maintenance)
/// still demands a native host: each virtualization signal alone refuses with today's probe name.
/// GUARD: holds today and must keep holding.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_an_exclusive_run_on_a_virtualized_host_is_refused_for_each_signal() {
    for (name, signal, probe) in [
        ("systemd-detect-virt reports a hypervisor", Signal::DetectVirt, "virtualization"),
        ("cpuinfo carries the hypervisor flag", Signal::HypervisorFlag, "cpu"),
        ("/sys/hypervisor/type is set", Signal::HypervisorType, "virtualization"),
    ] {
        let fixture = Fixture::new();
        let mut command = preflight(&fixture);
        trip(&fixture, &[signal]);
        let output = command
            .env("OVERDRIVE_METAL_EXECUTION_CLASS", "exclusive")
            .output()
            .expect("preflight");
        runner_error(&output, "preflight_failed", 78);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!("probe={probe}")),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// AC-14 (Sad, fail-closed default): with no execution class at all the preflight behaves as
/// exclusive, so a runner that forgets to forward the class cannot admit a virtualized host.
/// GUARD: holds today and must keep holding.
#[test]
fn sad_an_absent_execution_class_fails_closed_as_exclusive() {
    let fixture = Fixture::new();
    let mut command = preflight(&fixture);
    trip(&fixture, &ALL_SIGNALS);
    let output = command.env_remove("OVERDRIVE_METAL_EXECUTION_CLASS").output().expect("preflight");
    runner_error(&output, "preflight_failed", 78);
}

/// AC-14 (Sad): an execution class that is neither `ordinary` nor `exclusive` fails closed too.
#[test]
fn sad_an_unknown_execution_class_fails_closed_as_exclusive() {
    let fixture = Fixture::new();
    let mut command = preflight(&fixture);
    trip(&fixture, &ALL_SIGNALS);
    let output =
        command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "nested").output().expect("preflight");
    runner_error(&output, "preflight_failed", 78);
}

/// AC-11 (orthogonality): admitting a virtualized host relaxes only the three virtualization signals;
/// every other native prerequisite still refuses an ordinary run, one named case per probe.
/// `arch` holds today; the rest fail today because the virtualization signals refuse first.
#[test]
#[should_panic(
    expected = "an ordinary run on a nested guest must be refused for the probe at fault"
)]
fn sad_every_other_prerequisite_still_refuses_an_ordinary_run_on_a_nested_guest() {
    for probe in ["arch", "cgroup_v2", "vmm", "guest_kernel", "guest_rootfs", "owner", "source"] {
        let fixture = Fixture::new();
        let mut command = preflight(&fixture);
        trip(&fixture, &ALL_SIGNALS);
        let root = fixture.temp.path();
        match probe {
            "arch" => {
                command.env("OVERDRIVE_PREFLIGHT_ARCH", "aarch64");
            }
            "cgroup_v2" => fs::remove_file(root.join("cgroup.controllers")).expect("no cgroup v2"),
            "vmm" => fs::remove_file(root.join("cloud-hypervisor")).expect("no VMM"),
            "guest_kernel" => {
                command.env_remove("OVERDRIVE_METAL_KERNEL");
            }
            "guest_rootfs" => {
                command.env("OVERDRIVE_METAL_ROOTFS", "");
            }
            "owner" => {
                command.env("OVERDRIVE_EXPECTED_TOKEN", RUN_B);
            }
            "source" => {
                command.env("OVERDRIVE_EXPECTED_SOURCE", "foreign-digest");
            }
            _ => unreachable!(),
        }
        let output =
            command.env("OVERDRIVE_METAL_EXECUTION_CLASS", "ordinary").output().expect("preflight");
        runner_error(&output, "preflight_failed", 78);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!("probe={probe}")),
            "an ordinary run on a nested guest must be refused for the probe at fault ({probe}): {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// AC-15 (US-NV-4 scenario 4): `testing.md`'s native-host section states which runs are accepted
/// nested and that nested results are not delivery evidence.
#[test]
#[should_panic(expected = "native-host section must state")]
fn the_rules_text_states_which_runs_are_accepted_nested_and_that_they_are_not_delivery_evidence() {
    let rules = text(&workspace_file(".claude/rules/testing.md"));
    for needle in ["substrate=virtualized", "iteration signal", "never delivery evidence"] {
        assert!(
            rules.contains(needle),
            "testing.md's native-host section must state {needle:?} (AC-15, ADR-0368)"
        );
    }
}

/// AC-14, AC-15 (GUARD): provisioning the metal box still demands a native host: `provision.sh`
/// keeps its fail-closed virtualization check.
#[test]
fn provisioning_the_metal_box_still_demands_a_native_host() {
    let provision = text(&workspace_file("infra/metal/provision.sh"));
    assert!(
        provision.contains("systemd-detect-virt is required for fail-closed native qualification"),
        "provision.sh must keep refusing a host it cannot prove native"
    );
}
