# Attempt 1 (run evidence/runs/20261231T010626.661668588Z-3721263) - superseded, retained

The product commands ran and their output is verbatim in runs/20261231T010626.661668588Z-3721263. The runner's
own table parser (svc_rows) also matched the "Addresses:" block lines
(alloc-<id>: <ip>) beneath the Alloc table, so its row counts, id-format,
ordering and current checks (and the 5 minute wait timeouts) are artefacts of
that parser defect, not product observations. The describe outputs are valid
evidence; the check verdicts in this run's checks.tsv are not. Fixed in
runner.sh and re-captured as attempt 2.
