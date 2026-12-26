//! The generated Quint module: chunking, the relative import of the spec, the restated spec
//! instance and one `run` per trace (feature-delta § "Quint trace validation" → "Generated
//! module"; reference renderer: `spike-scratch/dst-quint-composed-validation/src/lib.rs`).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. The shapes are crate-private, chosen by
//! DISTILL (ADR-0401).

use std::path::Path;

use super::mapping::MappedTrace;

/// At most this many runs per chunk and per `quint test` invocation.
pub const MAX_RUNS_PER_CHUNK: usize = 10;

/// The spec a chunk validates against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spec {
    /// `specs/quint/node-local-volume/node_volume.qnt`.
    NodeVolume,
    /// `specs/quint/public-ingress-gateway/gateway_application.qnt`.
    GatewayApplication,
}

/// One generated module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedChunk {
    /// The Quint module name.
    pub(crate) module: String,
    /// The module source.
    pub(crate) source: String,
    /// The run names in the module, in order: `trace_1` .. `trace_N`.
    pub(crate) run_names: Vec<String>,
}

/// The path the generated module imports the spec by: relative to the module's directory, with
/// no `.qnt` extension. A pure function of the two paths.
pub fn relative_import_path(module_dir: &Path, spec_file: &Path) -> String {
    let _ = (module_dir, spec_file);
    panic!("RED scaffold: relative_import_path is not implemented (ADR-0401)")
}

