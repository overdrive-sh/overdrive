# Workload deletion

Specs for the operator journey `overdrive workload delete <id> [--volumes]`
(GH #211). They are inputs of the verification expectation
`verification/expectations/E23-operator-deletes-a-workload-and-nothing-it-owned-stays-on-the-node/`,
which deploys them with `overdrive deploy` on native metal. The journey and
its runner are in that directory; there is no `run-example.sh` here.

| File | What it declares | Role in the journey |
|---|---|---|
| `retire-job.toml` | a volume-less VM **Job** running `e08-server` | deleted, then redeployed as a fresh incarnation |
| `retire-successor.toml` | a VM **Service** (the `service-vm-e08` shape under another id) | deployed after another Service is deleted, to take the freed VIP |
| `retire-volume.toml` | a VM **Service** with a `1GiB` volume (the `volume-notes` shape under another id) | refused without `--volumes`; erased with it |

The journey also deploys two specs that already exist:
`../service-kind-vm-workloads/service.toml` (id `service-vm-e08`, a volume-less
Service) and `../node-local-volume/volume-service.toml` (id `volume-notes`,
the neighbour that must stay untouched).

All specs use the kernel and rootfs that `../node-local-volume/prepare.sh`
materialises under `/srv/vm/overdrive-testing/svm-e08` (it includes the
service-kind bundle's guest programs), so they are prepared by that script.
