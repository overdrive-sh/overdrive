// Negative: the spec's own names are not visible through `import vol_trace.*` (imports are not transitive).
module dst_chunk {
  import vol_trace.* from "./vol_trace"
  run trace_1 = start_trace.then(Declare).expect(st.active == false and Safety)
}