/// Render one chunk (at most [`MAX_RUNS_PER_CHUNK`] traces) of `spec`, imported in place from
/// `spec_file`, into a module that lives in `module_dir`.
pub fn render_chunk(
    spec: Spec,
    module_dir: &Path,
    spec_file: &Path,
    traces: &[MappedTrace],
) -> RenderedChunk {
    let _ = (spec, module_dir, spec_file, traces);
    panic!("RED scaffold: render_chunk is not implemented (ADR-0401)")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::mapping::MappedStep;
    use super::*;

    fn volume_trace(launches: usize, faults: usize, steps: Vec<MappedStep>) -> MappedTrace {
        MappedTrace { prelude: "init.then(Declare)", steps, launches, faults }
    }

    fn step(actions: &[&str], expect: &str) -> MappedStep {
        MappedStep {
            actions: actions.iter().map(|action| (*action).to_owned()).collect(),
            expect: expect.to_owned(),
        }
    }

    fn module_dir() -> PathBuf {
        PathBuf::from("/work/target/dst/quint/volume")
    }

    fn volume_spec() -> PathBuf {
        PathBuf::from("/work/specs/quint/node-local-volume/node_volume.qnt")
    }

    fn render_volume(traces: &[MappedTrace]) -> RenderedChunk {
        render_chunk(Spec::NodeVolume, &module_dir(), &volume_spec(), traces)
    }

    /// Contract: the module imports the spec in place by a path relative to the module's own
    /// directory. Oracle: the path text. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: relative_import_path is not implemented")]
    fn the_spec_is_imported_by_a_path_relative_to_the_module_directory() {
        assert_eq!(
            relative_import_path(&module_dir(), &volume_spec()),
            "../../../../specs/quint/node-local-volume/node_volume"
        );
        assert_eq!(
            relative_import_path(
                Path::new("/work/target/dst/quint/gw/inner"),
                Path::new("/work/specs/quint/public-ingress-gateway/gateway_application.qnt"),
            ),
            "../../../../../specs/quint/public-ingress-gateway/gateway_application"
        );
    }

    /// Contract: a rendered run is `init`-prelude, then each step's actions as `.then(..)` and
    /// its state as `.expect(..)`; a state-only step is a bare `.expect(..)`. Oracle: the module
    /// text. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: render_chunk is not implemented")]
    fn a_run_chains_each_steps_actions_then_its_state_and_a_state_only_step_is_a_bare_expect() {
        let trace = volume_trace(
            1,
            0,
            vec![
                step(&[], "st.active == true and Safety"),
                step(&["WlStart(1)", "LaunchEnsureCreate(1)"], "st.active == true and Safety"),
                step(&[], "st.active == true and (st.claim != 0) == true and Safety"),
            ],
        );

        let chunk = render_volume(&[trace]);

        assert!(
            chunk.source.contains(
                "run trace_1 = init.then(Declare)\n    .expect(st.active == true and Safety)\n    \
                 .then(WlStart(1))\n    .then(LaunchEnsureCreate(1))\n    \
                 .expect(st.active == true and Safety)\n    \
                 .expect(st.active == true and (st.claim != 0) == true and Safety)"
            ),
            "the run must chain actions then expect, with a bare expect for a state-only step; \
             got:\n{}",
            chunk.source
        );
    }

    /// Contract: runs are named `trace_1`..`trace_N` per chunk. Oracle: the run names. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: render_chunk is not implemented")]
    fn a_chunk_names_its_runs_trace_1_to_trace_n() {
        let traces: Vec<MappedTrace> = (0..MAX_RUNS_PER_CHUNK)
            .map(|_| volume_trace(1, 0, vec![step(&[], "st.active == true and Safety")]))
            .collect();

        let chunk = render_volume(&traces);

        let expected: Vec<String> =
            (1..=MAX_RUNS_PER_CHUNK).map(|n| format!("trace_{n}")).collect();
        assert_eq!(chunk.run_names, expected);
        for name in &chunk.run_names {
            assert!(
                chunk.source.contains(&format!("run {name} = ")),
                "the module must declare run {name}; got:\n{}",
                chunk.source
            );
        }
        assert_eq!(
            chunk.source.matches("run trace_").count(),
            MAX_RUNS_PER_CHUNK,
            "a chunk holds at most ten runs"
        );
    }

    /// Contract: instance parameters are restated in the module (imports are not transitive):
    /// the conformance main's fixed values (`vol_conf`'s, with `TIMEFREE = false`), `BOOTBOUND =
    /// true` so the spec's `BootDeadline` is enabled (`vol_conf` sets it false), `NA = max(6,
    /// largest launches in the chunk)` and `FB` = the largest fault-budget count in the chunk.
    /// Every constant of `node_volume` is bound: a missing one fails typecheck. Oracle: the import
    /// line. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: render_chunk is not implemented")]
    fn the_volume_instance_is_restated_with_na_and_fb_from_the_largest_trace_of_the_chunk() {
        let small = volume_trace(2, 1, vec![step(&[], "st.active == true and Safety")]);
        let large = volume_trace(9, 3, vec![step(&[], "st.active == true and Safety")]);

        let chunk = render_volume(&[small.clone(), large]);
        let floor = render_volume(&[small]);

        assert!(
            chunk.source.contains(
                "import node_volume(OFF = Set(), REC = true, OPS = Set(\"stop\", \"restart\", \
                 \"shutdown\", \"storeAbsent\", \"poolFull\"), NA = 9, FB = 3, LIMIT = 6, \
                 DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from \"../../../../specs/quint/node-local-volume/node_volume\""
            ),
            "the import must restate the instance with NA = 9 and FB = 3; got:\n{}",
            chunk.source
        );
        assert!(
            floor.source.contains("NA = 6, FB = 1,"),
            "NA never drops below 6; got:\n{}",
            floor.source
        );
    }

    /// Contract: the gateway spec's instance is restated with its fixed parameters and no NA/FB.
    /// Oracle: the import line. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: render_chunk is not implemented")]
    fn the_gateway_instance_is_restated_with_its_fixed_parameters() {
        let trace = MappedTrace {
            prelude: "init",
            steps: vec![step(&[], "st.current.map(o => o.gid) == Set() and Safety")],
            launches: 0,
            faults: 0,
        };

        let chunk = render_chunk(
            Spec::GatewayApplication,
            Path::new("/work/target/dst/quint/gw"),
            Path::new("/work/specs/quint/public-ingress-gateway/gateway_application.qnt"),
            &[trace],
        );

        assert!(
            chunk.source.contains(
                "import gateway_application(OFF = Set(), REC = true).* from \
                 \"../../../../specs/quint/public-ingress-gateway/gateway_application\""
            ),
            "got:\n{}",
            chunk.source
        );
        assert!(chunk.source.contains("run trace_1 = init\n"), "got:\n{}", chunk.source);
    }
}
