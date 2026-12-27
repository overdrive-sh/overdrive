//! Trybuild harness for the `overdrive_sim::spec` derives.
//!
//! Every file under `tests/compile_fail/spec_<cause>.rs` is compiled and its
//! stderr compared against the sibling `*.stderr`. There is one fixture per
//! cause the derives reject (feature `dst-seed-exploration`, "What the derives
//! reject"): each is an otherwise valid use of `SpecEffect`, `SpecSelect` or
//! `SpecState` that fails for exactly that one reason, and the compile error
//! names it. Regenerate the `.stderr` files with `TRYBUILD=overwrite` set in
//! the environment of this test binary after an intentional diagnostic
//! change, then review each one.
//!
//! The fixtures bind the real trace file `vol_trace.qnt` wherever it can
//! produce the cause. The trace files under `tests/compile_fail/qnt/` serve
//! only the causes the correct real specs cannot produce (a wrapper of the
//! wrong arity, body or line count, and a trace file that does not import its
//! owner); each has the shape of a real trace file, and the wrapper ones import
//! `qnt/wrapper_owner.qnt` by relative path. They are inputs to the derive's
//! scanner, not conformance oracles.

use overdrive_testing::overdrive_test_default;

overdrive_test_default!(host_pure);

#[test]
fn compile_fail_cases() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
