// -*- mode: Bluespec; -*-
// Teeth for probe-run counting (../probe_count.qnt): each instance is the approved rule with ONE rule switched off (OFF).
// Expected verdicts are in ../checks.toml.

// the previous rule: the consumer reconstructs a streak from N - M
module streak_bugReconstruct { import probe_count(OFF = Set("reconstruct"), REC = false).* from "../probe_count" }
// a NoSample run written as a Fail row
module streak_bugNoSampleFail { import probe_count(OFF = Set("noSampleFail"), REC = false).* from "../probe_count" }
// the store merges by observed-at instead of run_seq, with a backward clock step
module streak_bugLwwObservedAt { import probe_count(OFF = Set("lwwObservedAt"), REC = false).* from "../probe_count" }
