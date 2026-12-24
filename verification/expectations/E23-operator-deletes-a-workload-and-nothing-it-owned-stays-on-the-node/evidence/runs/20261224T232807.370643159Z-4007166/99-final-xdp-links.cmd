bash -c ip -details link show | grep -E "xdp" || echo "(no xdp attachment on any link)"
