//! Quint trace validation, owned by the `dst` binary only (ADR-0401, ADR-0402).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. The library names no Quint action and
//! no spec path; the effect-to-action mapping, the module renderer and the verdict parser live
//! here. The function shapes below are crate-private and chosen by DISTILL for
//! the contracts of ADR-0401 and ADR-0402; each module carries its own tests.

pub(crate) mod mapping;
pub(crate) mod render;
pub(crate) mod verdict;
