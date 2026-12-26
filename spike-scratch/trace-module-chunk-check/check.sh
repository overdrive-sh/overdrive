#!/usr/bin/env bash
# 05-03: chunks that import vol_trace / app_trace (declared in the spec files) and call start_trace, wrappers and the
# projection run under `quint test --match '^trace_[0-9]+$'`. Each module also holds an expected-failing run (a wrong
# projection) named trace_9 in a separate chunk to show the verdict markers still appear.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
SPECS="../../../specs/quint"
OUT="$HERE/out"; mkdir -p "$OUT"; cd "$OUT"
quint --version; uname -r

cat > vol-pass.qnt <<EOT
module dst_chunk {
  import vol_trace.* from "$SPECS/node-local-volume/node_volume"
  run trace_1 = start_trace.expect(vol_projects(false, false))
    .then(t_Declare).then(t_WlStart(1)).then(t_LaunchEnsureCreate(1)).then(t_LaunchEnsureActivate(1))
    .expect(vol_projects(true, false))
    .then(t_LaunchCheck(1)).then(t_VmmSpawn(1)).then(t_GuestReady(1))
    .expect(vol_projects(true, true))
  run trace_2 = start_trace.then(t_Declare).then(t_WlStart(1)).then(t_LaunchEnsureCreate(1)).then(t_LaunchEnsureActivate(1))
    .then(t_LaunchCheck(1)).then(t_VmmSpawn(1)).then(t_BootDeadline(1)).expect(vol_projects(true, true))
    .then(t_Drain).expect(vol_projects(true, false))
  run trace_3 = start_trace.expect(true)
}
EOT
cat > vol-fail.qnt <<EOT
module dst_chunk {
  import vol_trace.* from "$SPECS/node-local-volume/node_volume"
  run trace_1 = start_trace.expect(false)
  run trace_2 = start_trace.then(t_Declare).expect(vol_projects(true, true))
}
EOT
cat > app-pass.qnt <<EOT
module dst_chunk {
  import app_trace.* from "$SPECS/public-ingress-gateway/gateway_application"
  run trace_1 = start_trace.expect(app_projects(Set(), Set()))
    .then(t_route_declare).then(t_stage).then(t_probe_result(1, true)).expect(app_projects(Set(1), Set()))
    .then(t_open_connection).then(t_route_withdraw).expect(app_projects(Set(), Set(1)))
    .then(t_route_declare).then(t_stage).then(t_probe_result(2, false))
    .then(t_restart_owner).expect(app_projects(Set(), Set()))
    .then(t_stage).then(t_probe_result(3, true)).expect(app_projects(Set(3), Set()))
    .then(t_open_connection).then(t_close_connection(3)).then(t_route_withdraw).expect(app_projects(Set(), Set()))
  run trace_2 = start_trace.expect(true)
}
EOT
cat > app-fail.qnt <<EOT
module dst_chunk {
  import app_trace.* from "$SPECS/public-ingress-gateway/gateway_application"
  run trace_1 = start_trace.expect(false)
  run trace_2 = start_trace.then(t_stage)
}
EOT
for c in vol-pass vol-fail app-pass app-fail; do
  echo; echo "################ $c"
  quint test --main dst_chunk --match '^trace_[0-9]+$' $c.qnt 2>&1 | cut -c1-200
  echo "exit=${PIPESTATUS[0]}"
done
